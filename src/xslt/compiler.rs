use super::*;
use patterns::Pattern;
use templates::Policy;
mod accumulators;
mod diagnostics;
mod evaluate;
mod merge;
mod modules;
mod packages;
mod preprocess;
pub(super) use modules::resource;
pub(crate) use packages::PackageScope;
pub use packages::PackageSource;
mod result;
use result::Declarations;
const XSL: &str = "http://www.w3.org/1999/XSL/Transform";

// XSLT 3.0 section 3.9.2 gives 2.0 and 3.0 identical semantics. Validate
// each override where it is declared. Never round a future version down.
fn check_version(value: &str) -> Result<()> {
    let s = value.trim_matches([' ', '\t', '\n', '\r']);
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    if (whole.is_empty() && fraction.is_empty())
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|c| c.is_ascii_digit())
    {
        return Err(error(
            "XTSE0110",
            format!("invalid stylesheet version {value:?}"),
        ));
    }
    if s.starts_with('-')
        || !matches!(whole.trim_start_matches('0'), "2" | "3")
        || !fraction.bytes().all(|c| c == b'0')
    {
        return Err(unsupported("expected XSLT version 2.0 or 3.0"));
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Element<'a> {
    filter: &'a preprocess::Filter,
    locations: &'a HashMap<usize, std::sync::Arc<Location>>,
    doc: &'a Document,
    uri: &'a str,
    declarations: &'a Declarations,
    pre: usize,
}
impl<'a> Element<'a> {
    fn name(self) -> Name<'a> {
        self.doc.name(self.pre).unwrap()
    }
    fn attrs(self) -> impl Iterator<Item = (Name<'a>, &'a str)> {
        self.doc
            .table()
            .attributes(self.pre)
            .unwrap()
            .filter_map(move |i| {
                if self.filter.removed.contains(&i) {
                    return None;
                }
                let mut name = self.doc.name(i).unwrap();
                let value = if let Some(value) = self.filter.shadows.get(&i) {
                    name.local = &name.local[1..];
                    value.as_str()
                } else {
                    self.doc.value(i).unwrap()
                };
                Some((name, value))
            })
    }
    fn attr(self, key: &str) -> Option<&'a str> {
        self.attrs()
            .find(|(n, _)| n.uri.is_empty() && n.local == key)
            .map(|(_, v)| v)
    }
    fn require(self, key: &str) -> Result<&'a str> {
        self.attr(key)
            .ok_or_else(|| error("XTSE0010", format!("{} requires {key}", self.name().local)))
    }
    fn inherited(self, key: &str) -> Option<(Self, &'a str)> {
        std::iter::successors(Some(self), |e| {
            e.doc
                .table()
                .parent(e.pre)
                .filter(|&p| p != 0)
                .map(|pre| Self { pre, ..*e })
        })
        .find_map(|e| {
            let uri = if matches!(key, "space" | "base") {
                "http://www.w3.org/XML/1998/namespace"
            } else if e.name().uri == XSL {
                ""
            } else {
                XSL
            };
            e.attrs()
                .find(|(n, _)| n.local == key && n.uri == uri)
                .map(|(_, v)| (e, v))
        })
    }
    fn option(self, key: &str) -> Option<&'a str> {
        self.inherited(key).map(|(_, v)| v)
    }
    fn context(self) -> Result<StaticContext> {
        let mut sc = StaticContext::default();
        sc.xslt = true;
        sc.xslt_location = self.locations.get(&self.pre).cloned();
        sc.formats = self.declarations.decimals.clone();
        sc.package = self.package_scope().cloned();
        sc.stylesheet_functions = sc
            .package
            .as_ref()
            .map(|p| p.functions.clone())
            .unwrap_or_else(|| self.declarations.functions.clone());
        if let Some(base) = self.option("base") {
            // Relative references require an absolute ancestor or module URI.
            if iri_string::types::IriAbsoluteStr::new(base).is_ok() {
                sc.set_base_uri(base).map_err(|_| error("XTSE0020", base))?;
            }
        }
        sc.schemas = self.declarations.schemas.clone();
        let mut seen = std::collections::HashSet::new();
        for (p, u) in self.doc.namespace_scope(self.pre) {
            if !p.is_empty() && seen.insert(p) {
                sc.namespace(p, u);
            }
        }
        sc.namespace("", self.option("xpath-default-namespace").unwrap_or(""));
        if let Some(list) = self.option("default-collation")
            && !list
                .split_ascii_whitespace()
                .any(|uri| sc.set_default_collation(uri).is_ok())
        {
            return Err(error("XTSE0125", "no supported default collation"));
        }
        Ok(sc)
    }
    fn qname(self, s: &str) -> Result<QName> {
        self.context()?
            .variable_name(s)
            .map_err(|_| error("XTSE0280", s))
    }
    fn mode(self, s: &str) -> Result<Mode> {
        let mode = match s.trim() {
            "#unnamed" => Ok::<Mode, Error>(None),
            "#default" => {
                if let Some((e, value)) = self.inherited("default-mode") {
                    match value.trim() {
                        "#unnamed" => Ok(None),
                        name => Ok(Some(e.qname(name)?)),
                    }
                } else {
                    Ok(None)
                }
            }
            name => Ok(Some(self.qname(name)?)),
        }?;
        self.package_mode(mode)
    }
    fn check(self, allowed: &[&str]) -> Result<()> {
        if let Some(version) = self.attr("version") {
            check_version(version)?;
        }
        for (n, _) in self.attrs() {
            if n.uri.is_empty()
                && !allowed.contains(&n.local)
                && !matches!(
                    n.local,
                    "version"
                        | "default-collation"
                        | "xpath-default-namespace"
                        | "default-mode"
                        | "expand-text"
                        | "exclude-result-prefixes"
                )
            {
                if matches!(
                    self.name().local,
                    "strip-space" | "preserve-space" | "decimal-format"
                ) || (self.name().local == "element" && n.local == "select")
                {
                    return Err(error("XTSE0090", n.local));
                }
                return Err(unsupported(format!("{} @{}", self.name().local, n.local)));
            }
        }
        if self
            .attr("default-mode")
            .is_some_and(|v| v.trim() == "#default")
        {
            return Err(error("XTSE0020", "invalid default mode"));
        }
        Ok(())
    }
    fn content(self) -> impl Iterator<Item = usize> + 'a {
        children(self.doc, self.pre)
            .filter(move |i| !self.filter.removed.contains(i))
            .filter(move |&i| match self.doc.table().records()[i].kind() {
                NodeKind::Element(_) => {
                    // Ignore fallback for implemented instructions, including
                    // when checking whether a select attribute has competing content.
                    !(self.name().uri == XSL
                        && matches!(
                            self.name().local,
                            "sequence"
                                | "fork"
                                | "merge"
                                | "merge-source"
                                | "merge-key"
                                | "merge-action"
                                | "on-empty"
                                | "on-non-empty"
                                | "where-populated"
                                | "value-of"
                                | "map"
                                | "map-entry"
                                | "iterate"
                                | "break"
                                | "next-iteration"
                                | "on-completion"
                                | "catch"
                        )
                        && self
                            .doc
                            .name(i)
                            .is_some_and(|n| n.uri == XSL && n.local == "fallback"))
                }
                NodeKind::Value(ValueKind::Text) => {
                    (self.option("space") == Some("preserve")
                        && !(self.name().uri == XSL
                            && matches!(
                                self.name().local,
                                "attribute-set" | "analyze-string" | "evaluate"
                            )))
                        || !self
                            .doc
                            .value(i)
                            .unwrap()
                            .trim_matches([' ', '\t', '\r', '\n'])
                            .is_empty()
                }
                _ => false,
            })
    }
    fn empty(self) -> Result<()> {
        if self.content().next().is_some() {
            return Err(unsupported(format!("{} content", self.name().local)));
        }
        Ok(())
    }
    fn flag(self, key: &str) -> Result<bool> {
        match self.attr(key).unwrap_or("no").trim() {
            "yes" | "true" | "1" => Ok(true),
            "no" | "false" | "0" => Ok(false),
            _ => Err(error("XTSE0020", key)),
        }
    }
    fn key(self, program: &mut Program) -> Result<()> {
        self.check(&["name", "match", "use", "collation", "composite"])?;
        let name = self.component("key", self.declaration_name()?, 0);
        let composite = self.flag("composite")?;
        let sc = self.context()?;
        // A key's comparison collation does not change XPath's default
        // collation inside its match and use expressions.
        let collation = if let Some(uri) = self.attr("collation") {
            let mut comparison = sc.clone();
            comparison
                .set_default_collation(uri.trim())
                .map_err(|_| error("XTSE1210", uri))?;
            comparison.collation
        } else {
            sc.collation.clone()
        };
        if self.content().any(|pre| {
            self.doc.name(pre).is_some_and(|n| {
                n.uri == XSL && matches!(n.local, "template" | "key" | "function" | "param")
            })
        }) {
            return Err(error("XTSE0010", "misplaced declaration inside xsl:key"));
        }
        let patterns = patterns::split(self.require("match")?, '|')?
            .into_iter()
            .map(|part| {
                Pattern::compile(
                    &sc,
                    self.option("xpath-default-namespace").unwrap_or(""),
                    part,
                )
                .map(|(p, _)| p)
            })
            .collect::<Result<Vec<_>>>()?;
        let init = match (self.attr("use"), self.content().next()) {
            (Some(expr), None) => Initializer::Select(xpath(&sc, expr)?),
            (None, Some(_)) => Initializer::Body(self.body(0)?),
            _ => return Err(error("XTSE1205", "xsl:key requires either use or content")),
        };
        // All declarations contribute, even across import precedence levels.
        let key = program.keys.entry(name.clone()).or_insert_with(|| Key {
            composite,
            collation: collation.clone(),
            declarations: Vec::new(),
        });
        if key.composite != composite {
            return Err(error("XTSE1222", name.local));
        }
        if key.collation.uri() != collation.uri() {
            return Err(error("XTSE1220", name.local));
        }
        key.declarations.push((patterns, init));
        Ok(())
    }
    fn declaration_name(self) -> Result<QName> {
        let raw = self.require("name")?.trim();
        // Diagnose malformed lexical QNames before looking up their prefix.
        if !raw.starts_with("Q{")
            && let Some((_, local)) = raw.split_once(':')
            && !crate::import::ncname(local)
        {
            return Err(error("XTSE0020", raw));
        }
        self.context()?.variable_name(raw).map_err(|e| {
            error(
                if e == crate::query::ErrorCode::XPST0081 {
                    "XTSE0280"
                } else {
                    "XTSE0020"
                },
                raw,
            )
        })
    }
    fn function_key(self) -> Result<(QName, usize)> {
        let name = self.declaration_name()?;
        if name.uri.is_empty() {
            return Err(error("XTSE0740", name.local));
        }
        if matches!(
            name.uri.as_str(),
            XSL | "http://www.w3.org/2005/xpath-functions"
                | "http://www.w3.org/2001/XMLSchema"
                | "http://www.w3.org/2001/XMLSchema-instance"
                | "http://www.w3.org/XML/1998/namespace"
                | "http://www.w3.org/2005/xpath-functions/math"
                | "http://www.w3.org/2005/xpath-functions/map"
                | "http://www.w3.org/2005/xpath-functions/array"
        ) {
            return Err(error("XTSE0080", name.local));
        }
        let arity = self
            .content()
            .take_while(|&pre| {
                self.doc
                    .name(pre)
                    .is_some_and(|n| n.uri == XSL && n.local == "param")
            })
            .count();
        Ok((name, arity))
    }
    fn function(self, arity: usize) -> Result<Function> {
        self.check(&[
            "name",
            "as",
            "override",
            "override-extension-function",
            "new-each-time",
            "cache",
            "streamability",
            "visibility",
        ])?;
        if self.attr("override").is_some()
            && self.attr("override-extension-function").is_some()
            && self.flag("override")? != self.flag("override-extension-function")?
        {
            return Err(error("XTSE0020", "conflicting override attributes"));
        }
        for key in ["override", "override-extension-function", "cache"] {
            self.flag(key)?;
        }
        if let Some(value) = self.attr("new-each-time")
            && value.trim() != "maybe"
        {
            self.flag("new-each-time")?;
        }
        if self
            .attr("streamability")
            .is_some_and(|v| v.trim() != "unclassified")
        {
            return Err(unsupported("streamable stylesheet function"));
        }
        if self
            .attr("visibility")
            .is_some_and(|v| !matches!(v.trim(), "public" | "private" | "final" | "abstract"))
        {
            return Err(error("XTSE0020", "invalid function visibility"));
        }
        let mut names = std::collections::HashSet::new();
        let mut params = Vec::new();
        for pre in self.content().take(arity) {
            let p = Self { pre, ..self };
            if p.attr("select").is_some() || p.content().next().is_some() {
                return Err(error("XTSE0760", "function parameter has a default"));
            }
            if p.attr("required").is_some() && !p.flag("required")? || p.flag("tunnel")? {
                return Err(error("XTSE0020", "invalid function parameter attribute"));
            }
            let b = p.binding(false, 0)?;
            if !names.insert(b.name.clone()) {
                return Err(error("XTSE0580", b.name.local));
            }
            params.push(b);
        }
        let sc = self.context()?;
        let result = self
            .attr("as")
            .map(|s| BindingType::compile(&sc, s).map_err(|e| query_error(e, Some(s))))
            .transpose()?;
        let fresh = self
            .attr("new-each-time")
            .is_some_and(|s| matches!(s.trim(), "yes" | "true" | "1"));
        let stable = self
            .attr("new-each-time")
            .is_some_and(|s| matches!(s.trim(), "no" | "false" | "0"));
        Ok(Function {
            is_abstract: self.attr("visibility") == Some("abstract"),
            public: self
                .attr("visibility")
                .is_some_and(|v| matches!(v.trim(), "public" | "final")),
            cache: stable || self.flag("cache")?,
            fresh,
            params,
            result,
            body: self.body_after(0, arity)?,
        })
    }
    fn binding(self, global: bool, depth: usize) -> Result<Binding> {
        let kind = self.name().local;
        let param = kind == "param";
        self.check(&[
            "name",
            "select",
            "as",
            "tunnel",
            "required",
            "static",
            "visibility",
        ])?;
        if self.attr("visibility").is_some() && (!global || param) {
            return Err(error("XTSE0090", "invalid visibility on binding"));
        }
        if self.attr("static").is_some() && !global
            || self.attr("required").is_some() && !param
            || self.attr("tunnel").is_some() && kind == "variable"
        {
            return Err(error("XTSE0090", kind));
        }
        if global && self.flag("tunnel")? {
            return Err(error("XTSE0020", "global parameter cannot be tunnelled"));
        }
        if self.attr("select").is_some() && self.content().next().is_some() {
            return Err(error(
                "XTSE0620",
                "select and content are mutually exclusive",
            ));
        }
        if self.flag("static")?
            && (self.content().next().is_some()
                || (kind == "variable" && self.attr("select").is_none()))
        {
            return Err(error(
                "XTSE0010",
                "static bindings require a select expression or an empty parameter",
            ));
        }
        let name = self.qname(self.require("name")?)?;
        let sc = if self.flag("static")? {
            self.static_context()?
        } else {
            self.context()?
        };
        let ty = self
            .attr("as")
            .map(|s| BindingType::compile(&sc, s).map_err(|e| query_error(e, Some(s))))
            .transpose()?;
        let required = self.flag("required")?;
        let content = self.content().next().is_some();
        if required && (content || self.attr("select").is_some()) {
            return Err(error("XTSE0010", "required parameter with a default"));
        }
        let init = if let Some(expr) = self.attr("select") {
            Initializer::Select(xpath(&sc, expr)?)
        } else if content || self.attr("visibility") == Some("abstract") {
            Initializer::Body(self.body(depth + 1)?)
        } else {
            Initializer::Empty
        };
        Ok(Binding {
            name,
            param,
            required,
            tunnel: self.flag("tunnel")?,
            ty,
            init,
        })
    }
    fn arguments(self, depth: usize, skip: usize) -> Result<Vec<Binding>> {
        let mut args = vec![];
        let mut names = std::collections::HashSet::new();
        for pre in self.content().skip(skip) {
            if self
                .doc
                .name(pre)
                .is_none_or(|n| n.uri != XSL || n.local != "with-param")
            {
                return Err(unsupported(format!("{} content", self.name().local)));
            }
            let b = Self { pre, ..self }.binding(false, depth)?;
            if !names.insert(b.name.clone()) {
                return Err(error("XTSE0670", b.name.local));
            }
            args.push(b);
        }
        Ok(args)
    }
    fn text(self, text: &str) -> Result<Instruction> {
        match self.option("expand-text").unwrap_or("no").trim() {
            "yes" | "true" | "1" => Ok(Instruction::Text(avt(&self.context()?, text)?)),
            "no" | "false" | "0" => Ok(Instruction::Text(vec![Segment::Text(text.to_owned())])),
            _ => Err(error("XTSE0020", "invalid expand-text")),
        }
    }
    fn choose(self, depth: usize) -> Result<Instruction> {
        self.check(&[])?;
        let mut branches = Vec::new();
        let mut fallback = None;
        for pre in self.content() {
            let child = Self { pre, ..self };
            // xsl:choose has element-only content even under xml:space="preserve".
            if self
                .doc
                .value(pre)
                .is_some_and(|text| text.trim_matches([' ', '\t', '\r', '\n']).is_empty())
            {
                continue;
            }
            let kind = self.doc.name(pre).filter(|n| n.uri == XSL).map(|n| n.local);
            match kind {
                Some("when") if fallback.is_none() => {
                    child.check(&["test"])?;
                    branches.push((
                        xpath(&child.context()?, child.require("test")?)?,
                        child.body(depth + 1)?,
                    ));
                }
                Some("otherwise") if !branches.is_empty() && fallback.is_none() => {
                    child.check(&[])?;
                    fallback = Some(child.body(depth + 1)?);
                }
                _ => {
                    return Err(error(
                        "XTSE0010",
                        "expected xsl:when followed by optional xsl:otherwise",
                    ));
                }
            }
        }
        if branches.is_empty() {
            return Err(error("XTSE0010", "xsl:choose requires xsl:when"));
        }
        Ok(Instruction::Choose(branches, fallback.unwrap_or_default()))
    }

    fn sequence_instruction(self, depth: usize, sc: &StaticContext) -> Result<Instruction> {
        if self.attr("as").is_some() {
            return Err(error("XTSE0090", "unexpected as attribute"));
        }
        self.check(&["select"])?;
        let kind = self.name().local;
        let body = if let Some(source) = self.attr("select") {
            if self.content().next().is_some() {
                return Err(error(
                    "XTSE3185",
                    "select and content are mutually exclusive",
                ));
            }
            let select = Instruction::Sequence(xpath(sc, source)?);
            if kind == "sequence" {
                return Ok(select);
            }
            vec![select]
        } else {
            self.body(depth + 1)?
        };
        Ok(match kind {
            "on-empty" => Instruction::OnEmpty(body),
            "on-non-empty" => Instruction::OnNonEmpty(body),
            _ => Instruction::Block(body),
        })
    }

    // Preserve the fork boundary for single-pass execution.
    fn fork(self, depth: usize) -> Result<Instruction> {
        self.check(&[])?;
        let mut prongs = self.content().peekable();
        let mut first = true;
        while let Some(pre) = prongs.next() {
            match self.doc.name(pre).filter(|n| n.uri == XSL).map(|n| n.local) {
                Some("sequence") => (),
                Some("for-each-group") if first && prongs.peek().is_none() => (),
                _ => return Err(error("XTSE0010", "invalid xsl:fork content")),
            }
            first = false;
        }
        Ok(Instruction::Fork(self.body(depth + 1)?))
    }

    fn body(self, depth: usize) -> Result<Vec<Instruction>> {
        if self.attr("visibility") == Some("abstract")
            && matches!(self.name().local, "template" | "attribute-set" | "variable")
            && self.name().uri == XSL
        {
            return Ok(vec![Instruction::Abstract]);
        }
        self.body_after(depth, 0)
    }
    fn body_after(self, depth: usize, skip: usize) -> Result<Vec<Instruction>> {
        self.body_range(depth, skip, usize::MAX)
    }
    fn body_range(self, depth: usize, skip: usize, limit: usize) -> Result<Vec<Instruction>> {
        if depth > 128 {
            return Err(unsupported("stylesheet nesting limit"));
        }
        let mut out = vec![];
        let mut params = std::collections::HashSet::new();
        // The iterate header has already been consumed. Diagnose misplaced
        // completion before testing the tail position of preceding branches.
        if self.content().skip(skip).take(limit).any(|pre| {
            self.doc
                .name(pre)
                .is_some_and(|n| n.uri == XSL && n.local == "on-completion")
        }) {
            return Err(error("XTSE0010", "misplaced xsl:on-completion"));
        }
        let mut conditional = false;
        for pre in self.content().skip(skip).take(limit) {
            if matches!(out.last(), Some(Instruction::OnEmpty(_))) {
                if self
                    .doc
                    .name(pre)
                    .is_some_and(|n| n.uri == XSL && n.local == "fallback")
                {
                    continue;
                }
                return Err(error("XTSE0010", "xsl:on-empty must be last"));
            }
            let e = Self { pre, ..self };
            let Some(n) = self.doc.name(pre) else {
                out.push(self.text(self.doc.value(pre).unwrap())?);
                continue;
            };
            let sc = e.context()?;
            if self.filter.extensions.contains(n.uri) {
                return Err(unsupported(format!("extension instruction {}", n.local)));
            }
            out.push(if n.uri != XSL {
                let mut attrs = vec![];
                for (a, v) in e.attrs() {
                    if a.uri != XSL {
                        attrs.push((e.alias(a, true), avt(&sc, v)?));
                    } else if a.local.starts_with('_') || a.local=="if" {
                        return Err(error("XTSE0805",a.local));
                    } else if a.local == "version" {
                        check_version(v)?;
                    } else if !matches!(
                        a.local,
                        "xpath-default-namespace"
                            | "default-collation"
                            | "default-mode"
                            | "expand-text"
                            | "use-attribute-sets"
                            | "validation"
                            | "type"
                            | "inherit-namespaces"
                            | "exclude-result-prefixes"
                    ) {
                        return Err(unsupported(a.local));
                    }
                }
                Instruction::Literal(
                    e.alias(n, false),
                    attrs,
                    e.body(depth + 1)?,
                    e.literal_options()?,
                )
            } else {
                match n.local {
                    "strip-space" | "preserve-space" => {
                        return Err(error(
                            "XTSE0010",
                            "whitespace declarations must be top-level",
                        ));
                    }
                    "variable" | "param" => {
                        let b = e.binding(false, depth)?;
                        if b.param {
                            if self.name().uri != XSL
                                || self.name().local != "template"
                                || params.len() != out.len()
                            {
                                return Err(error("XTSE0010", "misplaced template parameter"));
                            }
                            if !params.insert(b.name.clone()) {
                                return Err(error("XTSE0580", b.name.local));
                            }
                        }
                        Instruction::Bind(Box::new(b))
                    }
                    "function" => return Err(error("XTSE0010", "nested xsl:function")),
                    "evaluate" => e.dynamic_xpath(depth,&sc)?,
                    "choose" => e.choose(depth)?,
                    "when" | "otherwise" => {
                        return Err(error("XTSE0010", "branch outside xsl:choose"));
                    }
                    "if" => {
                        e.check(&["test"])?;
                        let test = e.require("test")?;
                        let body = e.body(depth + 1)?;
                        Instruction::Choose(vec![(xpath(&sc, test)?, body)], vec![])
                    }
                    "analyze-string" => e.analyze_string(depth, &sc)?,
                    "matching-substring" | "non-matching-substring" => {
                        return Err(error("XTSE0010", "misplaced substring branch"));
                    }
                    "accumulator" | "accumulator-rule" => return Err(error("XTSE0010", "misplaced accumulator declaration")),
                    "decimal-format" => return Err(error("XTSE0010", "xsl:decimal-format must be top-level")),
                    "merge" => e.merge(depth)?,
                    "merge-key" | "merge-action" | "merge-source" => {
                        return Err(error("XTSE0010", "misplaced merge child"));
                    }
                    "iterate" => e.iterate(depth, &sc)?,
                    "next-iteration" | "break" => e.loop_transfer(depth)?,
                    "for-each" | "for-each-group" | "perform-sort" => e.iteration(depth, &sc)?,
                    "sort" => return Err(error("XTSE0010", "misplaced xsl:sort")),
                    "fallback" => continue,
                    "fork" => e.fork(depth)?,
                    "where-populated" => {
                        if e.attr("select").is_some() {
                            return Err(error("XTSE0090", "select on xsl:where-populated"));
                        }
                        e.check(&[])?;
                        Instruction::WherePopulated(e.body(depth + 1)?)
                    }
                    "sequence" | "on-empty" | "on-non-empty" => {
                        conditional |= n.local != "sequence";
                        e.sequence_instruction(depth, &sc)?
                    }
                    "apply-templates" => {
                        e.check(&["select", "mode"])?;
                        let mode = match e.attr("mode").unwrap_or("#default").trim() {
                            "#current" => None,
                            s => Some(e.mode(s)?),
                        };
                        let (sorts, skip) = e.sorts(depth)?;
                        Instruction::Apply(
                            e.attr("select").map(|s| xpath(&sc, s)).transpose()?,
                            mode,
                            e.arguments(depth, skip)?,
                            sorts,
                        )
                    }
                    "message" | "assert" => e.diagnostic(&sc, depth)?,
                    "map" => {
                        e.check(&[])?;
                        Instruction::Map(e.body(depth + 1)?)
                    }
                    "map-entry" => {
                        e.check(&["key", "select"])?;
                        let key = xpath(&sc, e.require("key")?)?;
                        let value = if let Some(expr) = e.attr("select") {
                            if e.content().next().is_some() {
                                return Err(error("XTSE3280", "map-entry select with content"));
                            }
                            Initializer::Select(xpath(&sc, expr)?)
                        } else {
                            Initializer::Body(e.body(depth + 1)?)
                        };
                        Instruction::MapEntry(Box::new(MapEntry { key, value }))
                    }
                    "source-document" => {
                        e.check(&["href", "streamable", "validation", "use-accumulators"])?;
                        if !matches!(e.attr("validation"), None | Some("strip" | "preserve"))
                        {
                            return Err(unsupported("validated source-document"));
                        }
                        Instruction::SourceDocument(
                            avt(&sc, e.require("href")?)?,
                            xpath(&sc, "if (contains(., '#')) then id(substring-after(., '#'), doc(substring-before(., '#'))) else doc(.)")?,
                            e.accumulator_names()?,
                            e.flag("streamable")?,
                            e.body(depth + 1)?,
                        )
                    }
                    "try" => e.attempt(&sc, depth)?,
                    "catch" => return Err(error("XTSE0010", "misplaced xsl:catch")),
                    "result-document" => e.redirect(&sc, depth)?,
                    "number" => e.number(&sc)?,
                    "value-of" if e.attr("select").is_some() => {
                        e.check(&["select", "separator"])?;
                        if e.content().next().is_some() {
                            return Err(error("XTSE0870", "select with content"));
                        }
                        Instruction::Value(
                            xpath(&sc, e.require("select")?)?,
                            avt(&sc, e.attr("separator").unwrap_or(" "))?,
                        )
                    }
                    "copy"
                    | "copy-of"
                    | "element"
                    | "attribute"
                    | "namespace"
                    | "comment"
                    | "processing-instruction"
                    | "document"
                    | "value-of" => e.construction(&sc, depth)?,
                    "text" => {
                        e.check(&[])?;
                        let mut text = String::new();
                        for i in children(e.doc, pre).filter(|i| !e.filter.removed.contains(i)) {
                            match e.doc.table().records()[i].kind() {
                                NodeKind::Element(_) => {
                                    return Err(error("XTSE0010", "element in xsl:text"));
                                }
                                NodeKind::Value(ValueKind::Text) => {
                                    text.push_str(e.doc.value(i).unwrap())
                                }
                                _ => (),
                            }
                        }
                        e.text(&text)?
                    }
                    "apply-imports" | "next-match" => {
                        e.check(&[])?;
                        Instruction::Resume(n.local == "apply-imports", e.arguments(depth, 0)?)
                    }
                    "call-template" => {
                        e.check(&["name"])?;
                        let name = e.component("template", e.qname(e.require("name")?)?, 0);
                        Instruction::Call(name, e.arguments(depth, 0)?)
                    }
                    _ => return Err(unsupported(format!("xsl:{}", n.local))),
                }
            });
        }
        if conditional {
            // Keep the template signature visible to the named-call linker.
            let body = out.split_off(params.len());
            out.push(Instruction::Conditional(body));
        }
        Ok(out)
    }
}

mod construction;
mod declarations;
mod iteration;
mod number;

impl Compiler {
    /// Resolve template names and compile match patterns and XPath expressions.
    pub fn compile(xml: &str) -> Result<Executable> {
        Self::compile_with_static_parameters(xml, HashMap::new())
    }

    /// Compile with externally supplied atomic values for static stylesheet parameters.
    pub fn compile_with_static_parameters(
        xml: &str,
        parameters: HashMap<QName, Vec<Atomic>>,
    ) -> Result<Executable> {
        Self::compile_with_resolver(xml, parameters, |_| None)
    }

    /// Resolve stylesheet modules, XML schemas and output documents. The host supplies
    /// XML for the declared URI, or None for an unavailable resource.
    pub fn compile_with_resolver(
        xml: &str,
        parameters: HashMap<QName, Vec<Atomic>>,
        resolve: impl Fn(&str) -> Option<String>,
    ) -> Result<Executable> {
        Self::compile_named(xml, "", parameters, resolve)
    }
    /// Supply the principal module name for error reporting. Module resolution
    /// still uses the host's relative URI resolver.
    pub fn compile_named(
        xml: &str,
        name: &str,
        parameters: HashMap<QName, Vec<Atomic>>,
        resolve: impl Fn(&str) -> Option<String>,
    ) -> Result<Executable> {
        Self::compile_with_packages(xml, name, parameters, &[], resolve)
    }
    /// Compile against a host-supplied package library. Package names are
    /// identifiers, never implicit network or filesystem requests.
    pub fn compile_with_packages(
        xml: &str,
        name: &str,
        parameters: HashMap<QName, Vec<Atomic>>,
        library: &[PackageSource<'_>],
        resolve: impl Fn(&str) -> Option<String>,
    ) -> Result<Executable> {
        let empty = Declarations::default();
        let mut graph = modules::Modules::load(xml, name, &resolve, &empty, &parameters)?;
        packages::link(&mut graph, library, &resolve, &parameters, &empty)?;
        // Includes and imports share declarations within one package only.
        let package_id = |i: usize| graph.files[i].filter.scope.as_ref().map_or(0, |s| s.id);
        let mut environments = HashMap::new();
        for i in 0..graph.files.len() {
            if let std::collections::hash_map::Entry::Vacant(slot) =
                environments.entry(package_id(i))
            {
                slot.insert(Element::declarations(
                    &graph,
                    &empty,
                    &resolve,
                    package_id(i),
                )?);
            }
        }
        let env = &environments[&0];
        let root = graph.files[0].root(env);
        let mut exe = Program {
            package: root.filter.scope.clone(),
            default_mode: root.mode("#default")?,
            schemas: env.schemas.clone(),
            ..Default::default()
        };
        let mut globals = std::collections::HashSet::new();
        #[derive(PartialEq, Clone)]
        enum ModeProperty {
            Names(AccumulatorNames),
            Streamable(bool),
            Policy(String),
        }
        let mut mode_properties = HashMap::new();
        let mut accumulator_ranks = HashMap::new();
        let mut global_ids: HashMap<QName, usize> = HashMap::new();
        let mut all_modes = vec![];
        let mut pattern_vars = vec![];
        for (rank, level) in graph.levels.iter().enumerate() {
            let mut names = std::collections::HashSet::new();
            let mut functions = std::collections::HashSet::new();
            let mut variables = std::collections::HashSet::new();
            let mut outputs = serialization::Definitions::default();
            let precedence = templates::Precedence {
                rank,
                first: level.first,
            };
            for &(file, pre) in &level.entries {
                let e = graph.files[file].element(pre, &environments[&package_id(file)]);
                match e.name().local {
                    "merge" | "merge-source" | "merge-key" | "merge-action" | "where-populated"
                    | "on-empty" | "on-non-empty" => {
                        return Err(error("XTSE0010", "expected a sequence constructor"));
                    }
                    "import-schema" | "namespace-alias" | "decimal-format" => (),
                    "strip-space" | "preserve-space" => {
                        let elements = e.require("elements")?;
                        e.check(&["elements"])?;
                        if e.content().next().is_some() {
                            return Err(error("XTSE0260", "whitespace declaration must be empty"));
                        }
                        exe.whitespace.declare(
                            elements,
                            e.name().local == "strip-space",
                            rank,
                            &e.context()?,
                            e.option("xpath-default-namespace").unwrap_or(""),
                        )?;
                    }
                    "key" => e.key(&mut exe)?,
                    "attribute-set" => e.attribute_set(&mut exe)?,
                    "output" => e.output(&mut outputs, &|uri| {
                        resolve(modules::resource(&e.location(uri).ok()?))
                    })?,
                    "character-map" => e.character_map(&mut outputs)?,
                    "variable" | "param" => {
                        let mut b = e.binding(true, 0)?;
                        b.name = e.declared("variable", b.name, 0);
                        if let Some(original) = e.overridden().and_then(|n| global_ids.get(n)) {
                            let prior = &mut exe.globals[*original];
                            if !BindingType::equivalent(&prior.ty, &b.ty) {
                                return Err(error("XTSE3070", &b.name.local));
                            }
                            // Only the overriding parameter receives external values.
                            prior.param = false;
                        }
                        if !variables.insert(b.name.clone()) {
                            return Err(error("XTSE0630", b.name.local));
                        }
                        if e.flag("static")? {
                            b.init = Initializer::Constant(e.filter.constants[&pre].clone());
                            b.param = false;
                        }
                        globals.insert(b.name.clone());
                        if let Some(&id) = global_ids.get(&b.name) {
                            exe.globals[id] = b;
                        } else {
                            global_ids.insert(b.name.clone(), exe.globals.len());
                            exe.globals.push(b);
                        }
                    }
                    "accumulator-rule" => {
                        return Err(error("XTSE0010", "misplaced accumulator rule"));
                    }
                    "accumulator" => {
                        let name = e.declaration_name()?;
                        let entry = accumulator_ranks
                            .entry(name.clone())
                            .or_insert((rank, false));
                        *entry = (
                            rank,
                            entry.0 == rank && exe.accumulators.contains_key(&name),
                        );
                        exe.accumulators.insert(name, e.accumulator()?);
                    }
                    "mode" => {
                        e.check(&[
                            "name",
                            "on-no-match",
                            "on-multiple-match",
                            "streamable",
                            "use-accumulators",
                            "visibility",
                        ])?;
                        let streamable = e.flag("streamable")?;
                        e.empty()?;
                        let mode =
                            e.package_mode(e.attr("name").map(|s| e.qname(s)).transpose()?)?;
                        let rules = exe.modes.entry(mode.clone()).or_default();
                        if e.attr("streamable").is_some() {
                            rules.streamable = streamable;
                        }
                        // Each explicit mode property has independent precedence.
                        // Compare expanded sets, since aliases and order do not matter.
                        for property in [
                            "use-accumulators",
                            "on-no-match",
                            "on-multiple-match",
                            "streamable",
                            "visibility",
                        ] {
                            let Some(raw) = e.attr(property) else {
                                continue;
                            };
                            let value = match property {
                                "use-accumulators" => {
                                    let names = e.accumulator_names()?;
                                    rules.accumulators = names.clone();
                                    ModeProperty::Names(names)
                                }
                                "streamable" => ModeProperty::Streamable(e.flag(property)?),
                                _ => ModeProperty::Policy(raw.trim().to_owned()),
                            };
                            let entry = mode_properties
                                .entry((mode.clone(), property))
                                .or_insert_with(|| (rank, value.clone(), false));
                            if entry.0 == rank {
                                entry.2 |= entry.1 != value;
                            } else {
                                *entry = (rank, value, false);
                            }
                        }
                        if let Some(policy) = e.attr("on-multiple-match") {
                            rules.fail_ties = match policy {
                                "use-last" => false,
                                "fail" => true,
                                _ => return Err(error("XTSE0020", "invalid on-multiple-match")),
                            };
                        }
                        if let Some(policy) = e.attr("on-no-match") {
                            rules.policy = match policy {
                                "text-only-copy" => Policy::Text,
                                "shallow-skip" => Policy::ShallowSkip,
                                "shallow-copy" => Policy::ShallowCopy,
                                "deep-copy" => Policy::DeepCopy,
                                "deep-skip" => Policy::DeepSkip,
                                "fail" => Policy::Fail,
                                other => return Err(unsupported(other)),
                            };
                        }
                    }
                    "function" => {
                        let (name, arity) = e.function_key()?;
                        let key = (e.declared("function", name, arity), arity);
                        if !functions.insert(key.clone()) {
                            return Err(error("XTSE0770", &key.0.local));
                        }
                        let mut function = e.function(key.1)?;
                        if let Some(prior) = e
                            .overridden()
                            .and_then(|n| exe.functions.get(&(n.clone(), arity)))
                            && (!BindingType::equivalent(&prior.result, &function.result)
                                || prior
                                    .params
                                    .iter()
                                    .zip(&function.params)
                                    .any(|(a, b)| !BindingType::equivalent(&a.ty, &b.ty)))
                        {
                            return Err(error("XTSE3070", &key.0.local));
                        }
                        if let Some(scope) = &exe.package {
                            function.public = scope.public("function", &key.0, key.1);
                        }
                        exe.functions.insert(key, function);
                    }
                    "template" => {
                        e.check(&["name", "match", "priority", "mode", "visibility"])?;
                        let id = exe.bodies.len();
                        if let Some(name) = e.attr("name") {
                            let q = e.declared("template", e.qname(name)?, 0);
                            if !names.insert(q.clone()) {
                                return Err(error("XTSE0660", name));
                            }
                            exe.named.insert(q, id);
                        }
                        exe.bodies.push(e.body(0)?);
                        let Some(source) = e.attr("match") else {
                            if e.attr("name").is_none()
                                || e.attr("mode").is_some()
                                || e.attr("priority").is_some()
                            {
                                return Err(error("XTSE0500", "invalid named template"));
                            }
                            continue;
                        };
                        let priority = e
                            .attr("priority")
                            .map(|s| {
                                s.trim()
                                    .parse::<Decimal>()
                                    .map_err(|_| error("XTSE0530", s))
                            })
                            .transpose()?;
                        let modes = e.attr("mode").unwrap_or("#default").trim();
                        if modes.is_empty() {
                            return Err(error("XTSE0550", "empty mode"));
                        }
                        let sc = e.context()?;
                        let parts = patterns::split(source, '|')?;
                        if parts.len() > 1 && parts.iter().any(|s| s.starts_with('.')) {
                            return Err(error(
                                "XTSE0340",
                                "predicate pattern cannot be a union branch",
                            ));
                        }
                        for (branch, part) in parts.into_iter().enumerate() {
                            // With an explicit priority a union is one rule. Otherwise
                            // each alternative participates separately in next-match.
                            let branch = if priority.is_some() { 0 } else { branch };
                            let (pattern, p) = Pattern::compile(
                                &sc,
                                e.option("xpath-default-namespace").unwrap_or(""),
                                part,
                            )?;
                            pattern_vars.extend(pattern.variables().cloned());
                            let p = priority.unwrap_or(p);
                            if modes == "#all" {
                                all_modes.push((pattern, p, id, precedence, branch));
                                continue;
                            }
                            let mut seen = std::collections::HashSet::new();
                            for s in modes.split_ascii_whitespace() {
                                let mode = e.mode(s)?;
                                if !seen.insert(mode.clone()) {
                                    return Err(error("XTSE0550", s));
                                }
                                exe.modes.entry(mode).or_default().add(
                                    pattern.clone(),
                                    p,
                                    id,
                                    precedence,
                                    branch,
                                );
                            }
                        }
                    }
                    name => return Err(unsupported(format!("xsl:{name}"))),
                }
            }
            exe.outputs.overlay(outputs);
        }
        exe.modes.entry(None).or_default();
        exe.modes.entry(exe.default_mode.clone()).or_default();
        for (pattern, p, id, precedence, branch) in all_modes {
            exe.all_modes
                .add(pattern.clone(), p, id, precedence, branch);
            for rules in exe.modes.values_mut() {
                rules.add(pattern.clone(), p, id, precedence, branch);
            }
        }
        for name in pattern_vars {
            if !globals.contains(&name) {
                return Err(error("XPST0008", name.local));
            }
        }
        if mode_properties.values().any(|(_, _, conflict)| *conflict) {
            return Err(error("XTSE0545", "conflicting mode declarations"));
        }
        if let Some((name, _)) = accumulator_ranks
            .iter()
            .find(|(_, (_, duplicate))| *duplicate)
        {
            return Err(error("XTSE3350", &name.local));
        }
        exe.check_sets()?;
        exe.outputs.link()?;
        exe.link_bindings()?;
        Ok(Executable {
            program: exe.into(),
        })
    }
}

fn avt(sc: &StaticContext, source: &str) -> Result<Vec<Segment>> {
    let mut parts = vec![];
    let mut chars = source.char_indices().peekable();
    let mut text = String::new();
    while let Some((i, c)) = chars.next() {
        if !matches!(c, '{' | '}') {
            text.push(c);
            continue;
        }
        if chars.next_if(|(_, n)| *n == c).is_some() {
            text.push(c);
            continue;
        }
        if c == '}' {
            return Err(error("XTSE0370", source));
        }
        if !text.is_empty() {
            parts.push(Segment::Text(std::mem::take(&mut text)));
        }
        let (mut depth, mut quote) = (1, None);
        for (j, c) in chars.by_ref() {
            if let Some(q) = quote {
                if c == q {
                    quote = None;
                }
            } else {
                match c {
                    '\'' | '"' => quote = Some(c),
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            let expr = &source[i + 1..j];
                            if !expr.trim().is_empty() {
                                parts.push(Segment::Expression(xpath(sc, expr)?));
                            }
                            break;
                        }
                    }
                    _ => (),
                }
            }
        }
        if depth != 0 {
            return Err(error("XTSE0350", source));
        }
    }
    if !text.is_empty() {
        parts.push(Segment::Text(text));
    }
    Ok(parts)
}
