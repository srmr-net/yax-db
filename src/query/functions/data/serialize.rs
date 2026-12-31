//! Normalize both forms of serialization parameters before choosing an output method.
use super::{Atomic, DynamicContext, Item, Node, NodeKind, Result, Sequence, TYPE, ValueKind, collections, resolve_uri};
use crate::query::{ARRAY_NS, FN, MAP_NS, MATH_NS, Query, XS, resolve_eqname};
use crate::query::ErrorCode::{SENR0001, SEPM0004, SEPM0017, SERE0008, SERE0014, SERE0015, SERE0020, SERE0022, SERE0023};
use crate::query::functions::nodes;
use crate::query::operators::Fault;
use crate::Document;
use crate::export::Output;
use std::collections::{HashMap, HashSet};
use std::io::Write;
const NS: &str = "http://www.w3.org/2010/xslt-xquery-serialization";
const BAD: Fault = (SEPM0017, "invalid serialization parameter element");
const WRITE: Fault = (SENR0001, "cannot serialize item");
mod params;
pub(in crate::query) use params::output_option;
use params::{Params, query_params};

impl Params {
    fn declaration(&self, out: &mut Vec<u8>) -> Result<()> {
        let encoding = self.get("encoding", "UTF-8");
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
            self.get("version", "1.0")
        )
        .map_err(|_| WRITE)?;
        let standalone = self.get("standalone", "omit");
        if standalone != "omit" {
            write!(out, " standalone=\"{standalone}\"").map_err(|_| WRITE)?;
        }
        out.extend_from_slice(b"?>");
        Ok(())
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
        if adaptive && self.xml.method == "xml" && self.get("omit-xml-declaration", "yes") == "no" {
            self.declaration(&mut out)?;
        }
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
                    let value = v.string_value();
                    let mut s = String::from("\"");
                    for c in value.chars() {
                        if let Some(replacement) = self.xml.replacements.get(&c) {
                            s.push_str(replacement);
                        } else if c == '"' {
                            s.push_str("\"\"");
                        } else {
                            s.push(c);
                        }
                    }
                    s.push('"');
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
        p.declaration(&mut out)?;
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

/// Host-language declarations have already resolved their EQNames and merged
/// repeated definitions. Apply the same validation and renderer as fn:serialize.
#[derive(Debug, Default, Clone)]
pub(crate) struct Serialization {
    pub values: HashMap<String, String>,
    pub cdata: Vec<(String, String)>,
    pub suppress: Vec<(String, String)>,
    pub replacements: HashMap<char, String>,
}

impl Serialization {
    pub(crate) fn from_document(xml: &str) -> Result<Self> {
        let doc = Document::from_xml(xml).map_err(|_| BAD)?;
        let root = doc
            .table()
            .records()
            .iter()
            .position(|r| matches!(r.kind(), NodeKind::Element(_)))
            .ok_or(BAD)?;
        let mut p = Params::default();
        p.element(&Node::stored(&doc, root).ok_or(BAD)?)?;
        Ok(Self {
            values: p.values,
            cdata: p.xml.cdata,
            suppress: p.xml.suppress,
            replacements: p.xml.replacements,
        })
    }

    fn params(&self, method: &str) -> Result<Params> {
        let mut values = self.values.clone();
        values.insert("method".into(), method.into());
        if method == "xhtml" {
            values.entry("html-version".into()).or_insert("4.0".into());
        }
        values
            .entry("omit-xml-declaration".into())
            .or_insert("no".into());
        if matches!(method, "html" | "xhtml") {
            values.entry("indent".into()).or_insert("yes".into());
        }
        if values.get("item-separator").is_some_and(|s| s == "#absent") {
            values.remove("item-separator");
        }
        Params {
            values,
            xml: Output {
                cdata: self.cdata.clone(),
                suppress: self.suppress.clone(),
                replacements: self.replacements.clone(),
                ..Default::default()
            },
        }
        .finish()
    }

    pub(crate) fn text(&self, items: &[Item<'_>], method: &str) -> Result<String> {
        let p = self.params(method)?;
        let limit = p.xml.max_char;
        let mark = p.get("encoding", "UTF-8").eq_ignore_ascii_case("utf-16")
            || (limit.is_none() && p.get("byte-order-mark", "no") == "yes");
        let mut text = render(items, p)?;
        if limit.is_some_and(|max| text.chars().any(|c| c as u32 > max)) {
            return Err((SERE0008, "unrepresentable character"));
        }
        if mark {
            text.insert(0, '\u{feff}');
        }
        Ok(text)
    }

    pub(crate) fn bytes(&self, items: &[Item<'_>], method: &str) -> Result<Vec<u8>> {
        encode(items, self.params(method)?)
    }
}
