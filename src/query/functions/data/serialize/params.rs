//! Parsing and validation of XPath/XQuery serialization parameters.
use super::{
    ASCII_MAX_CODEPOINT, Atomic, BAD, Document, DynamicContext, Fault, HashMap, HashSet, Item,
    LATIN1_MAX_CODEPOINT, NS, Node, NodeKind, Output, Query, Result, Sequence, TYPE, WRITE,
    collections, nodes, resolve_eqname, resolve_uri,
};
use crate::query::ErrorCode::{
    SEPM0009, SEPM0010, SEPM0016, SEPM0018, SEPM0019, SESU0007, SESU0011, SESU0013, XQST0119,
};

#[derive(Default)]
pub(super) struct Params {
    pub(super) values: HashMap<String, String>,
    pub(super) xml: Output,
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
    pub(super) fn get<'a>(&'a self, k: &str, default: &'a str) -> &'a str {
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
    pub(super) fn element(&mut self, node: &Node<'_>) -> Result<()> {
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
    pub(super) fn parse(options: Option<&Sequence<'_>>) -> Result<Self> {
        let mut p = Self::default();
        match options.map(Vec::as_slice).unwrap_or_default() {
            [] => (),
            [Item::Node(n)] => p.element(n)?,
            [Item::Function(f)] => p.map(f.as_map().ok_or(TYPE)?)?,
            _ => return Err(TYPE),
        }
        p.finish()
    }
    pub(super) fn finish(mut self) -> Result<Self> {
        let method = self.get("method", "xml");
        if !matches!(
            method,
            "xml" | "text" | "html" | "xhtml" | "json" | "adaptive"
        ) {
            return Err((SEPM0016, "unknown serialization method"));
        }
        let json = method == "json";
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
                    self.get("version", if json { "5.0" } else { "4.0" })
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


pub(super) fn query_params(query: &Query, ctx: &DynamicContext<'_>, legacy: bool) -> Result<Params> {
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
