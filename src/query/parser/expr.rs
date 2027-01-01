//! Core XPath/XQuery expression grammar: sequences, precedence climbing,
//! postfix lookups, arguments, and inline function bodies.
use super::{
    Arc, Atomic, Error, Expr, Inline, Kind, Language, MAX_OPERATOR_CHAIN, MAX_PARSE_DEPTH,
    OnceLock, Parser, STACK_GROW_SIZE, STACK_RED_ZONE, Start, TYPE_PRECEDENCE,
    TRANSFORM_PRECEDENCE, UNARY_PRECEDENCE, ncname, precedence, types,
};
use crate::query::ErrorCode::{XPST0003, XQST0039, XUST0028};

impl<'a, 'c> Parser<'a, 'c> {
    pub(super) fn sequence(&mut self) -> Result<Expr, Error> {
        let first = self.single()?;
        if self.peek() != "," {
            return Ok(first);
        }
        let offset = first.offset;
        let mut items = vec![first];
        while self.take(",") {
            items.push(self.single()?);
        }
        Ok(Expr {
            offset,
            kind: Kind::Sequence(items),
        })
    }
    pub(super) fn single(&mut self) -> Result<Expr, Error> {
        if self.language == Language::XQuery && self.peek() == "invoke" && self.next_is("updating")
        {
            return stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || {
                self.updating_invoke()
            });
        }
        if self.language == Language::XQuery && self.peek() == "copy" && self.next_is("$") {
            return stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || self.transform());
        }
        if self.language == Language::XQuery
            && match self.peek() {
                "insert" | "delete" => self.next_is("node") || self.next_is("nodes"),
                "rename" => self.next_is("node"),
                "replace" => self.next_is("node") || self.next_is("value"),
                _ => false,
            }
        {
            return stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || self.update_expr());
        }
        if self.language == Language::XQuery
            && match self.peek() {
                "switch" | "typeswitch" => self.next_is("("),
                "try" => self.next_is("{"),
                _ => false,
            }
        {
            return stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || self.control());
        }
        // IfExpr is an ExprSingle. Only the condition admits an unparenthesized
        // sequence, so a comma after the else branch belongs to the caller.
        if self.peek() != "if" {
            return self.binary(1);
        }
        if !self.next_is("(") {
            // A bare "if" can also be the first step of a path.
            let expr = self.binary(1)?;
            if self.peek() == "then" {
                return Err(Error::new(
                    self.source,
                    expr.offset,
                    XPST0003,
                    "expected parentheses around condition",
                ));
            }
            return Ok(expr);
        }
        if self.depth >= MAX_PARSE_DEPTH {
            return Err(self.error("expression nesting limit exceeded"));
        }
        self.depth += 1;
        let offset = self.tokens[self.pos].start;
        self.pos += 2;
        let condition = Box::new(self.sequence()?);
        if self.peek() == "then" {
            return Err(self.coded(XPST0003, "expected ) after condition"));
        }
        self.require(")")?;
        self.require_keyword("then", "expected then after condition")?;
        let then_branch = Box::new(self.single()?);
        self.require_keyword("else", "expected else after then branch")?;
        let else_branch = Box::new(self.single()?);
        self.depth -= 1;
        Ok(Expr {
            offset,
            kind: Kind::If {
                condition,
                then_branch,
                else_branch,
            },
        })
    }
    pub(super) fn binary(&mut self, min: u8) -> Result<Expr, Error> {
        // Debug builds can exhaust a small worker stack before reaching the nesting guard.
        stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || self.binary_inner(min))
    }
    fn binary_inner(&mut self, min: u8) -> Result<Expr, Error> {
        if self.depth >= MAX_PARSE_DEPTH {
            return Err(self.error("expression nesting limit exceeded"));
        }
        self.depth += 1;
        let offset = self.tokens[self.pos].start;
        let s = self.peek();
        let mut expr = if matches!(s, "+" | "-") {
            self.pos += 1;
            Expr {
                offset,
                kind: Kind::Unary(s == "-", Box::new(self.binary(UNARY_PRECEDENCE)?)),
            }
        } else {
            let mut base = self.postfix()?;
            // A computed step ends the current axis path. Continue parsing
            // from its result when another slash follows.
            let mut paths = 0;
            while matches!(self.peek(), "/" | "//") {
                if paths >= MAX_PARSE_DEPTH {
                    return Err(self.error("path expression nesting limit exceeded"));
                }
                paths += 1;
                base = Expr {
                    offset,
                    kind: self.path(Start::Input(Box::new(base)))?,
                };
            }
            base
        };
        let mut previous = 0;
        let mut count = 0;
        let mut recursive_ops = 0;
        loop {
            let op = self.tokens[self.pos];
            let prec = if self.language == Language::XQuery
                && op.text == "transform"
                && self.next_is("with")
            {
                TRANSFORM_PRECEDENCE
            } else {
                precedence(op.text)
            };
            if prec < min {
                break;
            }
            // Type operators take a type on the right, not an expression.
            // They may only chain in descending precedence order.
            if (previous == prec && matches!(prec, 3 | 5))
                || ((TYPE_PRECEDENCE.contains(&previous) || previous == TRANSFORM_PRECEDENCE)
                    && prec >= previous)
                || (previous == precedence("=>") && prec > previous)
            {
                return Err(self.coded(XPST0003, "operator requires parentheses"));
            }
            count += 1;
            recursive_ops += usize::from(!matches!(op.text, "+" | "-"));
            if count > MAX_OPERATOR_CHAIN || recursive_ops > MAX_PARSE_DEPTH {
                return Err(self.error("operator chain too long"));
            }
            previous = prec;
            self.pos += 1;
            if prec == TRANSFORM_PRECEDENCE {
                expr = self.transform_with(expr, op.start)?;
                continue;
            }
            if op.text == "=>" {
                // Arrow calls pass the complete left sequence as argument one.
                let start = self.tokens[self.pos].start;
                let dynamic = matches!(self.peek(), "$" | "(");
                let mut kind = if dynamic {
                    self.primary(self.peek())?
                } else {
                    Kind::Reference(self.name(&self.context.function_namespace)?, 0)
                };
                let mut args = self.arguments()?;
                args.insert(0, Some(expr));
                if let Kind::Reference(name, arity) = &mut kind {
                    *arity = args.len();
                    if !dynamic && self.context.xslt && name.uri == crate::query::FN
                        && matches!(name.local.as_str(), "regex-group" | "accumulator-before" | "accumulator-after") && *arity == 1
                    {
                        expr = Expr {
                            offset: op.start,
                            kind: Kind::Call(format!("xslt:{}", name.local), args.into_iter().flatten().collect()),
                        };
                        continue;
                    }
                    self.validate_function(
                        name,
                        *arity,
                        start,
                        !dynamic && args.iter().all(Option::is_some),
                    )?;
                }
                expr = Expr {
                    offset: op.start,
                    kind: Kind::Invoke(
                        Box::new(Expr {
                            offset: start,
                            kind,
                        }),
                        args,
                    ),
                };
                continue;
            }
            if TYPE_PRECEDENCE.contains(&prec) {
                let operator = self.type_operator(op.text)?;
                expr = Expr {
                    offset: op.start,
                    kind: Kind::Type(operator, Box::new(expr)),
                };
                continue;
            }
            let rhs = self.binary(prec + 1)?;
            expr = Expr {
                offset: op.start,
                kind: Kind::Binary(op.text.into(), Box::new(expr), Box::new(rhs)),
            };
        }
        self.depth -= 1;
        Ok(expr)
    }
    pub(super) fn postfix(&mut self) -> Result<Expr, Error> {
        let offset = self.tokens[self.pos].start;
        let s = self.peek();
        let kind = self.primary(s)?;
        let mut base = Expr { offset, kind };
        let mut postfixes = 0;
        while matches!(self.peek(), "[" | "(" | "?") {
            postfixes += 1;
            if self.depth + postfixes > MAX_PARSE_DEPTH {
                return Err(self.error("postfix nesting limit exceeded"));
            }
            let offset = self.tokens[self.pos].start;
            let kind = if self.take("?") {
                self.lookup(base)?
            } else if self.peek() == "(" {
                Kind::Invoke(Box::new(base), self.arguments()?)
            } else {
                Kind::Filter(Box::new(base), self.predicates()?)
            };
            base = Expr { offset, kind };
        }
        Ok(base)
    }
    pub(super) fn predicates(&mut self) -> Result<Vec<Expr>, Error> {
        let mut list = vec![];
        while self.take("[") {
            list.push(self.sequence()?);
            self.require("]")?;
        }
        Ok(list)
    }
    pub(super) fn arguments(&mut self) -> Result<Vec<Option<Expr>>, Error> {
        self.require("(")?;
        let mut args = vec![];
        if !self.take(")") {
            loop {
                args.push(
                    if self.peek() == "?" && (self.next_is(",") || self.next_is(")")) {
                        self.pos += 1;
                        None
                    } else {
                        Some(self.single()?)
                    },
                );
                if !self.take(",") {
                    break;
                }
            }
            self.require(")")?;
        }
        Ok(args)
    }

    pub(super) fn inline(&mut self, category: Option<types::Category>) -> Result<Kind, Error> {
        self.pos += 2;
        let f = self.function_body(category.map(|c| c == types::Category::Required))?;
        if self.language == Language::XQuery {
            self.inlines.push(f.clone());
        }
        Ok(Kind::Inline(f))
    }

    pub(super) fn function_body(&mut self, updating: Option<bool>) -> Result<Arc<Inline>, Error> {
        let mut params = Vec::new();
        let mut names = std::collections::HashSet::new();
        if !self.take(")") {
            loop {
                if !self.take("$") {
                    return Err(self.coded(XPST0003, "expected function parameter"));
                }
                let offset = self.tokens[self.pos].start;
                let name = self.name("")?;
                if !names.insert(name.clone()) {
                    return Err(Error::new(
                        self.source,
                        offset,
                        XQST0039,
                        "duplicate function parameter",
                    ));
                }
                params.push((name, self.annotation()?));
                if !self.take(",") {
                    break;
                }
            }
            if !self.take(")") {
                return Err(self.coded(
                    XPST0003,
                    "expected comma or closing parenthesis after parameter",
                ));
            }
        }
        if updating == Some(true) && self.peek() == "as" {
            return Err(self.coded(
                XUST0028,
                "updating functions cannot declare a return type in strict mode",
            ));
        }
        let result = self.annotation()?;
        if !self.take("{") {
            return Err(self.coded(XPST0003, "expected function body"));
        }
        let outer = self.scope.len();
        self.scope
            .extend(params.iter().map(|(name, _)| name.clone()));
        let body = if self.peek() == "}" {
            Expr {
                offset: self.tokens[self.pos].start,
                kind: Kind::Sequence(vec![]),
            }
        } else {
            self.sequence()?
        };
        self.require("}")?;
        self.scope.truncate(outer);
        Ok(Arc::new(Inline {
            updating: updating.map(OnceLock::from).unwrap_or_default(),
            params,
            result,
            body,
        }))
    }
    pub(super) fn lookup(&mut self, input: Expr) -> Result<Kind, Error> {
        if self.take("*") {
            return Ok(Kind::Lookup(Box::new(input), None));
        }
        let offset = self.tokens[self.pos].start;
        let token = self.peek();
        let kind = if token == "(" {
            self.primary(token)?
        } else if ncname(token) {
            self.pos += 1;
            Kind::Literal(Atomic::String(token.into()))
        } else if !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit()) {
            let n = Atomic::parse_integer(token).ok_or_else(|| self.error("invalid integer"))?;
            self.pos += 1;
            Kind::Literal(n)
        } else {
            return Err(self.coded(
                XPST0003,
                "expected a lookup name, integer, wildcard or parenthesized expression",
            ));
        };
        Ok(Kind::Lookup(
            Box::new(input),
            Some(Box::new(Expr { offset, kind })),
        ))
    }

    pub(super) fn enclosed(&mut self) -> Result<Expr, Error> {
        let offset = self.tokens[self.pos].start;
        self.require("{")?;
        if self.take("}") {
            return Ok(Expr {
                offset,
                kind: Kind::Sequence(vec![]),
            });
        }
        let expr = self.sequence()?;
        self.require("}")?;
        Ok(expr)
    }

}
