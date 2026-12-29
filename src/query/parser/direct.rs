//! XQuery direct constructors switch between XML content and query tokens.
//! Keep absolute byte offsets and postpone parsing holes until all namespace
//! declarations on their start tag are known.
use super::{Arc, Error, ErrorCode, Expr, HashMap, Kind, MAX_PARSE_DEPTH, Parser, StaticContext, Token, lex, ncname, precedence};
use crate::query::Bindings;
use crate::query::ErrorCode::{XPST0003, XPST0081, XQST0022, XQST0040, XQST0070, XQST0071, XQST0085, XQST0090, XQST0118};
use crate::import::valid_chars;
use std::collections::HashSet;

pub(in crate::query) type Constructors<'a> = HashMap<usize, Raw<'a>>;
pub(in crate::query) struct Raw<'a> {
    offset: usize,
    kind: Part<Vec<Token<'a>>>,
}
pub(in crate::query) type Constructor = Part<Expr>;

#[derive(Debug, Clone)]
pub(in crate::query) enum Part<E> {
    Text(String),
    Boundary(String),
    Comment(String),
    Pi(String, String),
    Hole(E),
    Element {
        offset: usize,
        name: String,
        attrs: Vec<(String, Vec<Part<E>>)>,
        children: Vec<Part<E>>,
        namespaces: Arc<Bindings>,
    },
}

// A complete processing instruction takes precedence over '<' followed
// by a unary lookup, even where the parser expects an operator.
fn pi_target(body: &str) -> Option<&str> {
    let end = body.find([' ', '\t', '\r', '\n', '?'])?;
    let (target, tail) = body.split_at(end);
    (ncname(target)
        && !target.eq_ignore_ascii_case("xml")
        && (!tail.starts_with('?') || tail.starts_with("?>")))
    .then_some(target)
}

const MAX_UTF8_CHAR_LEN: usize = 4;

pub(in crate::query) fn starts(rest: &str, out: &[Token<'_>], no_pi_end: &mut bool) -> bool {
    if let Some(body) = rest.strip_prefix("<?") {
        if *no_pi_end || pi_target(body).is_none() {
            return false;
        }
        // A failed search rules out every later PI in this lexer pass.
        *no_pi_end = !body.contains("?>");
        return !*no_pi_end;
    }
    if !rest[1..]
        .chars()
        .next()
        .is_some_and(|c| c == '!' || ncname(c.encode_utf8(&mut [0; MAX_UTF8_CHAR_LEN])))
    {
        return false;
    }
    let Some(prev) = out.last() else { return true };
    let previous = out.iter().rev().nth(1).map(|t| t.text);
    // A keyword used as a variable or path name can precede a comparison.
    // Punctuation such as the opening parenthesis in $rows/(<entry/>) cannot.
    if ncname(prev.text) && matches!(previous, Some("$" | "@" | "/" | "//" | "::" | "?")) {
        return false;
    }
    (prev.text == "updating" && previous == Some("invoke"))
        || (matches!(prev.text, "node" | "nodes")
            && matches!(
                previous,
                Some("insert" | "delete" | "rename" | "replace" | "of")
            ))
        || precedence(prev.text) > 0
        || matches!(
            prev.text,
            "(" | "["
                | "{"
                | ","
                | ";"
                | ":="
                | ":"
                | "case"
                | "return"
                | "with"
                | "into"
                | "before"
                | "after"
                | "as"
                | "then"
                | "else"
                | "in"
                | "satisfies"
                | "where"
                | "when"
                | "by"
                | "/"
                | "//"
        )
}

pub(in crate::query) fn scan<'a>(
    source: &'a str,
    start: usize,
    depth: usize,
    constructors: &mut Constructors<'a>,
) -> Result<(Raw<'a>, usize), Error> {
    let mut reader = Reader {
        source,
        pos: start,
        constructors,
    };
    let kind = reader.node(depth)?;
    Ok((
        Raw {
            offset: start,
            kind,
        },
        reader.pos,
    ))
}

struct Reader<'a, 'b> {
    source: &'a str,
    pos: usize,
    constructors: &'b mut Constructors<'a>,
}
impl<'a> Reader<'a, '_> {
    fn rest(&self) -> &'a str {
        &self.source[self.pos..]
    }
    fn err(&self, msg: &str) -> Error {
        Error::new(self.source, self.pos, XPST0003, msg)
    }
    fn take(&mut self, s: &str) -> bool {
        if !self.rest().starts_with(s) {
            return false;
        }
        self.pos += s.len();
        true
    }
    fn space(&mut self) -> bool {
        let start = self.pos;
        self.pos = self.source.len()
            - self
                .rest()
                .trim_start_matches([' ', '\t', '\n', '\r'])
                .len();
        self.pos != start
    }
    fn name(&mut self) -> Result<&'a str, Error> {
        let name = self
            .rest()
            .split([' ', '\t', '\r', '\n', '/', '>', '=', '?'])
            .next()
            .unwrap_or("");
        if !name
            .split_once(':')
            .map_or_else(|| ncname(name), |(p, n)| ncname(p) && ncname(n))
        {
            return Err(self.err("invalid XML QName"));
        }
        self.pos += name.len();
        Ok(name)
    }
    fn until(&mut self, end: &str) -> Result<String, Error> {
        let (text, _) = self
            .rest()
            .split_once(end)
            .ok_or_else(|| self.err("unterminated XML markup"))?;
        valid_chars(text).map_err(|_| self.err("illegal XML character"))?;
        self.pos += text.len() + end.len();
        Ok(normalize(text))
    }
    fn node(&mut self, depth: usize) -> Result<Part<Vec<Token<'a>>>, Error> {
        if depth > MAX_PARSE_DEPTH {
            return Err(self.err("XML constructor nesting limit exceeded"));
        }
        stacker::maybe_grow(
            crate::query::STACK_RED_ZONE,
            crate::query::STACK_GROW_SIZE,
            || self.node_inner(depth),
        )
    }
    fn node_inner(&mut self, depth: usize) -> Result<Part<Vec<Token<'a>>>, Error> {
        let offset = self.pos;
        if self.take("<!--") {
            let text = self.until("-->")?;
            if text.contains("--") || text.ends_with('-') {
                return Err(self.err("invalid XML comment"));
            }
            return Ok(Part::Comment(text));
        }
        if self.take("<?") {
            let name = pi_target(self.rest())
                .ok_or_else(|| self.err("invalid processing instruction target"))?;
            self.pos += name.len();
            self.space();
            return Ok(Part::Pi(name.into(), self.until("?>")?));
        }
        if !self.take("<") {
            return Err(self.err("expected element"));
        }
        let name = self.name()?;
        let mut attrs = Vec::new();
        let mut children = Vec::new();
        loop {
            let separated = self.space();
            if self.take("/>") {
                break;
            }
            if self.take(">") {
                children = self.parts(None, depth)?;
                if !self.take("</") {
                    return Err(self.err("missing end tag"));
                }
                let closing = self.pos;
                if self.name()? != name {
                    return Err(Error::new(
                        self.source,
                        closing,
                        XQST0118,
                        "mismatched end tag",
                    ));
                }
                self.space();
                if !self.take(">") {
                    return Err(self.err("expected end of closing tag"));
                }
                break;
            }
            if !separated {
                return Err(self.err("expected whitespace before attribute"));
            }
            let attr = self.name()?;
            self.space();
            if !self.take("=") {
                return Err(self.err("expected = after attribute name"));
            }
            self.space();
            let quote = if self.take("\"") {
                "\""
            } else if self.take("'") {
                "'"
            } else {
                return Err(self.err("expected quoted attribute value"));
            };
            attrs.push((attr.into(), self.parts(Some(quote), depth)?));
        }
        Ok(Part::Element {
            offset,
            name: name.into(),
            attrs,
            children,
            namespaces: Arc::default(),
        })
    }

    fn parts(
        &mut self,
        quote: Option<&str>,
        depth: usize,
    ) -> Result<Vec<Part<Vec<Token<'a>>>>, Error> {
        let mut parts = vec![];
        let mut text = String::new();
        let mut significant = quote.is_some();
        loop {
            if self.rest().is_empty() {
                return Err(self.err("unterminated XML constructor"));
            }
            if let Some(q) = quote
                && self.take(q)
            {
                if self.take(q) {
                    text.push_str(q);
                    continue;
                }
                break;
            }
            if self.take("{{") {
                significant = true;
                text.push('{');
                continue;
            }
            if self.take("}}") {
                significant = true;
                text.push('}');
                continue;
            }
            if self.rest().starts_with('}') {
                return Err(self.err("escape a literal } as }}"));
            }
            if self.rest().starts_with(['<', '{']) {
                // Even empty CDATA protects adjacent whitespace from stripping.
                if quote.is_none() && self.take("<![CDATA[") {
                    significant = true;
                    text.push_str(&self.until("]]>")?);
                    continue;
                }
                if !text.is_empty() {
                    let literal = std::mem::take(&mut text);
                    parts.push(if significant {
                        Part::Text(literal)
                    } else {
                        Part::Boundary(literal)
                    });
                }
                significant = quote.is_some();
                if self.take("{") {
                    let tokens = lex(self.source, self.pos, true, depth, self.constructors)?;
                    self.pos = tokens.last().map_or(self.pos, |t| t.start + 1);
                    parts.push(Part::Hole(tokens));
                } else if quote.is_some() {
                    return Err(self.err("unescaped < in attribute"));
                } else if self.rest().starts_with("</") {
                    break;
                } else {
                    parts.push(self.node(depth + 1)?);
                }
                continue;
            }
            let raw = self
                .rest()
                .split(|c| matches!(c, '<' | '{' | '}') || quote.is_some_and(|q| q.starts_with(c)))
                .next()
                .unwrap_or("");
            significant |= !raw.chars().all(|c| matches!(c, ' ' | '\r' | '\n' | '\t'));
            let mut literal = normalize(raw);
            if quote.is_some() {
                literal = literal.replace(['\n', '\t'], " ");
            }
            let decoded = decode_references(&literal)
                .map_err(|code| Error::new(self.source, self.pos, code, "invalid XML reference"))?;
            text.push_str(&decoded);
            self.pos += raw.len();
        }
        if !text.is_empty() {
            parts.push(Part::Text(text));
        }
        Ok(parts)
    }
}
pub(super) fn decode_references(s: &str) -> Result<std::borrow::Cow<'_, str>, ErrorCode> {
    use quick_xml::escape::{
        EscapeError::InvalidCharRef,
        ParseCharRefError::{IllegalCharacter, InvalidCodepoint, InvalidNumber},
    };
    let decoded = quick_xml::escape::unescape(s).map_err(|err| match err {
        InvalidCharRef(IllegalCharacter(_) | InvalidCodepoint(_)) => XQST0090,
        InvalidCharRef(InvalidNumber(e)) if *e.kind() == std::num::IntErrorKind::PosOverflow => {
            XQST0090
        }
        _ => XPST0003,
    })?;
    valid_chars(&decoded).map_err(|_| XQST0090)?;
    Ok(decoded)
}

fn normalize(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

pub(in crate::query) fn resolve<'a>(
    name: &'a str,
    attribute: bool,
    ns: &'a HashMap<String, String>,
) -> Option<crate::Name<'a>> {
    let (prefix, local) = name.split_once(':').unwrap_or(("", name));
    let uri = if prefix.is_empty() {
        if attribute {
            ""
        } else {
            ns.get("").map_or("", String::as_str)
        }
    } else {
        ns.get(prefix)?.as_str()
    };
    Some(crate::Name { prefix, local, uri })
}
pub(in crate::query) fn declaration(name: &str) -> Option<&str> {
    if name == "xmlns" {
        Some("")
    } else {
        name.strip_prefix("xmlns:")
    }
}

impl<'a> Parser<'a, '_> {
    pub(super) fn compile_xml(
        &mut self,
        raw: Raw<'a>,
        context: &StaticContext,
    ) -> Result<Constructor, Error> {
        let mut node = self.compile_part(raw.kind, context, raw.offset)?;
        // An enclosed direct constructor starts a separate tree. Namespace
        // declarations from enclosing tags are in scope before copying.
        if let Part::Element { attrs, .. } = &mut node {
            for prefix in &context.constructor_prefixes {
                if attrs
                    .iter()
                    .any(|(n, _)| declaration(n) == Some(prefix.as_str()))
                {
                    continue;
                }
                let name = if prefix.is_empty() {
                    "xmlns".into()
                } else {
                    format!("xmlns:{prefix}")
                };
                attrs.push((name, vec![Part::Text(context.namespaces[prefix].clone())]));
            }
        }
        Ok(node)
    }
    fn compile_part(
        &mut self,
        part: Part<Vec<Token<'a>>>,
        context: &StaticContext,
        start: usize,
    ) -> Result<Constructor, Error> {
        stacker::maybe_grow(
            crate::query::STACK_RED_ZONE,
            crate::query::STACK_GROW_SIZE,
            || self.compile_inner(part, context, start),
        )
    }
    fn compile_inner(
        &mut self,
        part: Part<Vec<Token<'a>>>,
        context: &StaticContext,
        start: usize,
    ) -> Result<Constructor, Error> {
        Ok(match part {
            Part::Boundary(_) if !self.preserve_space => Part::Text(String::new()),
            Part::Boundary(s) | Part::Text(s) => Part::Text(s),
            Part::Comment(s) => Part::Comment(s),
            Part::Pi(n, s) => Part::Pi(n, s),
            Part::Hole(tokens) => {
                let mut nested = Parser {
                    updates: Default::default(),
                    preserve_space: self.preserve_space,
                    scope: self.scope.clone(),
                    pending: vec![],
                    transforms: vec![],
                    inlines: vec![],
                    externals: vec![],
                    tokens,
                    source: self.source,
                    pos: 0,
                    context,
                    depth: self.depth,
                    language: self.language,
                    constructors: std::mem::take(&mut self.constructors),
                };
                let expr = if nested.peek().is_empty() {
                    Expr {
                        offset: start,
                        kind: Kind::Sequence(vec![]),
                    }
                } else {
                    nested.sequence()?
                };
                if !nested.peek().is_empty() {
                    return Err(nested.coded(XPST0003, "unexpected token in enclosed expression"));
                }
                self.updates.extend(nested.updates);
                self.pending.extend(nested.pending);
                self.transforms.extend(nested.transforms);
                self.inlines.extend(nested.inlines);
                self.externals.extend(nested.externals);
                self.constructors = nested.constructors;
                Part::Hole(expr)
            }
            Part::Element {
                offset,
                name,
                attrs,
                children,
                ..
            } => {
                let fail = |code, msg| Error::new(self.source, offset, code, msg);
                let mut ctx = context.clone();
                let mut declared = HashSet::new();
                for (key, value) in &attrs {
                    if let Some(prefix) = declaration(key) {
                        if !declared.insert(prefix) {
                            return Err(fail(XQST0071, "duplicate namespace declaration"));
                        }
                        let uri = match value.as_slice() {
                            [] => "",
                            [Part::Text(s)] => s.as_str(),
                            _ => return Err(fail(XQST0022, "namespace URI must be literal")),
                        };
                        if !prefix.is_empty() && uri.is_empty() {
                            return Err(fail(XQST0085, "empty prefixed namespace"));
                        }
                        if !crate::storage::valid_declaration(prefix, uri) {
                            return Err(fail(XQST0070, "reserved namespace binding"));
                        }
                        ctx.namespace(prefix, uri);
                        ctx.constructor_prefixes.insert(prefix.into());
                    }
                }
                let check = |s: &str, attr| {
                    resolve(s, attr, &ctx.namespaces)
                        .map(|n| (n.uri.to_owned(), n.local.to_owned()))
                        .ok_or_else(|| fail(XPST0081, "unbound constructor prefix"))
                };
                check(&name, false)?;
                let mut seen = HashSet::new();
                let mut attributes = Vec::new();
                for (key, value) in attrs {
                    if declaration(&key).is_none() && !seen.insert(check(&key, true)?) {
                        return Err(fail(XQST0040, "duplicate attribute name"));
                    }
                    attributes.push((
                        key,
                        value
                            .into_iter()
                            .map(|p| self.compile_part(p, &ctx, offset))
                            .collect::<Result<_, _>>()?,
                    ));
                }
                let children = children
                    .into_iter()
                    .map(|p| self.compile_part(p, &ctx, offset))
                    .collect::<Result<_, _>>()?;
                Part::Element {
                    offset,
                    name,
                    attrs: attributes,
                    children,
                    namespaces: Arc::new(Bindings {
                        prefixes: ctx.namespaces,
                        schemas: ctx.schemas,
                    }),
                }
            }
        })
    }
}
