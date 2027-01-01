//! Primary expressions, literals, computed/string constructors, pragmas,
//! and function calls.
use super::{
    AnnotationSite, Arc, Atomic, Computed, Decimal, Error, Expr, FN, Kind, Language, Parser,
    STRING_CONSTRUCTOR_DELIM_LEN, Start, XS, functions, ncname, resolve_eqname, schema, validation,
};
use super::declarations::{reserved_function_name, user_namespace};
use crate::query::ErrorCode::{FOAR0002, XPST0003, XQST0079, XQST0104, XQST0125};

impl<'a, 'c> Parser<'a, 'c> {
    pub(super) fn named_constructor(keyword: &str) -> bool {
        matches!(
            keyword,
            "element" | "attribute" | "processing-instruction" | "namespace"
        )
    }

    pub(super) fn starts_computed_constructor(&self, keyword: &str) -> bool {
        let named = Self::named_constructor(keyword);
        (named || matches!(keyword, "text" | "comment" | "document"))
            && (self.next_is("{")
                || named
                    && self.tokens.get(self.pos + 2).is_some_and(|t| t.text == "{")
                    && !self.next_is("("))
    }

    pub(super) fn computed_constructor(&mut self, keyword: &str) -> Result<Option<Kind>, Error> {
        if !self.starts_computed_constructor(keyword) {
            return Ok(None);
        }
        self.pos += 1;
        let constructor = if Self::named_constructor(keyword) {
            let name = if self.peek() == "{" {
                self.enclosed()?
            } else {
                let offset = self.tokens[self.pos].start;
                let lexical = self.peek();
                let atom = if matches!(keyword, "processing-instruction" | "namespace") {
                    if !ncname(lexical) {
                        return Err(self.coded(XPST0003, "expected NCName"));
                    }
                    self.pos += 1;
                    Atomic::String(lexical.into())
                } else {
                    let default = if keyword == "element" {
                        self.context.namespaces.get("").map_or("", String::as_str)
                    } else {
                        ""
                    };
                    let q = self.name(default)?;
                    if !ncname(&q.local) {
                        return Err(Error::new(
                            self.source,
                            offset,
                            XPST0003,
                            "invalid constructor name",
                        ));
                    }
                    if lexical.starts_with("Q{") {
                        Atomic::QName(q)
                    } else {
                        schema::derived("QName", lexical.into(), Some(Atomic::QName(q)))
                    }
                };
                Expr {
                    offset,
                    kind: Kind::Literal(atom),
                }
            };
            let body = self.enclosed()?;
            match keyword {
                "element" => Computed::Element(
                    name,
                    body,
                    self.context
                        .constructor_prefixes
                        .iter()
                        .map(|p| (p.clone(), self.context.namespaces[p].clone()))
                        .collect(),
                ),
                "attribute" => Computed::Attribute(name, body),
                "namespace" => Computed::Namespace(name, body),
                _ => Computed::Pi(name, body),
            }
        } else {
            let body = self.enclosed()?;
            match keyword {
                "text" => Computed::Text(body),
                "comment" => Computed::Comment(body),
                _ => Computed::Document(body),
            }
        };
        Ok(Some(Kind::Computed(Arc::new(constructor))))
    }

    pub(super) fn string_constructor(&mut self) -> Result<Kind, Error> {
        let mut parts = vec![];
        let mut start = self.tokens[self.pos].start + STRING_CONSTRUCTOR_DELIM_LEN;
        self.pos += 1;
        loop {
            let end = self.tokens[self.pos].start;
            if start < end {
                let text = self.source[start..end]
                    .replace("\r\n", "\n")
                    .replace('\r', "\n");
                parts.push(Expr {
                    offset: start,
                    kind: Kind::Literal(Atomic::String(text)),
                });
            }
            if self.take("]``") {
                break;
            }
            self.require("`{")?;
            if self.peek() != "}`" {
                parts.push(self.sequence()?);
            }
            start = self.tokens[self.pos].start + 2;
            self.require("}`")?;
        }
        Ok(Kind::StringConstructor(parts))
    }
    pub(super) fn extension(&mut self) -> Result<Kind, Error> {
        while let Some(raw) = self.peek().strip_prefix("(#") {
            let body = raw[..raw.len() - 2].trim_start();
            let from = if body.starts_with("Q{") {
                body.find('}')
                    .ok_or_else(|| self.coded(XPST0003, "invalid pragma EQName"))?
                    + 1
            } else {
                0
            };
            let end = body[from..]
                .find(char::is_whitespace)
                .map_or(body.len(), |i| i + from);
            let name = &body[..end];
            resolve_eqname(name, &self.context.namespaces)
                .map_err(|code| self.coded(code, "invalid pragma name"))?;
            self.pos += 1;
        }
        if self.peek() != "{" {
            return Err(self.coded(XPST0003, "expected extension body"));
        }
        if self.next_is("}") {
            return Err(self.coded(XQST0079, "unknown pragma requires a fallback expression"));
        }
        Ok(Kind::Sequence(vec![self.enclosed()?]))
    }
    pub(super) fn primary(&mut self, s: &str) -> Result<Kind, Error> {
        if self.language == Language::XQuery {
            if s == "validate"
                && ["{", "strict", "lax", "type"]
                    .iter()
                    .any(|t| self.next_is(t))
            {
                self.pos += 1;
                let mut mode = validation::Mode::Strict;
                if self.take("type") {
                    let default = self.context.namespaces.get("").map_or("", String::as_str);
                    let q = self.name(default)?;
                    mode = if q.uri == XS && q.local == "untyped" {
                        validation::Mode::Untyped
                    } else {
                        validation::Mode::Type(
                            self.context
                                .schemas
                                .type_id(&q.uri, &q.local)
                                .ok_or_else(|| self.coded(XQST0104, "unknown validation type"))?,
                        )
                    };
                } else if self.take("lax") {
                    mode = validation::Mode::Lax;
                } else {
                    self.take("strict");
                }
                self.require("{")?;
                if self.peek() == "}" {
                    return Err(self.coded(XPST0003, "expected validation expression"));
                }
                let arg = self.sequence()?;
                self.require("}")?;
                if matches!(self.peek(), "/" | "//" | "[" | "?" | "(" | "!") {
                    return Err(self.coded(
                        XPST0003,
                        "parenthesize validate before a path or postfix expression",
                    ));
                }
                return Ok(Kind::Validate(mode, Box::new(arg)));
            }
            if s == "``[" {
                return self.string_constructor();
            }
            if s.starts_with("(#") {
                return self.extension();
            }
            if matches!(s, "ordered" | "unordered") && self.next_is("{") {
                self.pos += 1;
                return Ok(Kind::Sequence(vec![self.enclosed()?]));
            }
            if s == "%" {
                let (visibility, category) = self.annotations(AnnotationSite::Inline)?;
                if visibility.is_some() {
                    return Err(self.coded(XQST0125, "inline functions cannot declare visibility"));
                }
                if self.peek() != "function" || !self.next_is("(") {
                    return Err(self.coded(XPST0003, "expected inline function"));
                }
                return self.inline(category);
            }
        }
        if self.language == Language::XQuery
            && let Some(kind) = self.computed_constructor(s)?
        {
            return Ok(kind);
        }
        if self.language == Language::XQuery
            && s.starts_with('<')
            && let Some(raw) = self.constructors.remove(&self.tokens[self.pos].start)
        {
            self.pos += 1;
            return Ok(Kind::Direct(Arc::new(self.compile_xml(raw, self.context)?)));
        }
        if self.take("?") {
            return self.lookup(Expr {
                offset: self.tokens[self.pos - 1].start,
                kind: Kind::Context,
            });
        }
        if s == "map" && self.next_is("{") {
            self.pos += 2;
            let mut pairs = vec![];
            if !self.take("}") {
                loop {
                    if self.peek() == "}" {
                        return Err(self.coded(XPST0003, "expected a map entry after comma"));
                    }
                    let k = self.single()?;
                    if !self.take(":") {
                        return Err(self.coded(XPST0003, "expected : after map key"));
                    }
                    pairs.push((k, self.single()?));
                    if !self.take(",") {
                        break;
                    }
                }
                self.require("}")?
            }
            return Ok(Kind::Map(pairs));
        }
        let curly = s == "array" && self.next_is("{");
        if curly || s == "[" {
            self.pos += if curly { 2 } else { 1 };
            let end = if curly { "}" } else { "]" };
            let mut v = vec![];
            if !self.take(end) {
                loop {
                    v.push(self.single()?);
                    if !self.take(",") {
                        break;
                    }
                }
                self.require(end)?
            }
            return Ok(Kind::Array(v, curly));
        }
        if s == "function" && self.next_is("(") {
            return self.inline(None);
        }
        if s == "!" {
            return Err(self.coded(XPST0003, "simple map requires a left operand"));
        }
        if s == "if" && self.next_is("(") {
            return Err(self.coded(XPST0003, "parenthesize a conditional used as an operand"));
        }
        if self.take("(") {
            if self.take(")") {
                return Ok(Kind::Sequence(vec![]));
            }
            let expr = self.sequence()?;
            self.require(")")?;
            return Ok(Kind::Sequence(vec![expr]));
        }
        if self.take(".") {
            return Ok(Kind::Context);
        }
        if self.take("$") {
            let offset = self.tokens[self.pos - 1].start;
            let name = self.name("")?;
            if !self.scope.contains(&name) {
                self.externals.push((name.clone(), offset));
            }
            return Ok(Kind::Variable(name));
        }
        if s == "for" && self.language == Language::XQuery {
            if self.next_is("window")
                && self.tokens.get(self.pos + 2).is_some_and(|t| t.text == "$")
            {
                return Err(self.coded(XPST0003, "expected sliding or tumbling before window"));
            }
            if self.next_is("tumbling") || self.next_is("sliding") {
                return self.binding_expression(s);
            }
        }
        if matches!(s, "for" | "let" | "every" | "some") && self.next_is("$") {
            return self.binding_expression(s);
        }
        if s.starts_with(['\'', '"']) {
            return Ok(Kind::Literal(Atomic::String(self.string_literal(s)?)));
        }
        if s != ".." && s.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            let n = s;
            let bad = || self.error("invalid or out-of-range number");
            let atomic = if n.contains(['e', 'E']) {
                Atomic::Double(n.parse().map_err(|_| bad())?)
            } else if n.contains('.') {
                Atomic::Decimal(Decimal::from_str_exact(n).map_err(|_| bad())?)
            } else {
                Atomic::parse_integer(n).ok_or_else(bad)?
            };
            self.pos += 1;
            return Ok(Kind::Literal(atomic));
        }
        if self.next_is("#") {
            if reserved_function_name(s) {
                return Err(self.coded(XPST0003, "reserved function name"));
            }
            let start = self.tokens[self.pos].start;
            let name = self.name(&self.context.function_namespace)?;
            self.require("#")?;
            let digits = self.peek();
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(self.coded(XPST0003, "expected integer function arity"));
            }
            let arity = digits
                .parse::<usize>()
                .map_err(|_| self.coded(FOAR0002, "function arity out of range"))?;
            self.pos += 1;
            if !(self.context.xslt && name.uri == FN && arity == 0
                && matches!(name.local.as_str(), "current-output-uri" | "current-group" | "current-grouping-key"))
            {
                self.validate_function(&name, arity, start, false)?;
            }
            return Ok(Kind::Reference(name, arity));
        }
        if self.function_call() {
            if reserved_function_name(s) {
                return Err(self.coded(XPST0003, "reserved function name"));
            }
            let start = self.tokens[self.pos].start;
            let name = self.name(&self.context.function_namespace)?;
            let args = self.arguments()?;
            if self.context.xslt && name.uri == FN && matches!(name.local.as_str(), "regex-group" | "accumulator-before" | "accumulator-after")
                && args.len() == 1 && args[0].is_some()
            {
                return Ok(Kind::Call(format!("xslt:{}", name.local), args.into_iter().flatten().collect()));
            }
            if self.context.xslt && name.uri == FN && name.local == "key"
                && matches!(args.len(), 2 | 3) && args.iter().all(Option::is_some)
            {
                return Ok(Kind::Call("xslt:key".into(), args.into_iter().flatten().collect()));
            }
            if (self.context.xslt || self.context.xslt_static) && name.uri == FN && matches!(name.local.as_str(), "element-available" | "system-property")
                && args.len() == 1 && args[0].is_some()
            {
                return Ok(Kind::Call(format!("xslt:{}", name.local), args.into_iter().flatten().collect()));
            }
            if (self.context.xslt || self.context.xslt_static) && name.uri == FN && name.local == "function-available"
                && matches!(args.len(), 1 | 2) && args.iter().all(Option::is_some)
            {
                return Ok(Kind::Call("xslt:function-available".into(), args.into_iter().flatten().collect()));
            }
            if self.context.xslt && name.uri == FN && matches!(name.local.as_str(), "unparsed-entity-uri" | "unparsed-entity-public-id")
                && args.len() == 1 && args[0].is_some()
            {
                return Ok(Kind::Call(format!("xslt:{}", name.local), args.into_iter().flatten().collect()));
            }
            if self.context.xslt && name.uri == FN && matches!(name.local.as_str(), "copy-of" | "snapshot")
                && args.len() <= 1 && args.iter().all(Option::is_some)
            {
                return Ok(Kind::Call(name.local, args.into_iter().flatten().collect()));
            }
            if self.context.xslt && name.uri == FN && args.is_empty()
                && matches!(name.local.as_str(), "current" | "current-output-uri" | "current-group" | "current-grouping-key")
            {
                if self.context.xslt_pattern && matches!(name.local.as_str(), "current-group" | "current-grouping-key") {
                    let code = if name.local == "current-group" {
                        crate::query::ErrorCode::XTSE1060
                    } else {
                        crate::query::ErrorCode::XTSE1070
                    };
                    return Err(self.coded(code, "grouping function in XSLT pattern"));
                }
                return Ok(Kind::Call(name.local, vec![]));
            }
            self.validate_function(&name, args.len(), start, args.iter().all(Option::is_some))?;
            if user_namespace(&name)
                || (name.uri == FN && name.local == "put")
                || args.iter().any(Option::is_none)
            {
                let target = Expr {
                    offset: start,
                    kind: Kind::Reference(name, args.len()),
                };
                return Ok(Kind::Invoke(Box::new(target), args));
            }
            let mut args: Vec<_> = args.into_iter().flatten().collect();
            if name.uri == XS {
                return Ok(Kind::Constructor(name.local, Box::new(args.remove(0))));
            }
            return Ok(Kind::Call(
                functions::signatures::key(&name).into_owned(),
                args,
            ));
        }
        self.path(if matches!(s, "/" | "//") {
            Start::Root
        } else {
            Start::Focus
        })
    }
    pub(super) fn function_call(&self) -> bool {
        self.next_is("(")
            && !matches!(
                self.peek(),
                "/" | "//"
                    | "node"
                    | "text"
                    | "comment"
                    | "processing-instruction"
                    | "element"
                    | "attribute"
                    | "document-node"
                    | "schema-element"
                    | "schema-attribute"
                    | "namespace-node"
            )
    }
}
