//! In-process XSLT driver. Fixture and setup errors cannot satisfy error assertions.
use super::*;
use yax_db::{
    Document,
    query::{DynamicContext, Item, Node, QName, StaticContext},
    xslt::{Compiler, Options as RunOptions, Parameters},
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

fn parameter<'a>(
    set: &execute::Set<'_>,
    case: &Element,
    test: &Element,
    parent: &Element,
    param: &Element,
    node: Option<&Node<'a>>,
) -> Check<(QName, Vec<Item<'a>>)> {
    let sc = context(&[set.set, case, test, parent, param]);
    let name = sc
        .variable_name(param.get("name"))
        .map_err(|_| skip("invalid parameter QName"))?;
    let expr = param
        .attr("select")
        .ok_or_else(|| unsupported("catalog parameter source"))?;
    let mut ctx = DynamicContext::default();
    ctx.use_indexes(!set.scan);
    if let Some(n) = node {
        ctx.set_focus(Item::Node(n.clone()), 1, 1).map_err(fail)?;
    }
    let value = sc
        .compile(Language::XPath, expr)
        .and_then(|q| q.evaluate(&ctx))
        .map_err(|e| skip(format!("parameter expression: {e}")))?;
    Ok((name, value))
}
fn is_static(param: &Element) -> bool {
    matches!(param.get("static"), "yes" | "true" | "1")
}

pub(super) fn run(
    set: &execute::Set<'_>,
    case: &Element,
    env: Option<&Element>,
    test: &Element,
    result: &Element,
    streaming: bool,
    mut detail: Option<&mut Value>,
) -> Check<()> {
    let mut documents = vec![];
    let mut texts = vec![];
    let mut sheet = None;
    let mut packages = vec![];
    let mut input = None;
    let mut entry = None;
    let mut output = None;
    for e in test
        .children
        .iter()
        .chain(env.into_iter().flat_map(|v| &v.children))
    {
        match e.name.as_str() {
            "stylesheet" if e.get("role") == "secondary" => (),
            "package" if e.get("role") == "secondary" => {
                let source = xml(set, e)?;
                let manifest = catalog::parse(&source).map_err(|e| unsupported(e.to_string()))?;
                packages.push((
                    manifest.get("name").to_owned(),
                    manifest.attr("package-version").unwrap_or("1").to_owned(),
                    source,
                ));
            }
            "stylesheet" | "package" if sheet.is_none() => sheet = Some(e),
            "source" if e.get("role") == "." && input.is_none() => input = Some(e),
            "source"
                if e.get("role").is_empty()
                    && e.attr("uri").is_some()
                    && e.attr("validation").is_none()
                    && e.attr("select").is_none()
                    && e.attr("streaming").is_none() =>
            {
                let doc = Document::from_xml(&xml(set, e)?)
                    .map_err(|e| skip(format!("resource XML: {e}")))?;
                documents.push((e.get("uri").to_owned(), doc));
            }
            "resource"
                if e.get("media-type") == "text/plain"
                    && e.attr("uri").is_some()
                    && e.attr("file").is_some()
                    && e.attr("encoding").is_none() =>
            {
                let path = fixture(set.root, set.dir, e.get("file"))?;
                texts.push((
                    e.get("uri").to_owned(),
                    fs::read(path).map_err(|_| skip("unreadable text fixture"))?,
                ));
            }
            "param" => (),
            "schema"
                if matches!(
                    e.get("role"),
                    "" | "stylesheet-import" | "source-reference" | "secondary"
                ) => {}
            "output" if matches!(e.get("result-var"), "" | "result") => {
                output.get_or_insert(e);
            }
            "initial-mode" | "initial-template"
                if entry.is_none() && e.children.iter().all(|c| c.name == "param") =>
            {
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
        let response = if phase == "serialize" {
            json!({"serialization_error":e.code})
        } else {
            json!({"error":e.code})
        };
        results::check_result(
            set,
            case,
            result,
            &response,
            Some(results::Native::Failed(&e.messages)),
        )
    };
    let mut statics = std::collections::HashMap::new();
    for parent in env.into_iter().chain([test]) {
        for param in parent.named("param").filter(|p| is_static(p)) {
            let (name, value) = parameter(set, case, test, parent, param, None)?;
            let atoms = value
                .into_iter()
                .map(|v| match v {
                    Item::Atomic(a) => Ok(a),
                    _ => Err(unsupported("non-atomic static parameter")),
                })
                .collect::<Check<Vec<_>>>()?;
            statics.insert(name, atoms);
        }
    }
    let path = sheet
        .attr("file")
        .map(|file| fixture(set.root, set.dir, file))
        .transpose()?;
    let base_dir = path.as_deref().and_then(|p| p.parent()).unwrap_or(set.dir);
    let resolve = |uri: &str| {
        // A relative reference escaping the synthetic xslt:/module/ base
        // is resolved against the parent directory within the pinned suite.
        let path = if let Some(rel) = uri.strip_prefix("xslt:/") {
            fixture(set.root, base_dir.parent()?, rel).ok()?
        } else {
            fixture(set.root, base_dir, uri).ok()?
        };
        yax_db::decode_xml(&fs::read(path).ok()?).ok()
    };
    let library: Vec<_> = packages
        .iter()
        .map(|(name, version, xml)| yax_db::xslt::PackageSource { name, version, xml })
        .collect();
    let executable =
        match Compiler::compile_with_packages(&code, sheet.get("file"), statics, &library, resolve)
        {
            Ok(exe) => exe,
            Err(e) => return check_error(e, detail, "compile"),
        };
    if let Some(row) = detail.as_deref_mut() {
        row["phase"] = json!("setup");
    }
    let doc = if streaming {
        if input.is_some_and(|e| {
            e.attr("select").is_some()
                || !matches!(e.get("validation"), "" | "skip")
                || matches!(e.get("defines-stylesheet"), "true" | "1")
        }) || entry.is_some_and(|e| e.attr("select").is_some())
        {
            return Err(unsupported("streaming initial selection or validation"));
        }
        None
    } else if let Some(e) = input {
        if matches!(e.get("streaming"), "true" | "1")
            || matches!(e.get("defines-stylesheet"), "true" | "1")
            || !matches!(e.get("validation"), "" | "skip" | "strict" | "lax")
        {
            return Err(unsupported("special source processing"));
        }
        Some(Document::from_xml(&xml(set, e)?).map_err(|e| skip(format!("source XML: {e}")))?)
    } else {
        None
    };
    let mut node = doc.as_ref().and_then(|d| Node::stored(d, 0));
    let mut source_schemas;
    let materialized;
    if let (Some(e), Some(doc)) = (input, doc.as_ref())
        && matches!(e.get("validation"), "strict" | "lax")
    {
        source_schemas = yax_db::schema::SchemaRegistry::default();
        let mut roots = vec![];
        for schema in env
            .into_iter()
            .chain([test])
            .flat_map(|el| el.named("schema"))
            .filter(|s| matches!(s.get("role"), "" | "source-reference"))
        {
            let file = schema
                .attr("file")
                .ok_or_else(|| unsupported("inline source schema"))?;
            roots.push((format!("fixture:/{file}"), xml(set, schema)?.into(), None));
        }
        source_schemas
            .load_xsd_sources(roots, |uri| {
                let path = fixture(set.root, set.dir, uri.strip_prefix("fixture:/")?).ok()?;
                yax_db::decode_xml(&fs::read(path).ok()?).ok()
            })
            .map_err(|e| unsupported(format!("source schema: {e}")))?;
        let validate = |d| {
            if e.get("validation") == "strict" {
                source_schemas.validate(d)
            } else {
                source_schemas.validate_lax(d)
            }
            .map_err(|e| skip(format!("source validation: {e}")))
        };
        let annotations = validate(doc)?;
        materialized = annotations
            .materialized_document()
            .map_err(|e| skip(format!("source defaults: {e:?}")))?;
        node = if let Some(d) = &materialized {
            validate(d)?.validated_node(0)
        } else {
            annotations.validated_node(0)
        };
    }
    if let Some(e) = input
        && let Some(expr) = e.attr("select")
    {
        let sc = context(&[set.set, case, env.unwrap_or(test), e]);
        node = Some(select(&sc, expr, node, set.scan)?);
    }
    let mut params = Parameters::default();
    for (uri, doc) in &documents {
        params
            .documents
            .insert(uri.clone(), Node::stored(doc, 0).unwrap());
    }
    // File-backed sources retain their document URI through whitespace stripping.
    if let Some(e) = input
        && e.attr("uri").is_none()
        && let Some(file) = e.attr("file")
        && let Some(doc) = &doc
    {
        let path = fixture(set.root, set.dir, file)?;
        let uri = format!("file://{}", path.display()).replace(' ', "%20");
        params
            .documents
            .entry(uri)
            .or_insert_with(|| Node::stored(doc, 0).unwrap());
    }
    if let (Some(uri), Some(source)) = (input.and_then(|e| e.attr("uri")), node.as_ref()) {
        params
            .documents
            .entry(uri.to_owned())
            .or_insert_with(|| source.clone());
    }
    params.text_resources.extend(texts);
    for parent in env.into_iter().chain([test]).chain(entry) {
        for param in parent.named("param") {
            if is_static(param) {
                continue;
            }
            let (name, value) = parameter(set, case, test, parent, param, node.as_ref())?;
            let target = if matches!(parent.name.as_str(), "initial-mode" | "initial-template") {
                if matches!(param.get("tunnel"), "yes" | "true" | "1") {
                    &mut params.tunnel
                } else {
                    &mut params.template
                }
            } else {
                &mut params.global
            };
            target.insert(name, value);
        }
    }
    let mut options = RunOptions {
        scan: set.scan,
        enable_assertions: dependencies(set.set, case)
            .filter(|d| d.name == "enable_assertions")
            .last()
            .is_some_and(|d| !matches!(d.get("satisfied"), "false" | "0")),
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
                params.global_context = node.clone();
                node = Some(select(&sc, expr, node, set.scan)?);
            }
        }
    } else if node.is_none() && !(streaming && input.is_some()) && executable.has_template(&initial)
    {
        options.initial_template = Some(initial);
    }
    if streaming && let Err(e) = executable.check_streaming_entry(&options) {
        return check_error(e, detail, "compile");
    }
    let serialize = output.is_some_and(|o| matches!(o.get("serialize"), "yes" | "true" | "1"));
    let tree = match output.map(|o| o.get("tree")) {
        Some("no" | "false" | "0") if !serialize => Some(false),
        Some("yes" | "true" | "1") if !serialize => Some(true),
        _ => None,
    };
    let file = output.and_then(|o| o.attr("file"));
    let dir = set.dir.strip_prefix(set.root).unwrap_or(set.dir);
    let location = format!("memory:/{}/principal.xml", dir.display());
    let base = match file {
        Some("#absent") | None => location,
        Some(file) => results::output_uri(&location, file)?,
    };
    let initial_uri = (file != Some("#absent")).then_some(base.as_str());
    // A stylesheet may load a companion XML fixture that isn't an initial
    // source. Resolve only relative XML paths inside the pinned catalog.
    let mut resources = DynamicContext::default();
    let root = set.root.to_owned();
    let dir = base_dir.to_owned();
    resources.set_document_resolver(move |uri| {
        use yax_db::query::ErrorCode::FODC0002;
        if uri.is_empty() {
            return Document::from_xml(&code).map_err(|_| FODC0002);
        }
        if uri.contains(':')
            || Path::new(uri).is_absolute()
            || !(uri.ends_with(".xml") || uri.ends_with(".xsl"))
        {
            return Err(FODC0002);
        }
        let path = fixture(&root, &dir, uri).map_err(|_| FODC0002)?;
        let bytes = fs::read(path).map_err(|_| FODC0002)?;
        Document::from_xml(&yax_db::decode_xml(&bytes).map_err(|_| FODC0002)?).map_err(|_| FODC0002)
    });
    let run = if streaming {
        if params.global_context.is_some()
            || !params.template.is_empty()
            || !params.tunnel.is_empty()
            || !params.documents.is_empty()
            || !params.text_resources.is_empty()
        {
            return Err(unsupported("streaming context bindings"));
        }
        let uri = executable.stream_source_uri(&options);
        let path = match (uri, input) {
            (Some(file), None) => fixture(set.root, base_dir, file)?,
            (None, Some(source)) if executable.streams_input(&options) => fixture(
                set.root,
                set.dir,
                source
                    .attr("file")
                    .ok_or_else(|| unsupported("inline streaming source"))?,
            )?,
            _ => return Err(unsupported("no incremental input plan")),
        };
        let reader =
            std::io::BufReader::new(fs::File::open(path).map_err(|_| skip("unreadable stream"))?);
        if let Some(row) = detail.as_deref_mut() {
            row["streamed"] = json!(true);
        }
        executable.transform_streaming_with_parameters(reader, uri, options, tree, params)
    } else {
        executable.transform_results_with_resources(
            node,
            options,
            params,
            tree,
            initial_uri,
            resolve,
            resources,
        )
    };
    let delivery = match run {
        Ok(items) => items,
        Err(e) if serialize && e.code == "SENR0001" => return check_error(e, detail, "serialize"),
        Err(e) => return check_error(e, detail, "transform"),
    };
    let items = &delivery.principal.items;
    let mut response = json!({});
    let mut serialized = None;
    if serialize || assertions::needs_output(result) {
        match delivery.principal.serialize() {
            Ok(text) => {
                response["serialized"] = json!(text);
                if serialize {
                    serialized = Some(vec![Item::Atomic(yax_db::query::Atomic::String(text))]);
                }
            }
            Err(e) => {
                if let Some(row) = detail {
                    row["phase"] = json!("serialize");
                    row["diagnostic"] = json!({"code":e.code,"message":e.message});
                }
                return results::check_result(
                    set,
                    case,
                    result,
                    &json!({"serialization_error":e.code}),
                    Some(results::Native::Failed(&delivery.messages)),
                );
            }
        }
    }
    if let Some(row) = detail {
        row["phase"] = json!("assert");
    }
    results::check_result(
        set,
        case,
        result,
        &response,
        Some(results::Native::Output(
            serialized.as_deref().unwrap_or(items),
            &executable,
            &delivery,
            &base,
        )),
    )
}
