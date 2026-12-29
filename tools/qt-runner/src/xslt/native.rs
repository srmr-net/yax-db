//! In-process XSLT driver. Fixture and setup errors cannot satisfy error assertions.
use super::*;
use yax_db::{
    Document,
    query::{DynamicContext, Item, Node, QName, StaticContext},
    xslt::{Compiler, Options as RunOptions},
};

const XSL: &str = "http://www.w3.org/1999/XSL/Transform";
fn unsupported(reason: impl Into<String>) -> (&'static str, String) {
    ("UNSUPPORTED", reason.into())
}

fn xml(set: &execute::Set<'_>, e: &Element) -> Check<String> {
    if let Some(file) = e.attr("file") {
        let path = fixture(set.root, set.dir, file)?;
        let bytes = fs::read(path).map_err(|_| skip(format!("unreadable fixture {file}")))?;
        yax_db::decode_xml(&bytes).map_err(|_| skip(format!("invalid fixture encoding {file}")))
    } else {
        e.child("content")
            .map(|c| c.text.clone())
            .ok_or_else(|| skip(format!("missing {} content", e.name)))
    }
}

fn context(elements: &[&Element]) -> StaticContext {
    let mut sc = StaticContext::default();
    sc.namespace("xsl", XSL);
    for el in elements {
        for (name, value) in &el.attributes {
            if let Some(prefix) = name.strip_prefix("xmlns:") {
                sc.namespace(prefix, value);
            }
        }
    }
    sc
}

fn select<'a>(
    sc: &StaticContext,
    expr: &str,
    node: Option<Node<'a>>,
    scan: bool,
) -> Check<Node<'a>> {
    let mut ctx = DynamicContext::default();
    ctx.use_indexes(!scan);
    if let Some(n) = node {
        ctx.set_focus(Item::Node(n), 1, 1).map_err(fail)?;
    }
    let items = sc
        .compile(Language::XPath, expr)
        .and_then(|q| q.evaluate(&ctx))
        .map_err(|e| skip(format!("initial selection: {e}")))?;
    match items.as_slice() {
        [Item::Node(n)] => Ok(n.clone()),
        _ => Err(unsupported("initial selection requires a singleton node")),
    }
}

pub(super) fn run(
    set: &execute::Set<'_>,
    case: &Element,
    env: Option<&Element>,
    test: &Element,
    result: &Element,
    mut detail: Option<&mut Value>,
) -> Check<()> {
    let mut sheet = None;
    let mut input = None;
    let mut entry = None;
    for e in test
        .children
        .iter()
        .chain(env.into_iter().flat_map(|v| &v.children))
    {
        match e.name.as_str() {
            "stylesheet" if e.get("role") != "secondary" && sheet.is_none() => sheet = Some(e),
            "source" if e.get("role") == "." && input.is_none() => input = Some(e),
            "initial-mode" | "initial-template" if entry.is_none() && e.children.is_empty() => {
                entry = Some(e)
            }
            _ => return Err(unsupported(format!("catalog {}", e.name))),
        }
    }
    let sheet = sheet.ok_or_else(|| unsupported("no principal stylesheet"))?;
    let code = xml(set, sheet)?;
    // The importer cannot process DTDs. An importer rejection is not a static XSLT error.
    if code.contains("<!DOCTYPE") {
        return Err(unsupported("stylesheet DTD"));
    }
    let check_error = |e: yax_db::xslt::Error, detail: Option<&mut Value>, phase: &str| {
        if let Some(row) = detail {
            row["phase"] = json!(phase);
            row["diagnostic"] = json!({"code":e.code,"message":e.message});
        }
        if e.code == "UNSUPPORTED" {
            return Err(unsupported(e.message));
        }
        results::check_result(set, case, result, &json!({"error":e.code}), None)
    };
    let executable = match Compiler::compile(&code) {
        Ok(exe) => exe,
        Err(e) => return check_error(e, detail, "compile"),
    };
    if let Some(row) = detail.as_deref_mut() {
        row["phase"] = json!("setup");
    }
    let doc = if let Some(e) = input {
        if matches!(e.get("streaming"), "true" | "1")
            || matches!(e.get("defines-stylesheet"), "true" | "1")
            || !matches!(e.get("validation"), "" | "skip")
        {
            return Err(unsupported("special source processing"));
        }
        Some(Document::from_xml(&xml(set, e)?).map_err(|e| skip(format!("source XML: {e}")))?)
    } else {
        None
    };
    let mut node = doc.as_ref().and_then(|d| Node::stored(d, 0));
    if let Some(e) = input
        && let Some(expr) = e.attr("select")
    {
        let sc = context(&[set.set, case, env.unwrap_or(test), e]);
        node = Some(select(&sc, expr, node, set.scan)?);
    }
    let mut options = RunOptions {
        scan: set.scan,
        ..Default::default()
    };
    let initial = QName {
        uri: XSL.into(),
        local: "initial-template".into(),
    };
    if let Some(e) = entry {
        let sc = context(&[set.set, case, test, e]);
        let name = || {
            sc.variable_name(e.get("name"))
                .map_err(|_| skip("invalid entry QName"))
        };
        if e.name == "initial-template" {
            options.initial_template = Some(if e.attr("name").is_none() {
                initial
            } else {
                name()?
            });
        } else {
            match e.get("name") {
                "#unnamed" => options.unnamed_mode = true,
                "#default" | "" => (),
                _ => options.initial_mode = Some(name()?),
            }
            if let Some(expr) = e.attr("select") {
                node = Some(select(&sc, expr, node, set.scan)?);
            }
        }
    } else if executable.has_template(&initial) {
        options.initial_template = Some(initial);
    }
    let doc = match executable.transform_optional(node, options) {
        Ok(doc) => doc,
        Err(e) => return check_error(e, detail, "transform"),
    };
    if let Some(row) = detail {
        row["phase"] = json!("assert");
    }
    let mut response = json!({});
    if assertions::needs_output(result) {
        let mut bytes = Vec::new();
        doc.write_xml(&mut bytes).map_err(|e| fail(e.to_string()))?;
        response["serialized"] = json!(String::from_utf8(bytes).map_err(|e| fail(e.to_string()))?);
    }
    results::check_result(set, case, result, &response, Some(&doc))
}
