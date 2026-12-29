//! Host-bound resources, JSON conversion and sequence serialization.
use super::{Atomic, DynamicContext, Item, Result, Sequence, TYPE, collections, library, resolve_uri, strings};
use crate::query::{FunctionItem, Node, Resources, TextResource};
use crate::query::ErrorCode::{FODC0002, FODC0004, FODC0005, FONS0005, FOQM0001, FOQM0002, FOUT1170, FOUT1190, FOUT1200, FOXT0002, FOXT0003, Unsupported};
use crate::{BuildError, DocumentBuilder, Name, NodeKind, ValueKind};
pub(super) mod json;
mod serialize;
pub(crate) use serialize::Serialization;
mod xml_to_json;
use serialize::serialize;
pub(in crate::query) use serialize::{
    output_option, serialize_bytes, serialize_put, serialize_query,
};
pub(super) fn call<'a>(
    name: &str,
    input: Sequence<'a>,
    args: Vec<Sequence<'a>>,
    ctx: &DynamicContext<'a>,
) -> Result<Sequence<'a>> {
    let scalar = |v| Ok(vec![Item::Atomic(v)]);
    if name == "xml-to-json" {
        return match input.as_slice() {
            [] => Ok(vec![]),
            [Item::Node(n)] => scalar(Atomic::String(xml_to_json::convert(n, args.first())?)),
            _ => Err(TYPE),
        };
    }
    if name == "serialize" {
        return scalar(Atomic::String(serialize(&input, args.first())?));
    }
    if name == "transform" {
        let opts = collections::function(&input)?;
        let location = collections::option(&input, "stylesheet-location")?
            .ok_or((FOXT0002, "expected stylesheet-location"))?;
        let source =
            collections::lookup(opts, &[Item::Atomic(Atomic::String("source-node".into()))])?;
        let [Item::Node(node)] = source.as_slice() else {
            return Err((FOXT0002, "expected source-node"));
        };
        if opts.as_map().ok_or(TYPE)?.len() != 2 {
            return Err((Unsupported, "additional transformation options"));
        }
        let sheet = ctx
            .resources
            .stylesheets
            .get(&location)
            .ok_or((FOXT0003, "unbound stylesheet"))?;
        let result = sheet(node).map_err(|code| (code, "stylesheet execution failed"))?;
        return Ok(vec![Item::Function(FunctionItem::map(vec![(
            Atomic::String("output".into()),
            vec![Item::Node(Node::generated(result, 0))],
        )]))]);
    }
    let mut uri = strings::string(&input)?;
    if !input.is_empty() && name != "load-xquery-module" {
        match resolve_uri(&uri, ctx.base_uri.as_deref()) {
            Ok(u) => uri = u,
            Err((FONS0005, _)) => (),
            Err(_) if matches!(name, "doc-available" | "unparsed-text-available") => {
                return scalar(Atomic::Boolean(false));
            }
            Err(_) if matches!(name, "collection" | "uri-collection") => {
                return Err((FODC0004, "invalid collection URI"));
            }
            Err(_) if name == "doc" => return Err((FODC0005, "invalid document URI")),
            Err(_) => return Err((FOUT1170, "invalid resource URI")),
        }
    }
    let r = &ctx.resources;
    let encoding = if name.starts_with("unparsed-text") {
        args.first().map(|arg| strings::string(arg)).transpose()?
    } else {
        None
    };
    let unparsed = || {
        let text = read_text(r, &uri, encoding.as_deref())?;
        if text.contains(crate::import::invalid_xml_char) {
            return Err((
                if encoding.is_some() {
                    FOUT1190
                } else {
                    FOUT1200
                },
                "invalid XML character in text resource",
            ));
        }
        Ok(text)
    };
    let doc = |u: &str| {
        if let Some(node) = r.documents.get(u).cloned() {
            return Ok(Item::Node(node));
        }
        let resolver = r
            .document_resolver
            .as_ref()
            .ok_or((FODC0002, "document not bound"))?;
        ctx.evaluation
            .resolved_documents
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(u.to_owned())
            .or_insert_with(|| resolver(u).map(|doc| Node::resolved(doc, u)))
            .clone()
            .map(Item::Node)
            .map_err(|code| (code, "cannot resolve document"))
    };
    match name {
        "load-xquery-module" => {
            if uri.is_empty() {
                return Err((FOQM0001, "empty module URI"));
            }
            if let Some(options) = args.first()
                && collections::function(options)?
                    .as_map()
                    .is_some_and(|m| !m.is_empty())
            {
                return Err((Unsupported, "module loading options"));
            }
            return Ok(vec![Item::Function(
                r.modules
                    .get(&uri)
                    .ok_or((FOQM0002, "module not bound"))?
                    .clone(),
            )]);
        }
        "doc-available" => return scalar(Atomic::Boolean(!input.is_empty() && doc(&uri).is_ok())),
        "collection" | "uri-collection" => {
            let collection = r
                .collections
                .get(&uri)
                .ok_or((FODC0002, "collection not bound"))?;
            if name == "collection"
                && let Some(items) = &collection.items
            {
                return Ok(items.clone());
            }
            return collection
                .uris
                .iter()
                .map(|u| {
                    if name == "collection" {
                        doc(u)
                    } else {
                        Ok(Item::Atomic(library::text_type("anyURI", u.clone())))
                    }
                })
                .collect();
        }
        "unparsed-text-available" => {
            return scalar(Atomic::Boolean(!input.is_empty() && unparsed().is_ok()));
        }
        _ if input.is_empty() => return Ok(vec![]),
        "doc" => return Ok(vec![doc(&uri)?]),
        _ => (),
    }
    let text = unparsed()?;
    let s = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if name == "unparsed-text-lines" {
        return Ok(s
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .lines()
            .map(|s| Item::Atomic(Atomic::String(s.into())))
            .collect());
    }
    scalar(Atomic::String(s.into()))
}

fn read_text<'r>(
    r: &'r Resources<'_>,
    uri: &str,
    encoding: Option<&str>,
) -> Result<std::borrow::Cow<'r, str>> {
    if uri.contains('#') {
        return Err((FOUT1170, "text URI contains a fragment"));
    }
    let binding = r.texts.get(uri);
    if !matches!(binding, Some(TextResource::Bytes(..)))
        && encoding
            .as_ref()
            .is_some_and(|s| !s.eq_ignore_ascii_case("utf-8"))
    {
        return Err((FOUT1190, "expected UTF-8"));
    }
    if let Some(text) = binding {
        return text
            .decode(encoding)
            .map_err(|code| (code, "cannot decode text resource"));
    }
    let resolve = r
        .text_resolver
        .as_ref()
        .ok_or((FOUT1170, "text resource not bound"))?;
    resolve(uri).map(Into::into).map_err(|code| {
        // The resolver assumes UTF-8. An explicit encoding changes
        // which decoding error unparsed-text reports.
        let code = match code {
            FOUT1200 if encoding.is_some() => FOUT1190,
            other => other,
        };
        (code, "cannot resolve text resource")
    })
}
