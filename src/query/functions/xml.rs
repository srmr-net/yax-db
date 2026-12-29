//! XML supplied as Unicode to the XPath parsing functions. Persistent
//! imports detect byte encodings separately and disable DTDs.
use super::{DynamicContext, resolve_uri};
use crate::Document;
use std::collections::HashMap;
use xmlparser::{EntityDefinition, ExternalId, Token, Tokenizer};

const MAX_REFERENCES: usize = 4096;
const MAX_EXPANSION: usize = 1 << 20;

// Validate the declaration before discarding its encoding hint. A text
// declaration on an external parsed entity may omit the version.
fn body(input: &str, fragment: bool) -> Option<&str> {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let Some(rest) = input
        .strip_prefix("<?xml")
        .filter(|s| s.starts_with([' ', '\r', '\n', '\t']))
    else {
        return Some(input);
    };
    let (decl, body) = rest.split_once("?>")?;
    let decl = decl.trim_start_matches([' ', '\r', '\n', '\t']);
    let version = if fragment && decl.starts_with("encoding") {
        "version='1.0' "
    } else {
        ""
    };
    let header = format!("<?xml {version}{decl}?>");
    let Token::Declaration {
        version,
        encoding,
        standalone,
        ..
    } = Tokenizer::from(header.as_str()).next()?.ok()?
    else {
        return None;
    };
    if version.as_str() != "1.0" || fragment && (encoding.is_none() || standalone.is_some()) {
        return None;
    }
    if let Some(name) = encoding {
        let name = name.as_str();
        if !name.as_bytes().first()?.is_ascii_alphabetic()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return None;
        }
    }
    Some(body)
}

pub(super) fn parse(
    input: &str,
    fragment: bool,
    ctx: &DynamicContext<'_>,
) -> std::result::Result<Document, ()> {
    let s = body(input, fragment).ok_or(())?;
    if s.starts_with("<?xml") && s[5..].starts_with([' ', '\r', '\n', '\t']) {
        return Err(());
    }
    if !fragment && s.contains("<!DOCTYPE") {
        let expanded = expand(s, ctx).ok_or(())?;
        Document::from_xml(&expanded).map_err(|_| ())
    } else {
        Document::read_xml(s.as_bytes(), fragment).map_err(|_| ())
    }
}

// A non-validating subset. Only expand references in text and attribute
// tokens, never in comments, processing instructions or CDATA. Replacement
// text goes to the ordinary XML reader once, so nested entities cannot
// recursively amplify the input.
fn expand(input: &str, ctx: &DynamicContext<'_>) -> Option<String> {
    let mut definitions = HashMap::new();
    let mut external = HashMap::new();
    let mut out = String::new();
    let mut cursor = 0;
    let mut budget = MAX_EXPANSION;
    let mut external_budget = MAX_EXPANSION;
    let mut refs = MAX_REFERENCES;
    let mut in_dtd = false;
    for token in Tokenizer::from(input) {
        let (text, attribute) = match token.ok()? {
            Token::Declaration { .. } => return None,
            Token::DtdStart { span, .. } | Token::EmptyDtd { span, .. } => {
                out.push_str(&input[cursor..span.start()]);
                cursor = span.end();
                in_dtd = span.as_str().ends_with('[');
                continue;
            }
            Token::DtdEnd { span } => {
                cursor = span.end();
                in_dtd = false;
                continue;
            }
            Token::EntityDeclaration {
                name,
                definition,
                span,
            } => {
                if span.as_str()[8..].trim_start().starts_with('%')
                    || matches!(definition, EntityDefinition::ExternalId(_))
                        && span
                            .as_str()
                            .rsplit(['\'', '"'])
                            .next()?
                            .trim_start()
                            .starts_with("NDATA")
                    || quick_xml::escape::resolve_predefined_entity(name.as_str()).is_some()
                {
                    return None;
                }
                definitions.entry(name.as_str()).or_insert(definition);
                continue;
            }
            Token::Text { text } => (text, false),
            Token::Attribute { value, .. } => (value, true),
            _ => continue,
        };
        if definitions.is_empty() {
            continue;
        }
        let mut rest = text.as_str();
        while let Some((_, after)) = rest.split_once('&') {
            let (name, tail) = after.split_once(';')?;
            rest = tail;
            let Some(def) = definitions.get(name) else {
                continue;
            };
            refs = refs.checked_sub(1)?;
            let value = match def {
                EntityDefinition::EntityValue(v) => v.as_str(),
                EntityDefinition::ExternalId(
                    ExternalId::Public(_, id) | ExternalId::System(id),
                ) => {
                    if attribute {
                        return None;
                    }
                    if !external.contains_key(name) {
                        let uri = resolve_uri(id.as_str(), ctx.base_uri.as_deref()).ok()?;
                        if uri.contains('#') {
                            return None;
                        }
                        let resource = ctx.resources.entity_resolver.as_ref()?(&uri).ok()?;
                        external_budget = external_budget.checked_sub(resource.len())?;
                        external.insert(name, body(&resource, true)?.to_owned());
                    }
                    external.get(name)?.as_str()
                }
            };
            budget = budget.checked_sub(value.len().max(1))?;
            let end = text.end() - tail.len();
            out.push_str(&input[cursor..end - name.len() - 2]);
            cursor = end;
            if attribute {
                if value.contains('<') {
                    return None;
                }
                let escaped = value.replace('"', "&quot;").replace('\'', "&apos;");
                budget = budget.checked_sub(escaped.len() - value.len())?;
                out.push_str(&escaped);
            } else {
                // Each entity must be balanced independently of its parent.
                let mut reader = quick_xml::Reader::from_str(value);
                reader.config_mut().enable_all_checks(true);
                let mut depth = 0usize;
                loop {
                    use quick_xml::events::Event;
                    match reader.read_event().ok()? {
                        Event::Decl(_) | Event::DocType(_) => return None,
                        Event::Start(_) => depth += 1,
                        Event::End(_) => depth = depth.checked_sub(1)?,
                        Event::Eof if depth == 0 => break,
                        Event::Eof => return None,
                        _ => (),
                    }
                }
                out.push_str(value);
            }
        }
    }
    if in_dtd {
        return None;
    }
    out.push_str(&input[cursor..]);
    Some(out)
}
