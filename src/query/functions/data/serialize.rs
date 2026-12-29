//! Normalize both forms of serialization parameters before choosing an output method.
use super::{Atomic, DynamicContext, Item, Node, NodeKind, Result, Sequence, TYPE, ValueKind, collections, resolve_uri};
use crate::query::{ARRAY_NS, FN, MAP_NS, MATH_NS, Query, XS, resolve_eqname};
use crate::query::ErrorCode::{SENR0001, SEPM0004, SEPM0009, SEPM0010, SEPM0016, SEPM0017, SEPM0018, SEPM0019, SERE0008, SERE0014, SERE0015, SERE0020, SERE0022, SERE0023, SESU0007, SESU0011, SESU0013, XQST0119};
use crate::query::functions::nodes;
use crate::query::operators::Fault;
use crate::Document;
use crate::export::Output;
use std::collections::{HashMap, HashSet};
use std::io::Write;
const NS: &str = "http://www.w3.org/2010/xslt-xquery-serialization";
const BAD: Fault = (SEPM0017, "invalid serialization parameter element");
const WRITE: Fault = (SENR0001, "cannot serialize item");
#[derive(Default)]
struct Params {
    values: HashMap<String, String>,
    xml: Output,
}
fn boolean(key: &str) -> bool {
    matches!(
        key,
        "indent"
            | "omit-xml-declaration"
            | "allow-duplicate-names"
            | "byte-order-mark"
            | "escape-uri-attributes"
            | "include-content-type"
            | "undeclare-prefixes"
    )
}
fn elements(d: &Document, p: usize) -> impl Iterator<Item = usize> + '_ {
    std::iter::successors(d.table().first_child(p), |&i| d.table().next_sibling(i))
        .filter(|&i| matches!(d.table().records()[i].kind(), NodeKind::Element(_)))
}
fn attributes(d: &Document, p: usize) -> Result<HashMap<&str, &str>> {
    let mut result = HashMap::new();
    for i in d.table().attributes(p).ok_or(BAD)? {
        let n = d.name(i).ok_or(BAD)?;
        if n.uri.is_empty() {
            result.insert(n.local, d.value(i).ok_or(BAD)?);
        }
    }
    Ok(result)
}
impl Params {
    fn get<'a>(&'a self, k: &str, default: &'a str) -> &'a str {
        self.values.get(k).map_or(default, String::as_str)
    }
    fn character(&mut self, key: &str, value: &str, bad: Fault) -> Result<()> {
        let mut chars = key.chars();
        let c = chars.next().ok_or(bad)?;
        if chars.next().is_some() {
            return Err(bad);
        }
        if self.xml.replacements.insert(c, value.into()).is_some() {
            return Err((SEPM0018, "duplicate character mapping"));
        }
        Ok(())
    }
    fn names(&mut self, key: &str) -> &mut Vec<(String, String)> {
        if key == "cdata-section-elements" {
            &mut self.xml.cdata
        } else {
            &mut self.xml.suppress
        }
    }
    fn element(&mut self, node: &Node<'_>) -> Result<()> {
        let d = node.document();
        let p = node.pre();
        if !d
            .name(p)
            .is_some_and(|n| n.uri == NS && n.local == "serialization-parameters")
        {
            return Err(TYPE);
        }
        if !attributes(d, p)?.is_empty() {
            return Err(BAD);
        }
        let mut seen = HashSet::new();
        for i in elements(d, p) {
            let n = d.name(i).ok_or(BAD)?;
            let key = n.local;
            if !seen.insert((n.uri, key)) {
                return Err((SEPM0019, "duplicate serialization parameter"));
            }
            if n.uri.is_empty() {
                return Err(BAD);
            }
            if n.uri != NS {
                continue;
            }
            let attrs = attributes(d, i)?;
            if key == "use-character-maps" {
                if !attrs.is_empty() {
                    return Err(BAD);
                }
                for j in elements(d, i) {
                    let q = d.name(j).ok_or(BAD)?;
                    let a = attributes(d, j)?;
                    if q.uri != NS
                        || q.local != "character-map"
                        || a.len() != 2
                        || elements(d, j).next().is_some()
                    {
                        return Err(BAD);
                    }
                    self.character(
                        a.get("character").ok_or(BAD)?,
                        a.get("map-string").ok_or(BAD)?,
                        BAD,
                    )?;
                }
                continue;
            }
            if attrs.len() != 1 || elements(d, i).next().is_some() {
                return Err(BAD);
            }
            let value = *attrs.get("value").ok_or(BAD)?;
            let value = if key == "item-separator" {
                value
            } else {
                value.trim()
            };
            if matches!(key, "cdata-section-elements" | "suppress-indentation") {
                let ns = nodes::bindings(d, i);
                for name in value.split_whitespace() {
                    if let Some((uri, local)) =
                        name.strip_prefix("Q{").and_then(|s| s.split_once('}'))
                    {
                        self.names(key).push((uri.into(), local.into()));
                        continue;
                    }
                    let (prefix, local) = name.split_once(':').unwrap_or(("", name));
                    let uri = if prefix.is_empty() {
                        ns.get("").copied().unwrap_or("")
                    } else {
                        *ns.get(prefix).ok_or(BAD)?
                    };
                    self.names(key).push((uri.into(), local.into()));
                }
            } else if boolean(key) || key == "standalone" {
                let v = match value {
                    "yes" | "true" | "1" => "yes",
                    "no" | "false" | "0" => "no",
                    "omit" if key == "standalone" => "omit",
                    _ => return Err(BAD),
                };
                self.values.insert(key.into(), v.into());
            } else if matches!(
                key,
                "method"
                    | "json-node-output-method"
                    | "encoding"
                    | "version"
                    | "html-version"
                    | "media-type"
                    | "doctype-system"
                    | "doctype-public"
                    | "item-separator"
                    | "normalization-form"
            ) {
                self.values.insert(key.into(), value.into());
            } else {
                return Err(BAD);
            }
        }
        Ok(())
    }
    fn map(&mut self, entries: &[(Atomic, Sequence<'_>)]) -> Result<()> {
        for (key, seq) in entries {
            let Atomic::String(key) = key else { continue };
            let value = match key.as_str() {
                "use-character-maps" => {
                    let [Item::Function(map)] = seq.as_slice() else {
                        return Err(TYPE);
                    };
                    for (k, v) in map.as_map().ok_or(TYPE)? {
                        let (Atomic::String(c), [Item::Atomic(Atomic::String(s))]) =
                            (k, v.as_slice())
                        else {
                            return Err(TYPE);
                        };
                        self.character(
                            c,
                            s,
                            (SEPM0016, "character map key must be a single character"),
                        )?;
                    }
                    continue;
                }
                "cdata-section-elements" | "suppress-indentation" => {
                    for v in collections::expand(seq).iter() {
                        let Item::Atomic(a) = v else { return Err(TYPE) };
                        let Atomic::QName(q) = a.primitive() else {
                            return Err(TYPE);
                        };
                        self.names(key).push((q.uri.clone(), q.local.clone()));
                    }
                    continue;
                }
                "standalone" if seq.is_empty() => continue,
                k if boolean(k) || k == "standalone" => match seq.as_slice() {
                    [Item::Atomic(Atomic::UntypedAtomic(s))] => match s.trim() {
                        "true" | "1" => "yes".into(),
                        "false" | "0" => "no".into(),
                        _ => return Err(TYPE),
                    },
                    [Item::Atomic(Atomic::Boolean(b))] => if *b { "yes" } else { "no" }.into(),
                    [Item::Atomic(Atomic::String(s))] if k == "standalone" && s == "omit" => {
                        s.clone()
                    }
                    _ => return Err(TYPE),
                },
                "html-version" => match seq.as_slice() {
                    [Item::Atomic(v)]
                        if matches!(
                            v.primitive(),
                            Atomic::Decimal(_) | Atomic::Integer(_) | Atomic::BigInteger(_)
                        ) =>
                    {
                        v.string_value()
                    }
                    _ => return Err(TYPE),
                },
                "method"
                | "json-node-output-method"
                | "encoding"
                | "version"
                | "media-type"
                | "doctype-system"
                | "doctype-public"
                | "item-separator"
                | "normalization-form" => match seq.as_slice() {
                    [Item::Atomic(Atomic::String(s) | Atomic::UntypedAtomic(s))] => s.clone(),
                    _ => return Err(TYPE),
                },
                _ => continue,
            };
            self.values.insert(key.clone(), value);
        }
        Ok(())
    }
    fn parse(options: Option<&Sequence<'_>>) -> Result<Self> {
        let mut p = Self::default();
        match options.map(Vec::as_slice).unwrap_or_default() {
            [] => (),
            [Item::Node(n)] => p.element(n)?,
            [Item::Function(f)] => p.map(f.as_map().ok_or(TYPE)?)?,
            _ => return Err(TYPE),
        }
        p.finish()
    }
    fn finish(mut self) -> Result<Self> {
        let method = self.get("method", "xml");
        if !matches!(
            method,
            "xml" | "text" | "html" | "xhtml" | "json" | "adaptive"
        ) {
            return Err((SEPM0016, "unknown serialization method"));
        }
        let node_method = if method == "json" {
            self.get("json-node-output-method", "xml")
        } else if method == "adaptive" {
            "xml"
        } else {
            method
        };
        if !matches!(node_method, "xml" | "html" | "xhtml" | "text") {
            return Err((SEPM0016, "invalid node method"));
        }
        if matches!(node_method, "xml" | "xhtml") {
            if !matches!(self.get("version", "1.0"), "1.0" | "1.1") {
                return Err((SESU0013, "unsupported XML version"));
            }
            if self.get("undeclare-prefixes", "no") == "yes" && self.get("version", "1.0") == "1.0" {
                return Err((SEPM0010, "XML 1.0 cannot undeclare prefixes"));
            }
            if self.get("omit-xml-declaration", "yes") == "yes"
                && (self.get("standalone", "omit") != "omit"
                    || self.get("version", "1.0") != "1.0"
                        && self.values.contains_key("doctype-system"))
            {
                return Err((SEPM0009, "inconsistent XML declaration parameters"));
            }
        }
        self.xml.method = node_method.into();
        use icu_normalizer::{ComposingNormalizer as C, DecomposingNormalizer as D};
        self.xml.normalize = match self.get("normalization-form", "none") {
            "none" => None,
            "NFC" => Some(|s| C::new_nfc().normalize(s)),
            "NFD" => Some(|s| D::new_nfd().normalize(s)),
            "NFKC" => Some(|s| C::new_nfkc().normalize(s)),
            "NFKD" => Some(|s| D::new_nfkd().normalize(s)),
            _ => return Err((SESU0011, "unknown normalization form")),
        };
        if self.values.get("doctype-public").is_some_and(|s| {
            !s.chars()
                .all(|c| c.is_ascii_alphanumeric() || " \r\n-'()+,./:=?;!*#@$_%".contains(c))
        }) || self
            .values
            .get("doctype-system")
            .is_some_and(|s| s.contains('"') && s.contains('\''))
            || self.values.get("media-type").is_some_and(|s| {
                s.split(';')
                    .skip(1)
                    .any(|p| p.trim().to_ascii_lowercase().starts_with("charset"))
            })
        {
            return Err((SEPM0016, "invalid serialization parameter"));
        }
        let web = matches!(self.xml.method.as_str(), "html" | "xhtml");
        if web {
            let version = self.get(
                "html-version",
                if self.xml.method == "html" {
                    self.get("version", "4.0")
                } else {
                    "5.0"
                },
            );
            let number = version
                .parse::<f64>()
                .map_err(|_| (SEPM0016, "invalid HTML version"))?;
            if !matches!(number, 4.0 | 4.01 | 5.0) {
                return Err((SESU0013, "unsupported HTML version"));
            }
            const HTML5_VERSION: f64 = 5.0;
            self.xml.html5 = number == HTML5_VERSION;
        }
        self.xml.max_char = match self.get("encoding", "UTF-8").to_ascii_lowercase().as_str() {
            "us-ascii" | "ascii" => Some(ASCII_MAX_CODEPOINT),
            "iso-8859-1" => Some(LATIN1_MAX_CODEPOINT),
            "utf-8" | "utf8" | "utf-16" | "utf-16le" | "utf-16be" => None,
            _ => return Err((SESU0007, "unsupported output encoding")),
        };
        if web && self.get("include-content-type", "yes") == "yes" {
            self.xml.media_type = self.get("media-type", "text/html").into();
            self.xml.html_encoding = Some(self.get("encoding", "UTF-8").into());
        }
        self.xml.escape_uri_attributes = matches!(self.xml.method.as_str(), "html" | "xhtml")
            && self.get("escape-uri-attributes", "yes") == "yes";
        self.xml.indent = self.get("indent", "no") == "yes";
        if let Some(system) = self.values.get("doctype-system") {
            let literal = |s: &str| {
                if !s.contains('"') {
                    Ok(format!("\"{s}\""))
                } else if !s.contains('\'') {
                    Ok(format!("'{s}'"))
                } else {
                    Err(WRITE)
                }
            };
            self.xml.doctype = Some(if let Some(public) = self.values.get("doctype-public") {
                format!(" PUBLIC {} {}", literal(public)?, literal(system)?)
            } else {
                format!(" SYSTEM {}", literal(system)?)
            });
        } else if self.xml.method == "html"
            && let Some(public) = self.values.get("doctype-public")
        {
            self.xml.doctype = Some(format!(" PUBLIC \"{public}\""));
        } else if self.xml.html5 {
            self.xml.doctype = Some(String::new())
        }
        Ok(self)
    }
    fn node(&self, n: &Node<'_>, adaptive: bool) -> Result<String> {
        if matches!(n.kind(), NodeKind::Value(ValueKind::Namespace(_))) {
            if !adaptive {
                return Err(WRITE);
            }
            let prefix = n.document().name(n.pre()).map_or("", |q| q.local);
            return Ok(format!(
                "xmlns{}=\"{}\"",
                if prefix.is_empty() {
                    String::new()
                } else {
                    format!(":{prefix}")
                },
                quick_xml::escape::escape(n.string_value())
            ));
        }
        if matches!(n.kind(), NodeKind::Value(ValueKind::Attribute(_))) {
            if !adaptive {
                return Err(WRITE);
            }
            let q = n.document().name(n.pre()).ok_or(WRITE)?;
            let prefix = if q.prefix.is_empty() {
                String::new()
            } else {
                format!("{}:", q.prefix)
            };
            return Ok(format!(
                "{prefix}{}=\"{}\"",
                q.local,
                quick_xml::escape::escape(n.string_value())
            ));
        }
        if self.xml.method == "text" {
            return Ok(n.string_value());
        }
        if self.xml.method == "html" {
            let doc = n.document();
            let records = doc.table().records();
            for (pre, record) in records
                .iter()
                .enumerate()
                .skip(n.pre())
                .take(records[n.pre()].subtree_size() as usize)
            {
                if let Some(value) = doc.value(pre) {
                    if matches!(
                        record.kind(),
                        NodeKind::Value(ValueKind::ProcessingInstruction(_))
                    ) && value.contains('>')
                    {
                        return Err((SERE0015, "HTML processing instruction contains >"));
                    }
                    check_html(value)?;
                }
            }
        }
        let mut out = Vec::new();
        n.document()
            .write_output(n.pre(), &mut out, &self.xml)
            .map_err(|_| WRITE)?;
        String::from_utf8(out).map_err(|_| WRITE)
    }
    fn quote(&self, s: &str) -> Result<String> {
        let normalized = self.xml.normalize.map(|f| f(s));
        let s = normalized.as_deref().unwrap_or(s);
        // Character map replacements bypass JSON quoting.
        let mut quoted = String::from("\"");
        let mut start = 0;
        for (i, c) in s.char_indices() {
            if let Some(value) = self.xml.replacements.get(&c) {
                let part = serde_json::Value::String(s[start..i].into()).to_string();
                quoted.push_str(&part[1..part.len() - 1].replace('/', "\\/"));
                quoted.push_str(value);
                start = i + c.len_utf8();
            }
        }
        let part = serde_json::Value::String(s[start..].into()).to_string();
        quoted.push_str(&part[1..].replace('/', "\\/"));
        let max = match self.get("encoding", "").to_ascii_lowercase().as_str() {
            "iso-8859-1" => LATIN1_MAX_CODEPOINT,
            "us-ascii" | "ascii" => ASCII_MAX_CODEPOINT,
            _ => return Ok(quoted),
        };
        let mut result = String::new();
        for c in quoted.chars() {
            if c as u32 > max {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    result.push_str(&format!("\\u{unit:04X}"))
                }
            } else {
                result.push(c)
            }
        }
        Ok(result)
    }
    fn member(&self, items: &[Item<'_>], adaptive: bool, depth: usize) -> Result<String> {
        match items {
            [x] => self.item(x, adaptive, depth),
            _ if adaptive => Ok(format!(
                "({})",
                items
                    .iter()
                    .map(|x| self.item(x, true, depth))
                    .collect::<Result<Vec<_>>>()?
                    .join(",")
            )),
            [] => Ok("null".into()),
            _ => Err((SERE0023, "expected one JSON item")),
        }
    }
    fn item(&self, x: &Item<'_>, adaptive: bool, depth: usize) -> Result<String> {
        if depth > MAX_JSON_DEPTH {
            return Err(WRITE);
        }
        Ok(match x {
            Item::Node(n) => {
                let s = self.node(n, adaptive)?;
                if adaptive { s } else { self.quote(&s)? }
            }
            Item::Function(f) => {
                let mut parts = Vec::new();
                let pretty = self.xml.indent && !adaptive;
                let (open, close) = if let Some(m) = f.as_map() {
                    let mut names = HashSet::new();
                    for (k, v) in m {
                        let key = if adaptive {
                            self.item(&Item::Atomic(k.clone()), true, depth + 1)?
                        } else {
                            self.quote(&k.string_value())?
                        };
                        if !adaptive
                            && self.get("allow-duplicate-names", "no") != "yes"
                            && !names.insert(k.string_value())
                        {
                            return Err((SERE0022, "duplicate JSON name"));
                        }
                        parts.push(format!(
                            "{key}:{}{}",
                            if pretty { " " } else { "" },
                            self.member(v, adaptive, depth + 1)?
                        ))
                    }
                    (if adaptive { "map{" } else { "{" }, "}")
                } else if let Some(a) = f.as_array() {
                    for v in a {
                        parts.push(self.member(v, adaptive, depth + 1)?)
                    }
                    ("[", "]")
                } else if adaptive {
                    if let Some(name) = f.name() {
                        let prefix = match name.uri.as_str() {
                            FN => "fn",
                            XS => "xs",
                            MAP_NS => "map",
                            ARRAY_NS => "array",
                            MATH_NS => "math",
                            _ => return Ok(x.string_value()),
                        };
                        return Ok(format!("{prefix}:{}#{}", name.local, f.arity()));
                    }
                    return Ok(x.string_value());
                } else {
                    return Err(WRITE);
                };
                if pretty && !parts.is_empty() {
                    let indent = "  ".repeat(depth);
                    let sep = format!("\n{indent}  ");
                    format!(
                        "{open}{sep}{}\n{indent}{close}",
                        parts.join(&format!(",{sep}"))
                    )
                } else {
                    format!("{open}{}{close}", parts.join(","))
                }
            }
            Item::Atomic(v) => match v.primitive() {
                Atomic::Boolean(b) if adaptive => format!("{b}()"),
                Atomic::Double(d) if !d.is_finite() && !adaptive => {
                    return Err((SERE0020, "non-finite number"));
                }
                Atomic::Double(_) if adaptive && v.type_name() == "float" => {
                    format!("xs:float(\"{}\")", v.string_value())
                }
                Atomic::Double(d) if adaptive && d.is_finite() => {
                    let s = format!("{d:e}");
                    if s.contains('.') {
                        s
                    } else {
                        s.replace('e', ".0e")
                    }
                }
                Atomic::Boolean(_)
                | Atomic::Double(_)
                | Atomic::Integer(_)
                | Atomic::BigInteger(_)
                | Atomic::Decimal(_) => v.string_value(),
                Atomic::QName(q) if adaptive => format!("Q{{{}}}{}", q.uri, q.local),
                _ if adaptive => {
                    let s = format!("\"{}\"", v.string_value().replace('"', "\"\""));
                    if matches!(v.primitive(), Atomic::String(_) | Atomic::UntypedAtomic(_))
                        || v.type_name() == "anyURI"
                    {
                        s
                    } else {
                        format!(
                            "xs:{}({s})",
                            match v.type_name() {
                                "dateTimeStamp" => "dateTime",
                                "yearMonthDuration" | "dayTimeDuration" => "duration",
                                t => t,
                            }
                        )
                    }
                }
                _ => self.quote(&v.string_value())?,
            },
        })
    }
}
pub(in crate::query) fn serialize(
    input: &[Item<'_>],
    options: Option<&Sequence<'_>>,
) -> Result<String> {
    render(input, Params::parse(options)?)
}
fn check_html(text: &str) -> Result<()> {
    if text.chars().any(|c| matches!(c, '\u{7f}'..='\u{9f}')) {
        return Err((SERE0014, "control character in HTML output"));
    }
    Ok(())
}
fn render(input: &[Item<'_>], mut p: Params) -> Result<String> {
    let method = p.values.get("method").map_or("xml", String::as_str);
    let mut out = Vec::new();
    if method == "json" {
        return p.member(input, false, 0);
    }
    if method == "adaptive" {
        return Ok(input
            .iter()
            .map(|x| p.item(x, true, 0))
            .collect::<Result<Vec<_>>>()?
            .join(p.get("item-separator", "\n")));
    }
    if matches!(method, "xml" | "xhtml") && p.get("omit-xml-declaration", "yes") == "no" {
        let encoding = p.get("encoding", "UTF-8");
        if encoding.is_empty()
            || !encoding
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        {
            return Err(WRITE);
        }
        write!(
            out,
            "<?xml version=\"{}\" encoding=\"{encoding}\"",
            p.get("version", "1.0")
        )
        .map_err(|_| WRITE)?;
        let standalone = p.get("standalone", "omit");
        if standalone != "omit" {
            write!(out, " standalone=\"{standalone}\"").map_err(|_| WRITE)?;
        }
        out.extend_from_slice(b"?>");
    }
    let flattened = collections::flatten(input);
    if matches!(method, "xml" | "xhtml")
        && (p.get("standalone", "omit") != "omit" || p.values.contains_key("doctype-system"))
    {
        let mut roots = 0;
        let mut check = |kind: NodeKind| match kind {
            NodeKind::Element(_) => roots += 1,
            NodeKind::Value(ValueKind::Text) => roots += 2,
            _ => (),
        };
        for x in flattened.iter() {
            match x {
                Item::Node(n) if n.pre() == 0 => {
                    let d = n.document();
                    for i in std::iter::successors(d.table().first_child(0), |&i| {
                        d.table().next_sibling(i)
                    }) {
                        check(d.table().records()[i].kind());
                    }
                }
                Item::Node(n) => check(n.kind()),
                Item::Atomic(_) => check(NodeKind::Value(ValueKind::Text)),
                _ => return Err(WRITE),
            }
        }
        if roots != 1 {
            return Err((SEPM0004, "expected a single document element"));
        }
    }
    let mut atomic = false;
    for (i, x) in flattened.iter().enumerate() {
        if i > 0
            && let Some(sep) = p.values.get("item-separator")
        {
            p.xml.text(&mut out, sep, false).map_err(|_| WRITE)?
        } else if atomic && matches!(x, Item::Atomic(_)) {
            out.push(b' ')
        }
        atomic = matches!(x, Item::Atomic(_));
        match x {
            Item::Function(_) => return Err(WRITE),
            Item::Node(n)
                if matches!(
                    n.kind(),
                    NodeKind::Value(ValueKind::Namespace(_) | ValueKind::Attribute(_))
                ) =>
            {
                return Err(WRITE);
            }
            Item::Node(n) if method != "text" => {
                out.extend_from_slice(p.node(n, false)?.as_bytes());
                if matches!(n.kind(), NodeKind::Element(_) | NodeKind::Document) {
                    p.xml.doctype = None;
                }
            }
            Item::Node(n)
                if matches!(
                    n.kind(),
                    NodeKind::Value(ValueKind::Comment | ValueKind::ProcessingInstruction(_))
                ) => {}
            _ => {
                let value = x.string_value();
                if method == "html" {
                    check_html(&value)?;
                }
                p.xml.text(&mut out, &value, false).map_err(|_| WRITE)?;
            }
        }
    }
    String::from_utf8(out).map_err(|_| WRITE)
}

pub(in crate::query) fn output_option(key: &str) -> bool {
    boolean(key)
        || matches!(
            key,
            "parameter-document"
                | "standalone"
                | "method"
                | "json-node-output-method"
                | "encoding"
                | "version"
                | "html-version"
                | "media-type"
                | "doctype-system"
                | "doctype-public"
                | "item-separator"
                | "normalization-form"
                | "suppress-indentation"
                | "cdata-section-elements"
        )
}

pub(in crate::query) fn serialize_query(
    input: &[Item<'_>],
    query: &Query,
    ctx: &DynamicContext<'_>,
    legacy: bool,
) -> Result<String> {
    render(input, query_params(query, ctx, legacy)?)
}

pub(in crate::query) fn serialize_bytes(
    input: &[Item<'_>],
    query: &Query,
    ctx: &DynamicContext<'_>,
) -> Result<Vec<u8>> {
    encode(input, query_params(query, ctx, false)?)
}

pub(in crate::query) fn serialize_put(
    input: &[Item<'_>],
    options: Option<&Sequence<'_>>,
) -> Result<Vec<u8>> {
    encode(input, Params::parse(options)?)
}

const ASCII_MAX_CODEPOINT: u32 = 127;
const LATIN1_MAX_CODEPOINT: u32 = 255;
const MAX_JSON_DEPTH: usize = 512;
const UTF16_BOM: u16 = 0xfeff;

fn encode(input: &[Item<'_>], p: Params) -> Result<Vec<u8>> {
    let encoding = p.get("encoding", "UTF-8").to_ascii_lowercase();
    let bom = p.get("byte-order-mark", "no") == "yes";
    let s = render(input, p)?;
    match encoding.as_str() {
        "utf-16" | "utf-16be" | "utf-16le" => {
            let little = encoding == "utf-16le";
            let mark = (bom || encoding == "utf-16").then_some(UTF16_BOM);
            Ok(mark
                .into_iter()
                .chain(s.encode_utf16())
                .flat_map(|u| {
                    if little {
                        u.to_le_bytes()
                    } else {
                        u.to_be_bytes()
                    }
                })
                .collect())
        }
        "iso-8859-1" | "ascii" | "us-ascii" => {
            let max = if encoding == "iso-8859-1" {
                LATIN1_MAX_CODEPOINT
            } else {
                ASCII_MAX_CODEPOINT
            };
            s.chars()
                .map(|c| {
                    if c as u32 <= max {
                        Ok(c as u8)
                    } else {
                        Err((SERE0008, "unrepresentable character"))
                    }
                })
                .collect()
        }
        _ if bom => Ok([b"\xef\xbb\xbf", s.as_bytes()].concat()),
        _ => Ok(s.into_bytes()),
    }
}

fn query_params(query: &Query, ctx: &DynamicContext<'_>, legacy: bool) -> Result<Params> {
    let options = &query.declarations.output;
    let mut p = Params::default();
    if let Some(location) = options.get("parameter-document") {
        let missing = (XQST0119, "cannot load serialization parameters");
        let uri = resolve_uri(location.trim(), query.base_uri.as_deref()).map_err(|_| missing)?;
        let resources = &ctx.resources;
        let owned;
        let doc = if let Some(d) = resources.documents.get(&uri) {
            d.document()
        } else {
            let text = if let Some(text) = resources.texts.get(&uri) {
                text.decode(None).map_err(|_| missing)?.into_owned()
            } else {
                resources
                    .parameter_resolver
                    .as_ref()
                    .or(resources.text_resolver.as_ref())
                    .ok_or(missing)?(&uri)
                .map_err(|_| missing)?
            };
            owned = Document::from_xml(&text).map_err(|_| missing)?;
            &owned
        };
        let root = elements(doc, 0).next().ok_or(missing)?;
        p.element(&Node::stored(doc, root).ok_or(missing)?)
            .map_err(|_| missing)?;
    }
    let invalid = (SEPM0016, "invalid output parameter");
    for (key, value) in options {
        let k = key.as_str();
        let v = if k == "item-separator" {
            value.as_str()
        } else {
            value.trim()
        };
        let v = match k {
            "parameter-document" => continue,
            "suppress-indentation" | "cdata-section-elements" => {
                p.names(k).clear();
                for name in v.split_whitespace() {
                    let mut q = resolve_eqname(name, &query.namespaces).map_err(|_| invalid)?;
                    if !name.contains(':')
                        && !name.starts_with("Q{")
                        && let Some(uri) = query.namespaces.get("")
                    {
                        q.uri.clone_from(uri);
                    }
                    p.names(k).push((q.uri, q.local));
                }
                continue;
            }
            k if boolean(k) || k == "standalone" => match v {
                "true" | "yes" | "1" => "yes",
                "false" | "no" | "0" => "no",
                "omit" if k == "standalone" => "omit",
                _ => return Err(invalid),
            },
            "method" | "json-node-output-method" => v.strip_prefix("Q{}").unwrap_or(v),
            _ => v,
        };
        p.values.insert(key.clone(), v.into());
    }
    if p.get("method", "xml") == "xml"
        && (p.values.contains_key("standalone") || p.values.contains_key("method") && !legacy)
    {
        p.values
            .entry("omit-xml-declaration".into())
            .or_insert("no".into());
    }
    p.finish()
}
