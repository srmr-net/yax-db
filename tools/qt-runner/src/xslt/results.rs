//! Keep processor errors, unsupported assertions and invalid protocol data distinct.
use super::*;
use yax_db::{
    Document,
    query::{Atomic, DynamicContext, Item, QName, StaticContext},
};

#[derive(Clone, Copy)]
pub(super) enum Native<'s, 'a> {
    Failed(&'s [yax_db::xslt::Message]),
    Message(&'s yax_db::xslt::Message),
    Output(
        &'s [Item<'a>],
        &'s yax_db::xslt::Executable,
        &'s yax_db::xslt::Transformation<'a>,
        &'s str,
    ),
}

pub(super) fn output_uri(base: &str, href: &str) -> Check<String> {
    use iri_string::types::{IriAbsoluteStr, IriReferenceStr};
    let base = IriAbsoluteStr::new(base).map_err(|_| skip("invalid base output URI"))?;
    let reference = IriReferenceStr::new(href).map_err(|_| skip("invalid result URI"))?;
    Ok(reference.resolve_against(base).and_normalize().to_string())
}
fn compare(
    set: &execute::Set<'_>,
    case: &Element,
    a: &Element,
    value: &Value,
    native: Option<Native<'_, '_>>,
) -> Check<bool> {
    let kind = a.name.as_str();
    match kind {
        "result" | "all-of" | "any-of" => {
            if a.children.is_empty() {
                return Err(fail("empty result assertion"));
            }
            let any = kind == "any-of";
            let mut unknown = None;
            for child in &a.children {
                match compare(set, case, child, value, native) {
                    Ok(b) if b == any => return Ok(any),
                    Err(("SKIP", why)) => unknown = Some(skip(why)),
                    Err(e) => return Err(e),
                    _ => (),
                }
            }
            return unknown.map_or(Ok(!any), Err);
        }
        "not" if a.children.len() == 1 => {
            return Ok(!compare(set, case, &a.children[0], value, native)?);
        }
        "assert-result-document" => {
            if let Some(Native::Output(_, exe, delivery, base)) = native {
                let uri = output_uri(base, a.get("uri"))?;
                let Some(doc) = delivery.secondary.get(&uri) else {
                    return Ok(false);
                };
                let [child] = a.children.as_slice() else {
                    return Err(skip("complex result-document assertion"));
                };
                let mut response = json!({});
                if assertions::needs_output(child) {
                    response = match doc.serialize() {
                        Ok(text) => json!({"serialized":text}),
                        Err(e) => json!({"serialization_error":e.code}),
                    };
                }
                return compare(
                    set,
                    case,
                    child,
                    &response,
                    Some(Native::Output(&doc.items, exe, delivery, base)),
                );
            }
            let Some(doc) = value.get("documents").and_then(|v| v.get(a.get("uri"))) else {
                return Ok(false);
            };
            return nested(set, case, a, doc);
        }
        "assert-message" => {
            let mut unknown = None;
            if let Some(source) = native {
                let messages = match source {
                    Native::Output(_, _, delivery, _) => delivery.messages.as_slice(),
                    Native::Failed(messages) => messages,
                    Native::Message(_) => return Ok(false),
                };
                let [child] = a.children.as_slice() else {
                    return Err(skip("complex message assertion"));
                };
                for message in messages {
                    match compare(
                        set,
                        case,
                        child,
                        &Value::Null,
                        Some(Native::Message(message)),
                    ) {
                        Ok(true) => return Ok(true),
                        Err(("SKIP", why)) => unknown = Some(skip(why)),
                        Err(e) => return Err(e),
                        _ => (),
                    }
                }
                return unknown.map_or(Ok(false), Err);
            }
            for message in value
                .get("messages")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                match nested(set, case, a, message) {
                    Ok(true) => return Ok(true),
                    Err(("SKIP", why)) => unknown = Some(skip(why)),
                    Err(e) => return Err(e),
                    _ => (),
                }
            }
            return unknown.map_or(Ok(false), Err);
        }
        "assert-warning" => return Err(skip("assert-warning")),
        _ => (),
    }
    if let Some(code) = value["serialization_error"].as_str() {
        return Ok(matches!(kind, "error" | "assert-serialization-error")
            && (a.get("code") == "*" || a.get("code") == code));
    }
    if let Some(code) = value["error"].as_str() {
        let expected = a.get("code");
        if kind != "error" {
            return Ok(false);
        }
        if expected == "*" || expected == code {
            return Ok(true);
        }
        if expected.contains(':') && !expected.starts_with("Q{") {
            let mut sc = StaticContext::default();
            assertion_namespaces(set, case, a, &mut sc);
            if let Ok(q) = sc.variable_name(expected) {
                return Ok(format!("Q{{{}}}{}", q.uri, q.local) == code);
            }
        }
        return Ok(false);
    }
    if kind == "error" {
        return Ok(false);
    }
    if let Some(Native::Output(seq, exe, _, _)) = native {
        return check_items(set, case, a, value, seq.to_vec(), exe.result_context());
    }
    if let Some(Native::Message(message)) = native {
        return check_items(
            set,
            case,
            a,
            value,
            vec![Item::Node(message.content.clone())],
            StaticContext::default(),
        );
    }
    let doc;
    let items = if let Some(xml) = value["xml"].as_str() {
        doc = Document::from_xml(xml).map_err(|e| fail(format!("invalid result XML: {e}")))?;
        vec![Item::Node(yax_db::query::Node::stored(&doc, 0).unwrap())]
    } else if let Some(text) = value["string"].as_str() {
        vec![Item::Atomic(Atomic::String(text.into()))]
    } else if value["empty"] == true || assertions::needs_output(a) {
        vec![]
    } else {
        return Err(skip("processor supplied no XDM value"));
    };
    check_items(set, case, a, value, items, StaticContext::default())
}

fn assertion_namespaces(
    set: &execute::Set<'_>,
    case: &Element,
    a: &Element,
    sc: &mut StaticContext,
) {
    // A prefix used by an XPath assertion may be declared on an enclosing
    // all-of, any-of or not. Only inherit declarations along this branch.
    fn assertion_path<'a>(el: &'a Element, target: &Element, path: &mut Vec<&'a Element>) -> bool {
        path.push(el);
        if std::ptr::eq(el, target) || el.children.iter().any(|c| assertion_path(c, target, path)) {
            return true;
        }
        path.pop();
        false
    }
    let mut path = vec![set.set, case];
    if !assertion_path(case.child("result").unwrap_or(a), a, &mut path) {
        path.push(a);
    }
    for el in path {
        for (key, uri) in &el.attributes {
            if let Some(prefix) = key.strip_prefix("xmlns:") {
                sc.namespace(prefix, uri);
            }
        }
    }
}

fn check_items(
    set: &execute::Set<'_>,
    case: &Element,
    a: &Element,
    value: &Value,
    items: Vec<Item<'_>>,
    mut sc: StaticContext,
) -> Check<bool> {
    let kind = a.name.as_str();
    let output = value["serialized"].as_str().map(Ok);
    assertion_namespaces(set, case, a, &mut sc);
    let mut ctx = DynamicContext::default();
    ctx.use_indexes(!set.scan);
    // The XSLT catalog defaults normalize-space to true, unlike FOTS.
    if kind == "assert-string-value" && a.attr("normalize-space").is_none() {
        return Ok(assertions::normalize(&assertions::string_value(&items))
            == assertions::normalize(&a.text));
    }
    if let [item] = items.as_slice() {
        ctx.set_focus(item.clone(), 1, 1).map_err(fail)?;
    }
    ctx.bind(
        QName {
            uri: String::new(),
            local: "result".into(),
        },
        items.clone(),
    );
    assertions::check(
        &sc,
        output,
        a,
        &items,
        &|file| {
            let path = fixture(set.root, set.dir, file)?;
            let mut bytes =
                fs::read(path).map_err(|_| skip(format!("unreadable assertion {file}")))?;
            // Match the W3C driver's line ending handling for serialization fixtures.
            if kind == "assert-serialization" {
                bytes.retain(|&b| b != b'\r');
            }
            Ok(bytes)
        },
        &mut |expr| {
            sc.compile(Language::XPath, expr)
                .and_then(|q| q.evaluate(&ctx))
                .map_err(|e| skip(format!("unverified XPath assertion: {e}")))
        },
    )
}

fn nested(set: &execute::Set<'_>, case: &Element, a: &Element, value: &Value) -> Check<bool> {
    if a.children.len() != 1 {
        return Err(skip(format!("complex {}", a.name)));
    }
    compare(set, case, &a.children[0], value, None)
}

pub(super) fn verify(
    set: &execute::Set<'_>,
    case: &Element,
    result: &Element,
    response: &Value,
) -> Check<()> {
    if let Some(reason) = response["unsupported"].as_str() {
        return Err(("UNSUPPORTED", reason.to_owned()));
    }
    validate(response)?;
    check_result(set, case, result, response, None)
}

pub(super) fn check_result(
    set: &execute::Set<'_>,
    case: &Element,
    result: &Element,
    response: &Value,
    native: Option<Native<'_, '_>>,
) -> Check<()> {
    if compare(set, case, result, response, native)? {
        Ok(())
    } else if let Some(code) = response["serialization_error"].as_str() {
        Err(fail(format!("unexpected serialization error {code}")))
    } else if let Some(code) = response["error"].as_str() {
        Err(fail(format!("unexpected transformation error {code}")))
    } else {
        Err(fail("XSLT result did not match assertion"))
    }
}

// Validate the whole response before any-of or not can mask protocol errors.
fn validate(value: &Value) -> Check<()> {
    let object = value
        .as_object()
        .ok_or_else(|| fail("expected result object"))?;
    let mut primary = 0;
    let mut output = 0;
    for (key, v) in object {
        match key.as_str() {
            "xml" | "string" if v.is_string() => primary += 1,
            "empty" if v == true => primary += 1,
            "serialized" if v.is_string() => output += 1,
            "error" | "serialization_error"
                if v.as_str().is_some_and(|s| {
                    !s.is_empty() && s != "*" && !s.contains(char::is_whitespace)
                }) =>
            {
                if key == "error" {
                    primary += 1
                } else {
                    output += 1
                }
            }
            "documents" if v.is_object() => {
                for doc in v.as_object().unwrap().values() {
                    validate(doc)?;
                }
            }
            "messages" if v.is_array() => {
                for message in v.as_array().unwrap() {
                    validate(message)?;
                }
            }
            _ => return Err(fail(format!("invalid processor field {key}"))),
        }
    }
    if primary + output == 0
        || primary > 1
        || output > 1
        || (output > 0 && object.contains_key("error"))
    {
        return Err(fail("missing or conflicting processor results"));
    }
    Ok(())
}
