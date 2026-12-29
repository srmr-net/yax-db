//! FLWOR and quantified binding expressions: for/let/where/group/order/window.
use super::{
    Arc, Binding, Collation, Error, Expr, FlworStage, ForBinding, GroupKey, Kind, Language,
    MAX_FLAT_LETS, MAX_PARSE_DEPTH, OrderKey, Parser, QName, TupleOperation, Window,
    WindowBoundary, types,
};
use crate::query::ErrorCode::{XPST0003, XQST0076, XQST0089, XQST0094, XQST0103};

impl<'a, 'c> Parser<'a, 'c> {
    pub(super) fn empty_order(&mut self) -> Result<bool, Error> {
        if self.take("greatest") {
            Ok(true)
        } else if self.take("least") {
            Ok(false)
        } else {
            Err(self.coded(XPST0003, "expected least or greatest"))
        }
    }

    fn key_collation(&mut self) -> Result<Collation, Error> {
        Ok(if self.take("collation") {
            let literal = self.peek();
            if !literal.starts_with(['\'', '"']) {
                return Err(self.coded(XPST0003, "expected collation URI"));
            }
            let offset = self.tokens[self.pos].start;
            let uri = self.string_literal(literal)?;
            Collation::resolve_at(&uri, self.context.base_uri.as_deref())
                .map_err(|_| Error::new(self.source, offset, XQST0076, "unknown FLWOR collation"))?
        } else {
            self.context.collation.clone()
        })
    }

    fn group_by(
        &mut self,
        outer: usize,
        bindings: &mut Vec<Binding>,
        depth: &mut usize,
    ) -> Result<TupleOperation, Error> {
        self.require("group")?;
        if !self.take("by") {
            return Err(self.coded(XPST0003, "expected group by"));
        }
        let mut keys = Vec::new();
        loop {
            if !self.take("$") {
                return Err(self.coded(XPST0003, "expected grouping variable"));
            }
            let offset = self.tokens[self.pos].start;
            let name = self.name("")?;
            let required = if self.take("as") {
                Some(self.sequence_type()?)
            } else {
                None
            };
            if self.take(":=") {
                if *depth >= MAX_PARSE_DEPTH {
                    return Err(self.error("expression nesting limit exceeded"));
                }
                *depth += 1;
                // A computed grouping specification introduces a binding before
                // grouping, visible to later specifications in the same clause.
                let value = self.single()?;
                bindings.push(Binding::Let(name.clone(), value));
                self.scope.push(name.clone());
            } else if required.is_some() {
                return Err(self.coded(XPST0003, "typed grouping variable requires an initializer"));
            } else if !self.scope[outer..].contains(&name) {
                return Err(Error::new(
                    self.source,
                    offset,
                    XQST0094,
                    "grouping variable must be bound by this FLWOR",
                ));
            }
            let collation = self.key_collation()?;
            keys.retain(|k: &GroupKey| k.name != name);
            keys.push(GroupKey {
                name,
                offset,
                required,
                collation,
            });
            if !self.take(",") {
                break;
            }
        }
        let mut members = Vec::new();
        for name in &self.scope[outer..] {
            if !keys.iter().any(|key| key.name == *name) && !members.contains(name) {
                members.push(name.clone());
            }
        }
        Ok(TupleOperation::Group { keys, members })
    }

    fn order_keys(&mut self) -> Result<Vec<OrderKey>, Error> {
        // Both forms use a stable sort, which is also valid for plain order by.
        self.take("stable");
        if !self.take("order") || !self.take("by") {
            return Err(self.coded(XPST0003, "expected order by"));
        }
        let mut keys = Vec::new();
        loop {
            let expr = self.single()?;
            let descending = self.take("descending");
            if !descending {
                self.take("ascending");
            }
            let empty_greatest = if self.take("empty") {
                self.empty_order()?
            } else {
                self.context.empty_greatest
            };
            let collation = self.key_collation()?;
            if matches!(
                self.peek(),
                "ascending" | "descending" | "empty" | "collation"
            ) {
                return Err(self.coded(XPST0003, "unexpected order modifier"));
            }
            keys.push(OrderKey {
                expr,
                descending,
                empty_greatest,
                collation,
            });
            if !self.take(",") {
                break;
            }
        }
        Ok(keys)
    }

    fn window_boundary(
        &mut self,
        names: &mut std::collections::HashSet<QName>,
    ) -> Result<WindowBoundary, Error> {
        let mut variables = [None, None, None, None];
        for (slot, keyword) in variables.iter_mut().zip(["", "at", "previous", "next"]) {
            if keyword.is_empty() {
                if self.peek() != "$" {
                    continue;
                }
            } else if !self.take(keyword) {
                continue;
            }
            if !self.take("$") {
                return Err(self.coded(XPST0003, "expected window variable"));
            }
            let offset = self.tokens[self.pos].start;
            let name = self.name("")?;
            if !names.insert(name.clone()) {
                return Err(Error::new(
                    self.source,
                    offset,
                    XQST0103,
                    "duplicate window variable",
                ));
            }
            self.scope.push(name.clone());
            *slot = Some(name);
        }
        if !self.take("when") {
            return Err(self.coded(XPST0003, "expected when in window condition"));
        }
        Ok(WindowBoundary {
            variables,
            condition: self.single()?,
        })
    }

    fn window_clause(&mut self) -> Result<Binding, Error> {
        let sliding = self.take("sliding");
        if !sliding {
            self.require("tumbling")?;
        }
        if !self.take("window") || !self.take("$") {
            return Err(self.coded(XPST0003, "expected window variable"));
        }
        let name = self.name("")?;
        let required = self.annotation()?;
        self.require_keyword("in", "expected window input")?;
        let input = self.single()?;
        self.require_keyword("start", "expected window start")?;
        let mut names = std::collections::HashSet::from([name.clone()]);
        let start = self.window_boundary(&mut names)?;
        let only = self.take("only");
        let end = if self.take("end") {
            Some(self.window_boundary(&mut names)?)
        } else if only || sliding {
            return Err(self.coded(XPST0003, "expected window end"));
        } else {
            None
        };
        self.scope.push(name.clone());
        Ok(Binding::Window(Arc::new(Window {
            name,
            required,
            input,
            sliding,
            start,
            end,
            only,
        })))
    }

    pub(super) fn binding_expression(&mut self, first: &str) -> Result<Kind, Error> {
        let quantified = matches!(first, "every" | "some");
        let chain = self.language == Language::XQuery && !quantified;
        let outer = self.scope.len();
        let mut bindings = Vec::new();
        let mut stages = Vec::new();
        let mut clause = first;
        let mut flat_lets = 0;
        let mut depth = self.depth;
        self.pos += 1;
        loop {
            if chain && clause == "let" {
                flat_lets += 1;
                if flat_lets > MAX_FLAT_LETS {
                    return Err(self.error("too many let bindings"));
                }
            } else {
                if depth >= MAX_PARSE_DEPTH {
                    return Err(self.error("expression nesting limit exceeded"));
                }
                depth += 1;
            }
            if chain && clause == "for" && matches!(self.peek(), "sliding" | "tumbling") {
                bindings.push(self.window_clause()?);
            } else {
                self.require("$")?;
                let name = self.name("")?;
                let required = if self.language == Language::XQuery && self.take("as") {
                    if self.peek() == "in" {
                        return Err(self.coded(XPST0003, "expected binding type"));
                    }
                    Some(self.sequence_type()?)
                } else {
                    None
                };
                let xquery_for = chain && clause == "for";
                let allowing_empty = xquery_for && self.take("allowing");
                if allowing_empty && !self.take("empty") {
                    return Err(self.coded(XPST0003, "expected empty after allowing"));
                }
                let position = if xquery_for && self.take("at") {
                    if !self.take("$") {
                        return Err(self.coded(XPST0003, "expected positional variable"));
                    }
                    let offset = self.tokens[self.pos].start;
                    let pos = self.name("")?;
                    if pos == name {
                        return Err(Error::new(
                            self.source,
                            offset,
                            XQST0089,
                            "positional and item variables must differ",
                        ));
                    }
                    Some(pos)
                } else {
                    None
                };
                if (xquery_for || quantified) && matches!(self.peek(), "as" | "at" | "allowing") {
                    return Err(self.coded(XPST0003, "misplaced for binding modifier"));
                }
                self.require(if clause == "let" { ":=" } else { "in" })?;
                // Initializers can see earlier bindings of the same name.
                let mut value = self.single()?;
                if (xquery_for || quantified) && matches!(self.peek(), "as" | "at" | "allowing") {
                    return Err(self.coded(XPST0003, "for modifiers must precede in"));
                }
                self.scope.push(name.clone());
                bindings.push(if clause == "let" {
                    if let Some(target) = required {
                        value = Expr {
                            offset: value.offset,
                            kind: Kind::Type(types::Operator::Declared(target), Box::new(value)),
                        };
                    }
                    Binding::Let(name, value)
                } else {
                    self.scope.extend(position.iter().cloned());
                    Binding::For(
                        Arc::new(ForBinding {
                            name,
                            position,
                            allowing_empty,
                            required,
                        }),
                        value,
                    )
                });
                if self.take(",") {
                    if self.peek() != "$" {
                        return Err(self.coded(XPST0003, "expected another variable binding"));
                    }
                    continue;
                }
            }
            while chain
                && matches!(
                    self.peek(),
                    "where" | "stable" | "order" | "group" | "count"
                )
            {
                if self.take("count") {
                    if depth >= MAX_PARSE_DEPTH {
                        return Err(self.error("expression nesting limit exceeded"));
                    }
                    depth += 1;
                    if !self.take("$") {
                        return Err(self.coded(XPST0003, "expected count variable"));
                    }
                    let name = self.name("")?;
                    if self.peek() == "," {
                        return Err(self.coded(XPST0003, "expected one count variable"));
                    }
                    self.scope.push(name.clone());
                    bindings.push(Binding::Count(name));
                } else if self.take("where") {
                    if depth >= MAX_PARSE_DEPTH {
                        return Err(self.error("expression nesting limit exceeded"));
                    }
                    depth += 1;
                    bindings.push(Binding::Where(self.single()?));
                } else {
                    let operation = if self.peek() == "group" {
                        self.group_by(outer, &mut bindings, &mut depth)?
                    } else {
                        TupleOperation::Order(self.order_keys()?)
                    };
                    stages.push(FlworStage {
                        bindings: std::mem::take(&mut bindings),
                        operation,
                    });
                }
            }
            if chain
                && (matches!(self.peek(), "let" | "for") && self.next_is("$")
                    || self.peek() == "for"
                        && (self.next_is("tumbling") || self.next_is("sliding")))
            {
                clause = self.peek();
                self.pos += 1;
                continue;
            }
            break;
        }
        if chain && !self.take("return") {
            return Err(self.coded(XPST0003, "expected FLWOR clause or return"));
        } else if !chain {
            self.require(if quantified { "satisfies" } else { "return" })?;
        }
        let mut body = self.single()?;
        self.scope.truncate(outer);
        if bindings
            .iter()
            .any(|b| matches!(b, Binding::Window(_) | Binding::Count(_)))
        {
            stages.push(FlworStage {
                bindings: std::mem::take(&mut bindings),
                operation: TupleOperation::Emit,
            });
        }
        // Keep clauses after the final grouping or sort (or the entire unsorted query) lazy.
        for binding in bindings.into_iter().rev() {
            let tail = Box::new(body);
            body = match binding {
                Binding::Window(_) | Binding::Count(_) => {
                    return Err(self.error("internal parser state"));
                }
                Binding::Let(name, source) => Expr {
                    offset: source.offset,
                    kind: Kind::Let(name, Box::new(source), tail),
                },
                Binding::For(binding, source) => Expr {
                    offset: source.offset,
                    kind: if quantified {
                        Kind::Quantified(first == "every", binding, Box::new(source), tail)
                    } else {
                        Kind::For(binding, Box::new(source), tail)
                    },
                },
                Binding::Where(condition) => {
                    let offset = condition.offset;
                    Expr {
                        offset,
                        kind: Kind::If {
                            condition: Box::new(condition),
                            then_branch: tail,
                            else_branch: Box::new(Expr {
                                offset,
                                kind: Kind::Sequence(vec![]),
                            }),
                        },
                    }
                }
            };
        }
        if stages.is_empty() {
            Ok(body.kind)
        } else {
            Ok(Kind::Flwor(stages.into(), Arc::new(body)))
        }
    }

}
