mod encoding;
use crate::{BuildError, Document, DocumentBuilder, Name};
pub(crate) use encoding::decode_text;
pub use encoding::decode_xml;
use quick_xml::{
    NsReader, XmlVersion,
    escape::{resolve_predefined_entity, unescape},
    events::{BytesStart, Event},
    name::{NamespaceResolver, QName, ResolveResult},
};
use std::{borrow::Cow, collections::HashSet, fmt, io::BufRead};

#[derive(Debug)]
pub enum ImportError {
    Parse(quick_xml::Error),
    Build(BuildError),
    Invalid(&'static str),
}

impl From<quick_xml::Error> for ImportError {
    fn from(e: quick_xml::Error) -> Self {
        Self::Parse(e)
    }
}
impl From<BuildError> for ImportError {
    fn from(e: BuildError) -> Self {
        Self::Build(e)
    }
}
impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(e) => e.fmt(f),
            Self::Build(e) => write!(f, "invalid document structure: {e:?}"),
            Self::Invalid(msg) => f.write_str(msg),
        }
    }
}
impl std::error::Error for ImportError {}

use ImportError::Invalid;

pub(crate) const MAX_DEPTH: usize = 1024;
const SPACE: [char; 4] = [' ', '\t', '\r', '\n'];

pub(crate) fn invalid_xml_char(c: char) -> bool {
    matches!(c, '\0'..='\x08' | '\x0B' | '\x0C' | '\x0E'..='\x1F' | '\u{FFFE}' | '\u{FFFF}')
}

pub(crate) fn valid_chars(s: &str) -> Result<(), ImportError> {
    if s.contains(invalid_xml_char) {
        return Err(Invalid("illegal XML 1.0 character"));
    }
    Ok(())
}

// XML 1.0 NameStartChar and NameChar without the namespace separator.
pub(crate) fn ncname(s: &str) -> bool {
    let start = |c| {
        matches!(c, 'A'..='Z' | 'a'..='z' | '_' | '\u{C0}'..='\u{D6}' |
        '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}' | '\u{370}'..='\u{37D}' |
        '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}' | '\u{2070}'..='\u{218F}' |
        '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}' | '\u{F900}'..='\u{FDCF}' |
        '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
    };
    let mut chars = s.chars();
    chars.next().is_some_and(start) && chars.all(|c| start(c) ||
        matches!(c, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}'))
}

fn uri(binding: ResolveResult<'_>) -> Result<Cow<'_, str>, ImportError> {
    match binding {
        ResolveResult::Unknown(_) => Err(Invalid("undeclared namespace prefix")),
        ResolveResult::Unbound => Ok(Cow::Borrowed("")),
        ResolveResult::Bound(ns) => Ok(unescape(ns.0).map_err(quick_xml::Error::from)?),
    }
}

fn name<'a>(q: QName<'a>, uri: &'a str) -> Result<Name<'a>, ImportError> {
    let (prefix, local) = match q.0.split_once(':') {
        Some((p, l)) if ncname(p) && p != "xmlns" => (p, l),
        Some(_) => return Err(Invalid("invalid namespace prefix")),
        None => ("", q.0),
    };
    if !ncname(local) {
        return Err(Invalid("invalid XML name"));
    }
    Ok(Name { prefix, local, uri })
}

fn start(
    builder: &mut DocumentBuilder,
    ns: &NamespaceResolver,
    tag: &BytesStart<'_>,
) -> Result<(), ImportError> {
    let element_uri = uri(ns.resolve_element(tag.name()).0)?;
    let pre = builder.start_element(name(tag.name(), &element_uri)?)?;
    let mut seen = HashSet::new();
    for attr in tag.attributes() {
        let attr = attr.map_err(quick_xml::Error::from)?;
        if attr.value.contains('<') {
            return Err(Invalid("literal < in attribute"));
        }
        let value = attr.normalized_value(XmlVersion::Explicit1_0)?;
        valid_chars(&value)?;
        if attr.key.as_namespace_binding().is_some() {
            if let Some(p) = attr.key.0.strip_prefix("xmlns:")
                && (!ncname(p) || value.is_empty())
            {
                return Err(Invalid("invalid namespace declaration"));
            }
            builder.declare(pre, attr.key.0.strip_prefix("xmlns:").unwrap_or(""), &value)?;
            continue;
        }
        let attr_uri = uri(ns.resolve_attribute(attr.key).0)?;
        let n = name(attr.key, &attr_uri)?;
        if !seen.insert((attr_uri.clone(), n.local.to_owned())) {
            return Err(Invalid("duplicate expanded attribute name"));
        }
        builder.attribute(n, &value)?;
    }
    Ok(())
}

impl Document {
    /// Import an XML 1.0 string. Pass encoded bytes to [Self::from_reader]
    /// when the declaration specifies UTF-16 or ISO-8859-1.
    pub fn from_xml(xml: &str) -> Result<Self, ImportError> {
        Self::read_xml(encoding::reader(xml.as_bytes(), true)?, false)
    }

    /// Stream XML 1.0 in UTF-8, UTF-16 (LE or BE), US-ASCII or ISO-8859-1.
    /// DTDs are disabled and element depth is capped at 1024.
    pub fn from_reader(input: impl BufRead) -> Result<Self, ImportError> {
        Self::read_xml(encoding::reader(input, false)?, false)
    }

    // Only transient XDM document nodes may contain arbitrary fragments.
    pub(crate) fn read_xml(input: impl BufRead, fragment: bool) -> Result<Self, ImportError> {
        Self::read_parts(input, fragment, None, None, false)
            .next()
            .expect("whole XML input yields a document or an error")
    }

    /// Pull one subtree at the requested depth, retaining its ancestors and
    /// namespace context. Each merge input can advance independently.
    pub(crate) fn records_from<'r>(
        input: impl BufRead + 'r,
        split_depth: usize,
    ) -> Result<impl Iterator<Item = Result<Self, ImportError>> + 'r, ImportError> {
        Self::record_batches(input, crate::query::RecordSplit::fixed(split_depth), false)
    }

    /// An optional root header allows template dispatch even when the
    /// document has no children at the requested split depth.
    pub(crate) fn record_batches<'r>(
        input: impl BufRead + 'r,
        split: crate::query::RecordSplit,
        header: bool,
    ) -> Result<impl Iterator<Item = Result<Self, ImportError>> + 'r, ImportError> {
        debug_assert!(split.depth >= 2);
        Ok(Self::read_parts(
            encoding::reader(input, false)?,
            false,
            Some(split),
            None,
            header,
        ))
    }

    /// Walk validated element starts without retaining descendants. Share
    /// the decoder and lexical checks with ordinary XML import.
    pub(crate) fn walk_elements(
        input: impl BufRead,
        mut visit: impl FnMut(&[crate::query::QName]),
    ) -> Result<(), ImportError> {
        for result in Self::read_parts(
            encoding::reader(input, false)?,
            false,
            None,
            Some(&mut visit),
            false,
        ) {
            result?;
        }
        Ok(())
    }

    fn read_parts(
        input: impl BufRead,
        fragment: bool,
        split: Option<crate::query::RecordSplit>,
        mut visit: Option<&mut dyn FnMut(&[crate::query::QName])>,
        header: bool,
    ) -> impl Iterator<Item = Result<Self, ImportError>> {
        let (crawl, mut split_depth) = match split {
            Some(plan) if plan.crawling() => (Some(plan), usize::MAX),
            Some(plan) => (None, plan.depth),
            None => (None, 0),
        };
        let mut opened = 0;
        let mut path = Vec::new();
        let mut seen_root = false;
        let mut ancestors = Vec::new();
        let mut reader = NsReader::from_reader(input);
        reader.config_mut().enable_all_checks(true);
        reader.config_mut().expand_empty_elements = true;
        let mut builder = if fragment {
            DocumentBuilder::fragment()
        } else {
            DocumentBuilder::default()
        };
        let mut buf = Vec::new();
        let mut text = String::new();
        let mut depth = 0;
        let mut first = true;
        let mut finished = false;
        std::iter::from_fn(move || {
            if finished {
                return None;
            }
            let mut next = || -> Result<Option<Self>, ImportError> {
                let projection = crawl.as_ref().filter(|plan| plan.headers_only);
                loop {
                    buf.clear();
                    let event = reader.read_event_into(&mut buf)?;
                    // Text, CDATA and references form one logical XPath text node.
                    if !text.is_empty()
                        && !matches!(
                            event,
                            Event::Text(_) | Event::CData(_) | Event::GeneralRef(_)
                        )
                    {
                        valid_chars(&text)?;
                        if visit.is_none() && depth >= split_depth {
                            builder.text(&text)?;
                        }
                        text.clear();
                    }
                    match event {
                        Event::Start(tag) => {
                            if depth >= MAX_DEPTH {
                                return Err(Invalid("XML nesting limit exceeded"));
                            }
                            if (visit.is_some() || crawl.is_some()) && depth == 0 {
                                if seen_root {
                                    return Err(Invalid("multiple document elements"));
                                }
                                seen_root = true;
                            }
                            if let Some(plan) = projection {
                                let u = uri(reader.resolver().resolve_element(tag.name()).0)?;
                                let n = name(tag.name(), &u)?;
                                if depth == 0 || plan.matches(depth + 1, n.uri, n.local) {
                                    // Open a shared ancestor only once, when a descendant
                                    // needs it. Unrelated branches never enter the result.
                                    for (resolver, ancestor) in &ancestors[opened..] {
                                        start(&mut builder, resolver, ancestor)?;
                                    }
                                    start(&mut builder, reader.resolver(), &tag)?;
                                    opened = depth + 1;
                                } else {
                                    start(
                                        &mut DocumentBuilder::default(),
                                        reader.resolver(),
                                        &tag,
                                    )?;
                                }
                                ancestors.push((reader.resolver().clone(), tag.to_owned()));
                                depth += 1;
                                first = false;
                                continue;
                            }
                            if let Some(boundary) = &crawl
                                && split_depth == usize::MAX
                            {
                                let u = uri(reader.resolver().resolve_element(tag.name()).0)?;
                                let n = name(tag.name(), &u)?;
                                if depth + 1 == boundary.depth
                                    || boundary.matches(depth + 1, n.uri, n.local)
                                {
                                    // Only replay the ancestor spine for a selected subtree.
                                    // While capturing it, nested matches remain in this batch.
                                    split_depth = depth + 1;
                                    for (resolver, ancestor) in &ancestors {
                                        start(&mut builder, resolver, ancestor)?;
                                    }
                                }
                            }
                            if depth + 1 < split_depth {
                                ancestors.push((reader.resolver().clone(), tag.to_owned()));
                            }
                            if crawl.is_some() && split_depth == usize::MAX {
                                // Skipped tags still require full name and attribute checks.
                                start(&mut DocumentBuilder::default(), reader.resolver(), &tag)?;
                            } else if let Some(callback) = &mut visit {
                                // A fresh header validates namespace bindings and
                                // duplicate expanded attributes even on skipped nodes.
                                builder = DocumentBuilder::default();
                                start(&mut builder, reader.resolver(), &tag)?;
                                builder.end_element()?;
                                let u = uri(reader.resolver().resolve_element(tag.name()).0)?;
                                let n = name(tag.name(), &u)?;
                                path.push(crate::query::QName {
                                    uri: n.uri.to_owned(),
                                    local: n.local.to_owned(),
                                });
                                callback(&path);
                            } else {
                                start(&mut builder, reader.resolver(), &tag)?;
                            }
                            depth += 1;
                            if header && depth == 1 {
                                let mut root = DocumentBuilder::default();
                                start(&mut root, reader.resolver(), &tag)?;
                                root.end_element()?;
                                first = false;
                                return Ok(Some(root.finish()?));
                            }
                        }
                        Event::Empty(_) => {
                            return Err(Invalid("unexpected unexpanded empty element"));
                        }
                        Event::End(_) => {
                            if visit.is_some() {
                                if path.pop().is_none() {
                                    return Err(Invalid("unexpected closing tag"));
                                }
                                depth -= 1;
                                continue;
                            }
                            if projection.is_some() {
                                ancestors.pop().ok_or(Invalid("unexpected closing tag"))?;
                                if depth == opened {
                                    builder.end_element()?;
                                    opened -= 1;
                                }
                                depth -= 1;
                                continue;
                            }
                            if crawl.is_some() && split_depth == usize::MAX {
                                ancestors.pop().ok_or(Invalid("unexpected closing tag"))?;
                                depth -= 1;
                                continue;
                            }
                            builder.end_element()?;
                            depth -= 1;
                            if crawl.is_some() && depth + 1 == split_depth {
                                for _ in &ancestors {
                                    builder.end_element()?;
                                }
                                split_depth = usize::MAX;
                                return Ok(Some(std::mem::take(&mut builder).finish()?));
                            }
                            if depth + 1 < split_depth {
                                ancestors.pop();
                            }
                            if depth > 0 && depth < split_depth {
                                // Discard completed ancestors as well as emitted records.
                                // Otherwise a run of empty containers grows the builder.
                                let mut completed = std::mem::take(&mut builder);
                                for (resolver, tag) in &ancestors {
                                    start(&mut builder, resolver, tag)?;
                                }
                                if depth + 1 == split_depth {
                                    for _ in &ancestors {
                                        completed.end_element()?;
                                    }
                                    return Ok(Some(completed.finish()?));
                                }
                            }
                        }
                        Event::Text(t) => {
                            let s = t.xml10_content();
                            if s.contains("]]>") {
                                return Err(Invalid("unexpected CDATA terminator"));
                            }
                            if depth > 0 || fragment {
                                text.push_str(&s);
                            } else if !s.trim_matches(SPACE).is_empty() {
                                return Err(Invalid("text outside root"));
                            }
                        }
                        Event::CData(t) if depth > 0 || fragment => {
                            text.push_str(&t.xml10_content())
                        }
                        Event::GeneralRef(r) if depth > 0 || fragment => {
                            if let Some(c) = r.resolve_char_ref()? {
                                text.push(c);
                            } else {
                                text.push_str(
                                    resolve_predefined_entity(&r)
                                        .ok_or(Invalid("unknown XML entity"))?,
                                );
                            }
                        }
                        Event::CData(_) | Event::GeneralRef(_) => {
                            return Err(Invalid("content outside root"));
                        }
                        Event::Comment(c) => {
                            let s = c.xml10_content();
                            valid_chars(&s)?;
                            if visit.is_none() && depth >= split_depth {
                                builder.comment(&s)?;
                            }
                        }
                        Event::PI(pi) => {
                            if !ncname(pi.target()) || pi.target().eq_ignore_ascii_case("xml") {
                                return Err(Invalid("invalid processing instruction target"));
                            }
                            let data = pi.content().trim_start_matches(SPACE);
                            valid_chars(data)?;
                            if visit.is_none() && depth >= split_depth {
                                builder.processing_instruction(
                                    pi.target(),
                                    &data.replace("\r\n", "\n").replace('\r', "\n"),
                                )?;
                            }
                        }
                        Event::Decl(d) => {
                            if fragment && (d.encoding().is_none() || d.standalone().is_some()) {
                                return Err(Invalid("invalid XML text declaration"));
                            }
                            if !first || d.version()? != "1.0" {
                                return Err(Invalid("expected XML 1.0 declaration at start"));
                            }
                        }
                        Event::DocType(_) => return Err(Invalid("DTDs are disabled")),
                        Event::Eof => {
                            finished = true;
                            if visit.is_some() || crawl.is_some() {
                                if !seen_root || depth != 0 {
                                    return Err(Invalid("incomplete document"));
                                }
                                if projection.is_some() {
                                    return Ok(Some(std::mem::take(&mut builder).finish()?));
                                }
                                return Ok(None);
                            }
                            let doc = std::mem::take(&mut builder).finish()?;
                            return Ok((split_depth == 0).then_some(doc));
                        }
                    }
                    first = false;
                }
            };
            let item = next().transpose();
            if matches!(item, Some(Err(_))) {
                finished = true;
            }
            item
        })
    }
}
