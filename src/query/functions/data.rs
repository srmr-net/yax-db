//! Host-bound resources, JSON conversion and sequence serialization.
use super::*;
use crate::{BuildError, DocumentBuilder, Name, NodeKind, ValueKind};
use serde_json::Value;

fn json<'a>(v: &Value) -> Sequence<'a> {
    let item = match v {
        Value::Null => return vec![],
        Value::Bool(b) => Item::Atomic(Atomic::Boolean(*b)),
        Value::Number(n) => Item::Atomic(Atomic::Double(n.as_f64().unwrap())),
        Value::String(s) => Item::Atomic(Atomic::String(s.clone())),
        Value::Array(a) => Item::Function(FunctionItem::array(a.iter().map(json).collect())),
        Value::Object(m) => Item::Function(FunctionItem::map(
            m.iter()
                .map(|(k, v)| (Atomic::String(k.clone()), json(v)))
                .collect(),
        )),
    };
    vec![item]
}
fn json_xml(
    b: &mut DocumentBuilder,
    v: &Value,
    key: Option<&str>,
) -> std::result::Result<(), BuildError> {
    let local = match v {
        Value::Object(_) => "map",
        Value::Array(_) => "array",
        Value::Bool(_) => "boolean",
        Value::Null => "null",
        Value::String(_) => "string",
        Value::Number(_) => "number",
    };
    b.start_element(Name {
        local,
        uri: FN,
        prefix: "",
    })?;
    if let Some(k) = key {
        b.attribute(Name::unqualified("key"), k)?;
    }
    match v {
        Value::Object(m) => {
            for (k, value) in m {
                json_xml(b, value, Some(k))?
            }
        }
        Value::Array(a) => {
            for value in a {
                json_xml(b, value, None)?
            }
        }
        Value::Null => (),
        Value::String(s) => {
            if !s.is_empty() {
                b.text(s)?;
            }
        }
        _ => {
            b.text(&v.to_string())?;
        }
    }
    b.end_element()
}
fn to_json(items: &[Item<'_>]) -> Result<Value> {
    let x = match items {
        [] => return Ok(Value::Null),
        [x] => x,
        _ => return Err((SERE0023, "expected one JSON item")),
    };
    Ok(match x {
        Item::Function(f) if f.as_map().is_some() => {
            let mut m = serde_json::Map::new();
            for (k, v) in f.as_map().unwrap() {
                if m.insert(k.string_value(), to_json(v)?).is_some() {
                    return Err((SERE0022, "duplicate JSON name"));
                }
            }
            Value::Object(m)
        }
        Item::Function(f) => Value::Array(
            f.as_array()
                .ok_or((SENR0001, "function cannot be serialized"))?
                .iter()
                .map(|v| to_json(v))
                .collect::<Result<_>>()?,
        ),
        Item::Atomic(v) => match v.primitive() {
            Atomic::Boolean(b) => Value::Bool(*b),
            Atomic::Integer(n) => Value::from(*n),
            Atomic::Double(n) if n.fract() == 0. && n.abs() < 9_007_199_254_740_992. => {
                Value::from(*n as i64)
            }
            Atomic::Decimal(_) | Atomic::Double(_) => Value::Number(
                serde_json::Number::from_f64(double(v.primitive())?)
                    .ok_or((SERE0020, "non-finite number"))?,
            ),
            _ => Value::String(v.string_value()),
        },
        Item::Node(n) => Value::String(serialize(&[Item::Node(n.clone())], None)?),
    })
}
fn serialize(input: &[Item<'_>], options: Option<&Sequence<'_>>) -> Result<String> {
    let opt = |key| {
        options
            .filter(|v| !v.is_empty())
            .map(|v| collections::option(v, key))
            .transpose()
            .map(Option::flatten)
    };
    let method = opt("method")?.unwrap_or_else(|| "xml".into());
    if method == "json" {
        return Ok(to_json(input)?.to_string().replace('/', "\\/"));
    }
    if !matches!(method.as_str(), "xml" | "text") {
        return Err((Unsupported, "serialization method"));
    }
    let sep = opt("item-separator")?;
    let mut out = Vec::new();
    let mut atomic = false;
    for (i, x) in collections::flatten(input).iter().enumerate() {
        if let Some(s) = &sep {
            if i != 0 {
                out.extend_from_slice(s.as_bytes())
            }
        } else if atomic && matches!(x, Item::Atomic(_)) {
            out.push(b' ')
        }
        atomic = matches!(x, Item::Atomic(_));
        match x {
            Item::Function(_) => return Err((SENR0001, "function cannot be serialized")),
            Item::Node(n) if matches!(n.kind(), NodeKind::Value(ValueKind::Attribute(_))) => {
                return Err((SENR0001, "top-level attribute"));
            }
            _ if method == "text" => out.extend_from_slice(x.string_value().as_bytes()),
            Item::Atomic(a) => out
                .extend_from_slice(quick_xml::escape::partial_escape(a.string_value()).as_bytes()),
            Item::Node(n) => n
                .document()
                .write_subtree(n.pre(), &mut out)
                .map_err(|_| (SENR0001, "XML serialization failed"))?,
        }
    }
    String::from_utf8(out).map_err(|_| TYPE)
}
pub(super) fn call<'a>(
    name: &str,
    input: Sequence<'a>,
    args: Vec<Sequence<'a>>,
    ctx: &DynamicContext<'a>,
) -> Result<Sequence<'a>> {
    let scalar = |v| Ok(vec![Item::Atomic(v)]);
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
        if opts.as_map().unwrap().len() != 2 {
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
    if !input.is_empty()
        && !matches!(name, "parse-json" | "json-to-xml" | "load-xquery-module")
        && let Some(base) = ctx.base_uri.as_deref()
    {
        use iri_string::types::{IriAbsoluteStr, IriReferenceStr};
        if let Ok(reference) = IriReferenceStr::new(&uri)
            && reference.to_iri().is_err()
        {
            uri = reference
                .resolve_against(
                    IriAbsoluteStr::new(base).map_err(|_| (FORG0002, "invalid base URI"))?,
                )
                .to_string()
        }
    }
    let r = &ctx.resources;
    let doc = |u: &str| {
        r.documents
            .get(u)
            .and_then(|d| Node::stored(d, 0))
            .map(Item::Node)
            .ok_or((FODC0002, "document not bound"))
    };
    match name {
        "load-xquery-module" => {
            if uri.is_empty() {
                return Err((FOQM0001, "empty module URI"));
            }
            if let Some(options) = args.first()
                && !collections::function(options)?.as_map().unwrap().is_empty()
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
            let uris = r
                .collections
                .get(&uri)
                .ok_or((FODC0002, "collection not bound"))?;
            return uris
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
            return scalar(Atomic::Boolean(
                !input.is_empty()
                    && r.texts.contains_key(&uri)
                    && (args.is_empty()
                        || strings::string(&args[0])?.eq_ignore_ascii_case("utf-8")),
            ));
        }
        _ if input.is_empty() => return Ok(vec![]),
        "doc" => return Ok(vec![doc(&uri)?]),
        _ => (),
    }
    let s = if matches!(name, "parse-json" | "json-to-xml") {
        &uri
    } else {
        r.texts
            .get(&uri)
            .ok_or((FOUT1170, "text resource not bound"))?
    };
    let s = s.strip_prefix('\u{feff}').unwrap_or(s);
    if name.starts_with("unparsed-text") {
        if !args.is_empty() && !strings::string(&args[0])?.eq_ignore_ascii_case("utf-8") {
            return Err((FOUT1190, "expected UTF-8"));
        }
        if name == "unparsed-text-lines" {
            return Ok(s
                .replace("\r\n", "\n")
                .replace('\r', "\n")
                .lines()
                .map(|s| Item::Atomic(Atomic::String(s.into())))
                .collect());
        }
        return scalar(Atomic::String(s.into()));
    }
    if let Some(opts) = args.first()
        && !collections::function(opts)?.as_map().unwrap().is_empty()
    {
        return Err((Unsupported, "JSON parsing options"));
    }
    let v: Value = serde_json::from_str(s).map_err(|_| (FOJS0001, "invalid JSON"))?;
    if name == "json-to-xml" {
        let mut b = DocumentBuilder::default();
        let bad = |_| (FOJS0006, "cannot represent JSON as XML");
        json_xml(&mut b, &v, None).map_err(bad)?;
        return Ok(vec![Item::Node(Node::generated(
            b.finish().map_err(bad)?,
            0,
        ))]);
    }
    Ok(json(&v))
}
