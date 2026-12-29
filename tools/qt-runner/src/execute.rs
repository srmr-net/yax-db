use super::*;
use yax_db::{
    Document,
    query::{DynamicContext, Item, Node, QName, StaticContext, update::ExpressionClass},
    schema::SchemaRegistry,
};

fn skip(reason: impl Into<String>) -> (&'static str, String) {
    ("SKIP", reason.into())
}

fn read_bytes(base: &Path, file: &str, root: &Path) -> Check<Vec<u8>> {
    let path = base
        .join(file)
        .canonicalize()
        .map_err(|_| skip(format!("missing file {file}")))?;
    if !path.starts_with(root) {
        return Err(skip("resource outside suite"));
    }
    fs::read(path).map_err(|_| skip(format!("unreadable resource {file}")))
}

fn read(base: &Path, file: &str, root: &Path) -> Check<String> {
    String::from_utf8(read_bytes(base, file, root)?)
        .map_err(|_| skip(format!("unreadable resource {file}")))
}

fn bind_source<'a>(
    ctx: &mut DynamicContext<'a>,
    sc: &StaticContext,
    role: &str,
    uri: &str,
    root: Node<'a>,
    implicit_focus: bool,
) -> Check<()> {
    ctx.bind_document_node(uri, root.clone())
        .map_err(|_| skip("invalid source root"))?;
    let node = Item::Node(root);
    if implicit_focus || role == "." {
        ctx.set_focus(node.clone(), 1, 1).unwrap();
    }
    if let Some(var) = role.strip_prefix('$') {
        ctx.bind(
            sc.variable_name(var)
                .map_err(|_| skip("invalid source role"))?,
            vec![node],
        );
    }
    Ok(())
}

// Test-local storage. An output URI never grants access to the host filesystem.
struct Stage {
    documents: Vec<Option<Document>>,
    outputs: Vec<(String, Document)>,
}

pub struct Set<'a> {
    pub catalog: &'a Element,
    pub root: &'a Path,
    pub set: &'a Element,
    pub dir: &'a Path,
    pub filename: &'a str,
    pub lang: Language,
    pub scan: bool,
    pub updates: bool,
}

fn permits_error(result: &Element) -> bool {
    result.name == "error" || result.children.iter().any(permits_error)
}

impl Set<'_> {
    pub fn run(&self, case: &Element, correction: Option<&str>) -> Check<()> {
        catalog::eligible(self.set, case, self.lang, self.updates)?;
        let result = case.child("result").ok_or_else(|| skip("missing result"))?;
        let test = case.child("test").ok_or_else(|| skip("missing test"))?;
        let steps: Vec<_> = case.named("test").collect();
        if !self.updates && (test.attr("update").is_some() || steps.len() != 1) {
            return Err(skip("update sequence"));
        }
        if steps[..steps.len() - 1]
            .iter()
            .any(|t| t.get("update") != "true")
        {
            return Err(skip("intermediate non-updating query"));
        }
        // Each new context borrows its snapshot through the final assertion.
        let snapshots: Vec<std::cell::OnceCell<Stage>> = (0..steps.len())
            .map(|_| std::cell::OnceCell::new())
            .collect();
        let mut mutable = Vec::new();
        let mut sc = StaticContext::default();
        // A deterministic, hierarchical URI for inline catalog expressions.
        // Only suite-local text files and explicit bindings are accessible.
        let relative = self
            .dir
            .strip_prefix(self.root)
            .map_err(|_| skip("test outside suite"))?;
        let mut directory = String::from("https://suite.invalid/");
        if !relative.as_os_str().is_empty() {
            directory.push_str(&relative.to_string_lossy());
            directory.push('/');
        }
        let default_base = format!("{directory}{}", test.attr("file").unwrap_or(self.filename));
        let mut base = Some(default_base.as_str());
        for (prefix, uri) in [
            ("xs", "http://www.w3.org/2001/XMLSchema"),
            ("xsi", "http://www.w3.org/2001/XMLSchema-instance"),
            ("math", "http://www.w3.org/2005/xpath-functions/math"),
            ("map", "http://www.w3.org/2005/xpath-functions/map"),
            ("array", "http://www.w3.org/2005/xpath-functions/array"),
            ("err", "http://www.w3.org/2005/xqt-errors"),
        ] {
            sc.namespace(prefix, uri);
        }

        if self.lang == Language::XQuery {
            for module in case.named("module") {
                if module.get("uri").is_empty() {
                    continue;
                }
                let file = module.get("file");
                let text = read(self.dir, file, self.root)?;
                let location = module
                    .attr("location")
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("{directory}{file}"));
                sc.register_module(module.get("uri"), &location, &text)
                    .map_err(|_| skip("invalid catalog module"))?;
            }
        }
        let mut docs = Vec::new();
        let mut ctx = DynamicContext::default();
        let root = self.root.to_owned();
        let local_bytes = move |uri: &str| {
            use yax_db::query::ErrorCode::FOUT1170;
            let relative = uri.strip_prefix("https://suite.invalid/").ok_or(FOUT1170)?;
            let relative = percent_encoding::percent_decode_str(relative)
                .decode_utf8()
                .map_err(|_| FOUT1170)?;
            let file = root
                .join(relative.as_ref())
                .canonicalize()
                .map_err(|_| FOUT1170)?;
            if !file.starts_with(&root) || !file.is_file() {
                return Err(FOUT1170);
            }
            fs::read(file).map_err(|_| FOUT1170)
        };
        let schema_bytes = local_bytes.clone();
        let local_schema = move |uri: &str| {
            yax_db::decode_xml(&schema_bytes(uri)?).map_err(|_| yax_db::query::ErrorCode::FOUT1200)
        };
        let document_bytes = local_bytes.clone();
        let local_text = move |uri: &str| {
            String::from_utf8(local_bytes(uri)?).map_err(|_| yax_db::query::ErrorCode::FOUT1200)
        };
        ctx.set_document_resolver(move |uri| {
            use yax_db::query::ErrorCode::FODC0002;
            let bytes = document_bytes(uri).map_err(|_| FODC0002)?;
            Document::from_reader(bytes.as_slice()).map_err(|_| FODC0002)
        });
        sc.set_schema_resolver(local_schema.clone());
        ctx.set_text_resolver(local_text.clone());
        ctx.set_xml_entity_resolver(local_text);
        let mut context_select = None;
        let mut params = vec![];
        let mut computed_collections = vec![];
        if let Some(env) = case.child("environment") {
            let (env, dir) = if let Some(id) = env.attr("ref") {
                if let Some(local) = self.set.named("environment").find(|e| e.get("name") == id) {
                    (local, self.dir)
                } else if let Some(global) = self
                    .catalog
                    .named("environment")
                    .find(|e| e.get("name") == id)
                {
                    (global, self.root)
                } else {
                    return Err(skip(format!("unknown environment {id}")));
                }
            } else {
                (env, self.dir)
            };
            if let Some(entry) = env.child("static-base-uri") {
                base = match entry.get("uri") {
                    "#UNDEFINED" | "UNDEFINED" => None,
                    uri => Some(uri),
                };
            }
            let resolve = |uri: &str| -> String {
                use iri_string::types::{IriAbsoluteStr, IriReferenceStr};
                if let Some(b) = base.and_then(|b| IriAbsoluteStr::new(b).ok())
                    && let Ok(r) = IriReferenceStr::new(uri)
                    && r.to_iri().is_err()
                {
                    return r.resolve_against(b).to_string();
                }
                uri.into()
            };
            // Sources may precede the schema that declares their root.
            if env.child("schema").is_some() {
                let mut registry = SchemaRegistry::default();
                let mut roots = vec![];
                for schema in env.named("schema") {
                    if !matches!(schema.get("xsd-version"), "" | "1.0") {
                        return Err(skip("unsupported XSD version"));
                    }
                    if schema.attr("file").is_none()
                        && schema.get("uri") == "http://www.w3.org/2005/xpath-functions"
                    {
                        registry
                            .load_function_schema()
                            .map_err(|e| skip(e.to_string()))?;
                        continue;
                    }
                    let file = schema
                        .attr("file")
                        .ok_or_else(|| skip("schema without local fixture"))?;
                    let text = yax_db::decode_xml(&read_bytes(dir, file, self.root)?)
                        .map_err(|_| skip(format!("invalid schema encoding {file}")))?;
                    let path = dir
                        .join(file)
                        .canonicalize()
                        .map_err(|_| skip("invalid schema path"))?;
                    let relative = path
                        .strip_prefix(self.root)
                        .map_err(|_| skip("schema outside suite"))?;
                    roots.push((
                        format!("https://suite.invalid/{}", relative.to_string_lossy()),
                        text.into(),
                        schema.attr("uri").map(str::to_owned),
                    ));
                }
                if !roots.is_empty() {
                    registry
                        .load_xsd_sources(roots, |uri| local_schema(uri).ok())
                        .map_err(|e| {
                            skip(format!(
                                "schema {}: {e}",
                                env.child("schema").unwrap().get("file")
                            ))
                        })?;
                }
                sc.set_schema_registry(registry);
            }
            for entry in env.named("namespace") {
                sc.namespace(entry.get("prefix"), entry.get("uri"));
            }
            for entry in env.named("decimal-format") {
                let properties: Vec<_> = entry
                    .attributes
                    .iter()
                    .filter(|(k, _)| k != "name" && k != "xmlns" && !k.contains(':'))
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                sc.set_decimal_format(entry.attr("name"), &properties)
                    .map_err(|code| skip(format!("invalid environment decimal format: {code}")))?;
            }
            for entry in &env.children {
                match entry.name.as_str() {
                    "collation" => {
                        let uri = entry.get("uri");
                        if matches!(entry.get("default"), "true" | "1") {
                            sc.set_default_collation(uri)
                        } else {
                            StaticContext::default().set_default_collation(uri)
                        }
                        .map_err(|_| skip(format!("unknown environment collation {uri}")))?;
                    }
                    "context-item" => context_select = Some(entry.get("select")),
                    "static-base-uri" => (),
                    "param" => params.push(entry),
                    "resource" => {
                        let file = entry.get("file");
                        ctx.bind_text_bytes(
                            resolve(entry.attr("uri").unwrap_or(file)),
                            read_bytes(dir, file, self.root)?,
                            entry.attr("encoding").filter(|label| !label.is_empty()),
                        );
                    }
                    "collection" => {
                        let name = if entry.get("uri").is_empty() {
                            String::new()
                        } else {
                            resolve(entry.get("uri"))
                        };
                        if entry.child("query").is_some() {
                            if entry.child("source").is_some() {
                                return Err(skip("mixed source and query collection"));
                            }
                            let uris = entry
                                .named("query")
                                .filter_map(|q| q.attr("uri"))
                                .map(resolve)
                                .collect();
                            computed_collections.push((name, entry, uris));
                            continue;
                        }
                        let mut uris = vec![];
                        for source in entry.named("source") {
                            let uri = resolve(source.attr("uri").unwrap_or(source.get("file")));
                            let xml = read_bytes(dir, source.get("file"), self.root)?;
                            docs.push((
                                "",
                                uri.clone(),
                                Document::from_reader(xml.as_slice())
                                    .map_err(|_| skip("unsupported collection document"))?,
                                source.get("validation"),
                            ));
                            uris.push(uri.to_owned());
                        }
                        ctx.bind_collection(name, uris);
                    }
                    "namespace" | "decimal-format" | "schema" => (),
                    "description" | "created" | "modified" => {}
                    "source" => {
                        let role = entry.get("role");
                        if self.updates && matches!(entry.get("mutable"), "true" | "1") {
                            mutable.push(docs.len());
                        }
                        if !role.is_empty() && role != "." && !role.starts_with('$') {
                            return Err(skip("source role"));
                        }
                        let file = entry.get("file");
                        let xml = read_bytes(dir, file, self.root)?;
                        let doc = Document::from_reader(xml.as_slice())
                            .map_err(|_| skip("unsupported source document"))?;
                        docs.push((
                            role,
                            resolve(entry.attr("uri").unwrap_or(entry.get("file"))),
                            doc,
                            entry.get("validation"),
                        ));
                    }
                    other => return Err(skip(format!("environment {other}"))),
                }
            }
        }
        if let Some(uri) = base {
            sc.set_base_uri(uri)
                .map_err(|_| skip("invalid static base URI"))?
        }
        for (_, _, doc, mode) in &mut docs {
            let registry = sc.schema_registry();
            let checked = match *mode {
                "strict" => registry.validate(doc),
                "lax" => registry.validate_lax(doc),
                _ => continue,
            }
            .map_err(|e| skip(format!("{mode} source validation: {e}")))?;
            if let Some(updated) = checked
                .materialized_document()
                .map_err(|_| skip("cannot materialize validated source"))?
            {
                *doc = updated;
            }
        }
        let implicit_focus = mutable.len() == 1
            && context_select.is_none()
            && !docs.iter().any(|(role, ..)| *role == ".");
        for (i, (role, uri, doc, mode)) in docs.iter().enumerate() {
            let root = match *mode {
                "" | "skip" => Node::stored(doc, 0).unwrap(),
                "strict" | "lax" => {
                    let registry = sc.schema_registry();
                    let checked = if *mode == "lax" {
                        registry.validate_lax(doc)
                    } else {
                        registry.validate(doc)
                    };
                    checked
                        .map_err(|e| skip(format!("{mode} source validation: {e}")))?
                        .validated_node(0)
                        .unwrap()
                }
                _ => return Err(skip(format!("unknown source validation {mode}"))),
            };
            bind_source(
                &mut ctx,
                &sc,
                role,
                uri,
                root,
                implicit_focus && mutable[0] == i,
            )?;
        }
        ctx.use_indexes(!self.scan);
        // Resolve parameters after loading documents, in declaration order.
        // The engine accepts host bindings with or without an external prolog.
        for param in params {
            let name = sc
                .variable_name(param.get("name"))
                .map_err(|_| skip("invalid parameter name"))?;
            let select = param
                .attr("select")
                .ok_or_else(|| skip("parameter without select"))?;
            let values = sc
                .compile(Language::XPath, select)
                .and_then(|q| q.evaluate(&ctx))
                .map_err(|e| skip(format!("parameter {select}: {e}")))?;
            if let Some(ty) = param.attr("as")
                && !sc
                    .matches_type(&values, ty)
                    .map_err(|e| skip(format!("parameter type {ty}: {e}")))?
            {
                return Err(skip(format!("parameter does not match {ty}")));
            }
            ctx.bind(name, values);
        }
        for (name, entry, uris) in computed_collections {
            let mut items = vec![];
            for query in entry.named("query") {
                let values = sc
                    .compile(Language::XQuery, &query.text)
                    .and_then(|q| q.evaluate(&ctx))
                    .map_err(|e| skip(format!("collection query: {e}")))?;
                items.extend(values);
            }
            ctx.bind_collection_items(name, items, uris);
        }
        if let Some(select) = context_select {
            let items = sc
                .compile(Language::XPath, select)
                .and_then(|q| q.evaluate(&ctx))
                .map_err(|e| skip(format!("context item: {e}")))?;
            let [item] = items.as_slice() else {
                return Err(skip("expected one environment context item"));
            };
            ctx.set_focus(item.clone(), 1, 1).unwrap();
        }
        // Track parser rejections separately from wrong answers.
        let handle = |e: yax_db::query::Error, status| {
            if !permits_error(result) {
                let status = if e.code == yax_db::query::ErrorCode::Unsupported && status == "FAIL"
                {
                    "UNSUPPORTED"
                } else {
                    status
                };
                return Err((status, e.to_string()));
            }
            if e.code == yax_db::query::ErrorCode::Unsupported {
                return Err(skip(format!("unverified error code: {e}")));
            }
            if assertions::matches_error(result, &e.code_name()) {
                Ok(())
            } else {
                Err(("FAIL", e.to_string()))
            }
        };
        let mut current: Vec<_> = mutable.iter().map(|&i| &docs[i].2).collect();
        let mut steps = steps.into_iter().zip(&snapshots).peekable();
        let (query, items) = loop {
            let (step, slot) = steps.next().unwrap();
            let source = if let Some(file) = step.attr("file") {
                read(self.dir, file, self.root)?
            } else if step.children.is_empty() {
                step.text.clone()
            } else {
                return Err(skip("nested test variants"));
            };
            let query = match sc.compile(self.lang, source.trim_start_matches('\u{feff}')) {
                Ok(q) => q,
                Err(e) => return handle(e, "REJECTED"),
            };
            // Converted XQUTS steps can omit the update flag on an updating
            // call or include it on a simple readback. Trust the linked class
            // only within the dedicated update profile.
            if !self.updates || query.expression_class() != ExpressionClass::Updating {
                let items = match query.evaluate(&ctx) {
                    Ok(v) => v,
                    Err(e) => return handle(e, "FAIL"),
                };
                if steps.peek().is_none() {
                    break (query, items);
                }
                // Evaluate intermediate values for errors, then discard them.
                // A private copy must never replace a mutable source.
                continue;
            }
            let batch = match query.apply_updates_with_puts(&current, &ctx) {
                Err(yax_db::query::update::UpdateError::Query(e)) => return handle(e, "FAIL"),
                Err(e) => return Err(("FAIL", e.to_string())),
                Ok(batch) => batch,
            };
            let mut outputs = Vec::new();
            for put in batch.puts {
                let doc = Document::from_reader(put.bytes.as_slice())
                    .map_err(|_| skip("non-XML put output"))?;
                outputs.push((put.uri, doc));
            }
            let stage = slot.get_or_init(|| Stage {
                documents: batch.documents,
                outputs,
            });
            for (uri, doc) in &stage.outputs {
                ctx.bind_document(uri, doc);
            }
            if steps.peek().is_none() {
                break (query, vec![]);
            }
            // Rebind only after every candidate has passed validation.
            let replacements = &stage.documents;
            for ((base, &index), replacement) in current.iter_mut().zip(&mutable).zip(replacements)
            {
                let Some(doc) = replacement else {
                    continue;
                };
                *base = doc;
                let (role, uri, ..) = &docs[index];
                bind_source(
                    &mut ctx,
                    &sc,
                    role,
                    uri,
                    Node::stored(doc, 0).unwrap(),
                    implicit_focus,
                )?;
            }
        };
        // Bind the original XDM sequence once, only for cases with XPath assertions.
        // Assertion errors cannot satisfy an expected error on the query itself.
        let output = assertions::needs_output(result).then(|| {
            query
                .serialize_result(&items, &ctx)
                .map_err(|e| e.code_name().to_string())
        });
        let mut bound = false;
        let mut evaluate = |source: &str| {
            if !bound {
                if let [item @ Item::Node(_)] = items.as_slice() {
                    ctx.set_focus(item.clone(), 1, 1).unwrap();
                }
                ctx.bind(
                    QName {
                        uri: String::new(),
                        local: "result".into(),
                    },
                    items.clone(),
                );
                bound = true;
            }
            sc.compile(Language::XPath, source)
                .and_then(|q| q.evaluate(&ctx))
                .map_err(|e| skip(format!("unverified assert: {e}")))
        };
        if !assertions::check(
            &sc,
            output
                .as_ref()
                .map(|r| r.as_ref().map(String::as_str).map_err(String::as_str)),
            result,
            &items,
            &|file| read_bytes(self.dir, file, self.root),
            &mut evaluate,
        )? {
            if let Some(output) = output {
                return Err((
                    "FAIL",
                    format!(
                        "serialized: {:?}",
                        output.map(|v| v.chars().take(350).collect::<String>())
                    ),
                ));
            }
            // Only the final assertion mismatch can match a correction. Query
            // errors, skipped fixtures and panics retain their original status.
            let known = correction
                .is_some_and(|s| assertions::normalize(&assertions::string_value(&items)) == s);
            let sample: Vec<_> = items
                .iter()
                .take(3)
                .map(|i| i.string_value().chars().take(80).collect::<String>())
                .collect();
            return Err((
                if known { "KNOWN_DEFECT" } else { "FAIL" },
                format!(
                    "{}: got {} items {sample:?}",
                    result.children[0].name,
                    items.len()
                ),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn literal_node_expectations_preserve_kind_and_content() {
        for (query, expected, pass) in [
            ("<x/>, text {'abc'}", "element #x {}, text {'abc'}", true),
            ("<x>abc</x>", "element #x {}", false),
            ("<x xmlns='urn:x'/>", "element #x {}", false),
            ("'abc'", "text {'abc'}", false),
        ] {
            let case = format!(
                "<test><![CDATA[{query}]]></test><result><assert-deep-eq>{expected}</assert-deep-eq></result>"
            );
            let result = run_case(Path::new("."), &case, true);
            if pass {
                result.unwrap()
            } else {
                assert_eq!(result.unwrap_err().0, "FAIL")
            }
        }
    }

    #[test]
    fn corrections_require_the_full_result_and_cannot_mask_errors() {
        let catalog = catalog::parse("<catalog/>").unwrap();
        let set = Set {
            catalog: &catalog,
            set: &catalog,
            filename: "set.xml",
            dir: Path::new("."),
            root: Path::new("."),
            lang: Language::XPath,
            scan: false,
            updates: false,
        };
        let check = |query: &str| {
            let case=catalog::parse(&format!(r#"<test-case><test>{query}</test><result>
                <assert-string-value normalize-space="true">a old z</assert-string-value></result></test-case>"#)).unwrap();
            set.run(&case, Some("a new z"))
        };
        assert_eq!(check("'a','new','z'").unwrap_err().0, "KNOWN_DEFECT");
        assert_eq!(check("'a','new','wrong'").unwrap_err().0, "FAIL");
        assert_eq!(check("1 div 0").unwrap_err().0, "FAIL");
        assert!(check("'a old z'").is_ok());
    }

    fn outcome(case: &str) -> Check<()> {
        outcome_in(Path::new("."), case)
    }
    fn outcome_in(root: &Path, case: &str) -> Check<()> {
        run_case(root, case, false)
    }
    fn run_case(root: &Path, case: &str, updates: bool) -> Check<()> {
        let catalog = catalog::parse("<catalog/>").unwrap();
        let case = catalog::parse(&format!("<test-case>{case}</test-case>")).unwrap();
        Set {
            catalog: &catalog,
            set: &catalog,
            dir: root,
            filename: "test-set.xml",
            root,
            lang: if updates {
                Language::XQuery
            } else {
                Language::XPath
            },
            scan: false,
            updates,
        }
        .run(&case, None)
    }
    #[test]
    fn xml_document_resolver_decodes_declared_latin1() {
        let dir = std::env::temp_dir().join(format!("yax-qt-latin1-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        fs::write(
            root.join("latin.xml"),
            b"<?xml version='1.0' encoding='iso-8859-1'?><r>caf\xe9</r>",
        )
        .unwrap();
        outcome_in(&root,"<test>string(doc('latin.xml')/r)</test><result><assert-string-value>café</assert-string-value></result>").unwrap();
        let wide: Vec<_> = "\u{feff}<r>café</r>"
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();
        fs::write(root.join("wide.xml"), wide).unwrap();
        outcome_in(&root,r#"<environment><source role="." file="wide.xml"/></environment><test>/r</test><result><assert-xml file="latin.xml"/></result>"#).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn unused_malformed_resources_do_not_block_text_queries() {
        let dir = std::env::temp_dir().join(format!("yax-qt-text-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        fs::write(root.join("bad.txt"), [0xff]).unwrap();
        fs::write(root.join("latin.txt"), [0xe9]).unwrap();
        outcome_in(
            &root,
            r#"<environment>
                <resource file="bad.txt" uri="urn:bad" encoding="utf-8"/>
                <resource file="latin.txt" uri="urn:latin" encoding="iso-8859-1"/>
            </environment>
            <test>unparsed-text('urn:latin')</test>
            <result><assert-string-value>é</assert-string-value></result>"#,
        )
        .unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn json_resources_decode_paths_once_and_report_bad_utf8() {
        let dir = std::env::temp_dir().join(format!("yax-qt-json-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        fs::write(root.join("bad#.json"), b"[]#").unwrap();
        fs::write(root.join("bad%23.json"), [0xed, 0xa0, 0x80]).unwrap();
        for (query, code) in [
            ("json-doc('bad%23.json')", "FOJS0001"),
            ("json-doc('bad%2523.json')", "FOUT1200"),
            ("json-doc('bad#.json')", "FOUT1170"),
            ("unparsed-text('bad%2523.json','utf-8')", "FOUT1190"),
            ("unparsed-text('bad%2523.json')", "FOUT1200"),
        ] {
            outcome_in(
                &root,
                &format!(r#"<test>{query}</test><result><error code="{code}"/></result>"#),
            )
            .unwrap_or_else(|e| panic!("{query}: {e:?}"));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn context_item_select_binds_one_typed_item() {
        outcome(
            r#"<environment><context-item select="['blue', 'green']"/></environment>
            <test>.(2)</test><result><assert-eq>'green'</assert-eq></result>"#,
        )
        .unwrap();
        assert_eq!(
            outcome(
                r#"<environment><context-item select="1, 2"/></environment>
            <test>.</test><result><assert-count>2</assert-count></result>"#
            )
            .unwrap_err()
            .0,
            "SKIP"
        );
    }
    #[test]
    fn inline_query_base_includes_the_catalog_filename() {
        outcome("<test>static-base-uri()</test><result><assert-string-value>https://suite.invalid/test-set.xml</assert-string-value></result>").unwrap();
    }
    #[test]
    fn undefined_static_base_uri_clears_the_catalog_default() {
        for uri in ["#UNDEFINED", "UNDEFINED"] {
            outcome(&format!(
                r#"<environment><static-base-uri uri="{uri}"/></environment>
                <test>static-base-uri()</test><result><assert-empty/></result>"#
            ))
            .unwrap();
        }
    }
    #[test]
    fn decimal_formats_use_catalog_and_query_namespaces_independently() {
        outcome(
            r#"<environment xmlns:x="urn:money">
            <decimal-format name="x:m" decimal-separator="," grouping-separator="."/>
            <decimal-format minus-sign="!"/>
            <namespace prefix="x" uri="urn:other"/>
            <namespace prefix="d" uri="urn:money"/>
        </environment>
        <test>format-number(1234.5,'#.##0,00','d:m'),format-number(-1,'0')</test>
        <result><assert-string-value>1.234,50 !1</assert-string-value></result>"#,
        )
        .unwrap();
    }

    #[test]
    fn atomic_environment_parameter_and_base_uri() {
        outcome(r#"<environment><param name="d" as="xs:date" select="xs:date('2024-03-09')"/><static-base-uri uri="https://example.org/a/b"/></environment>
            <test>resolve-uri('../' || format-date($d,'[Y]'))</test>
            <result><assert-string-value>https://example.org/2024</assert-string-value></result>"#).unwrap();
    }

    #[test]
    fn typed_assertions_and_compounds() {
        outcome("<test>(1,2)</test><result><all-of><assert-type>xs:integer+</assert-type><assert-deep-eq>(1,2)</assert-deep-eq><assert-count>2</assert-count></all-of></result>").unwrap();
        outcome("<test>2</test><result><any-of><error code='X'/><assert-eq>2</assert-eq></any-of></result>").unwrap();
        assert_eq!(
            outcome("<test>'1'</test><result><assert-eq>1</assert-eq></result>")
                .unwrap_err()
                .0,
            "FAIL"
        );
    }
    #[test]
    fn collection_assertions_check_member_boundaries_and_multiplicity() {
        outcome("<test>map{'a': [(), (1,2)], 'b,c': 'x''y'}</test><result><assert-deep-eq>map{'b,c':'x''y','a':[(),(1,2)]}</assert-deep-eq></result>").unwrap();
        outcome("<test>(xs:float('1.01'),2)</test><result><assert-permutation>2,1.01</assert-permutation></result>").unwrap();
        outcome("<test>map{'x':(1,2),'y':1}?*</test><result><assert-permutation>2,1,1</assert-permutation></result>").unwrap();
        for (expr, expected, status) in [
            ("[(),1]", "<assert-deep-eq>[1,()]</assert-deep-eq>", "FAIL"),
            ("[(1,2)]", "<assert-deep-eq>[1,2]</assert-deep-eq>", "FAIL"),
            (
                "map{'x':()}",
                "<assert-deep-eq>map{'y':()}</assert-deep-eq>",
                "FAIL",
            ),
            (
                "(1,1,2)",
                "<assert-permutation>2,2,1</assert-permutation>",
                "FAIL",
            ),
            (
                "[1,2]",
                "<assert-permutation>[2,1]</assert-permutation>",
                "FAIL",
            ),
            (
                "[2,1]",
                "<assert-deep-eq>array{1 to 2}</assert-deep-eq>",
                "FAIL",
            ),
        ] {
            assert_eq!(
                outcome(&format!("<test>{expr}</test><result>{expected}</result>"))
                    .unwrap_err()
                    .0,
                status
            );
        }
    }

    #[test]
    fn xpath_assertions_bind_typed_results_and_apply_ebv() {
        outcome("<test>map{'a':[1,2]}</test><result><all-of><assert>$result?a?2 eq 2</assert><not><assert>$result?missing</assert></not><assert>array:size($result?a)</assert></all-of></result>").unwrap();
        outcome("<test>()</test><result><assert>empty($result)</assert></result>").unwrap();
        outcome("<test>1 to 3</test><result><assert-deep-eq>1 to 3</assert-deep-eq></result>")
            .unwrap();
        outcome("<test>1 to 3</test><result><assert>sum($result) eq 6</assert></result>").unwrap();
        outcome("<test>42</test><result><any-of><assert>unsupported-example()</assert><assert>$result eq 42</assert></any-of></result>").unwrap();
        assert_eq!(
            outcome("<test>[1]</test><result><assert>$result?1 eq 2</assert></result>")
                .unwrap_err()
                .0,
            "FAIL"
        );
        assert_eq!(outcome("<test>1</test><result><any-of><error code='FOAR0001'/><assert>1 div 0</assert></any-of></result>").unwrap_err().0,"SKIP");
    }
    #[test]
    fn errors_are_not_false_passes() {
        outcome("<test>1 div 0</test><result><any-of><assert-empty/><error code='FOAR0001'/></any-of></result>").unwrap();
        outcome("<test>xs:int('abc')</test><result><error code='FORG0001'/></result>").unwrap();
        for (expr, result, status) in [
            ("1 to 1000001", "<error code='*'/>", "SKIP"),
            ("1 div 0", "<error code='FOAR0002'/>", "FAIL"),
            ("1", "<error code='XPST0003'/>", "FAIL"),
            (
                "unsupported-example()",
                "<assert-string-value>A</assert-string-value>",
                "REJECTED",
            ),
            ("true()", "<assert>0</assert>", "FAIL"),
            ("true()", "<assert>unsupported-example()</assert>", "SKIP"),
            ("true()", "<assert>1 div 0</assert>", "SKIP"),
            ("true()", "<assert>(1,2)</assert>", "SKIP"),
        ] {
            assert_eq!(
                outcome(&format!("<test>{expr}</test><result>{result}</result>"))
                    .unwrap_err()
                    .0,
                status
            )
        }
    }
    #[test]
    fn environment_parameters_bind_sequences_and_expanded_names() {
        outcome(
            r#"<environment xmlns:p="urn:test">
          <namespace prefix="v" uri="urn:test"/>
          <param name="p:x" select="1 to 3" as="xs:integer+"/>
          <param name="empty" select="()"/>
          <param name="n" select="sum($v:x)" as="xs:integer"/>
          <context-item select="$n"/>
        </environment><test>empty($empty) and . eq 6</test><result><assert-true/></result>"#,
        )
        .unwrap();
        for param in [
            r#"select="'bad'" as="xs:integer""#,
            r#"select="1 div 0""#,
            r#"source="missing""#,
        ] {
            let case = format!(
                r#"<environment><param name="x" {param}/></environment>
                <test>$x</test><result><error code="*"/></result>"#
            );
            assert_eq!(outcome(&case).unwrap_err().0, "SKIP");
        }
    }

    #[test]
    fn expression_expectations_compare_typed_values_and_preserve_duplicates() {
        outcome(r#"<test>'ab'</test><result><assert-eq>concat('a','b')</assert-eq></result>"#)
            .unwrap();
        outcome(
            r#"<test>[1,2]</test><result><assert-deep-eq>array{1 to 2}</assert-deep-eq></result>"#,
        )
        .unwrap();
        outcome(r#"<test>(xs:QName('true'), true(), 'true', xs:float('NaN'))</test>
          <result><assert-permutation>true(), 'true', xs:double('NaN'), xs:QName('true')</assert-permutation></result>"#).unwrap();
        for (tag, expected, status) in [
            ("assert-permutation", "1,1,xs:integer(2)", "FAIL"),
            ("assert-deep-eq", "reverse(1 to 3)", "FAIL"),
            ("assert-deep-eq", "1 div 0", "SKIP"),
        ] {
            let case = format!(
                "<test>1 to 3</test><result><any-of><error code='*'/><{tag}>{expected}</{tag}></any-of></result>"
            );
            assert_eq!(outcome(&case).unwrap_err().0, status);
        }
    }

    #[test]
    fn syntax_and_name_errors_have_specific_codes() {
        for (expr, code) in [
            ("item()", "XPST0003"),
            ("schema-element(*)", "XPST0003"),
            ("schema-attribute(missing)", "XPST0008"),
            ("document-node(schema-element(p:x))", "XPST0081"),
            ("missing-function()", "XPST0017"),
            ("1 2", "XPST0003"),
        ] {
            outcome(&format!(
                "<test>{expr}</test><result><error code='{code}'/></result>"
            ))
            .unwrap();
        }
    }
    #[test]
    fn collection_queries_keep_non_document_items_and_uris() {
        outcome(r#"<environment><collection uri="">
            <query uri="urn:a">1 to 2</query><query>map{'n':3}</query>
            </collection></environment>
            <test>(collection()[1], collection()[2], collection()[3]?n, string(uri-collection()))</test>
            <result><assert-deep-eq>1,2,3,'urn:a'</assert-deep-eq></result>"#).unwrap();
    }

    #[test]
    fn update_enabled_steps_evaluate_values_and_propagate_errors_without_a_source() {
        for case in [
            r#"<test update="true">copy $c := &lt;x/&gt; modify rename node $c as 'y' return name($c)</test>
               <result><assert-string-value>y</assert-string-value></result>"#,
            r#"<test update="true">()</test><result><assert-empty/></result>"#,
            r#"<test>insert node &lt;b/&gt; into &lt;a/&gt;</test><result><assert-empty/></result>"#,
            r#"<test update="true">insert node attribute x {2} into &lt;a x='1'/&gt;</test>
               <result><error code="XUDY0021"/></result>"#,
            r#"<test update="true">delete node &lt;x/&gt;</test>
               <test>.</test><result><error code="XPDY0002"/></result>"#,
            r#"<test update="true">copy $c := () modify () return $c</test>
               <test>42</test><result><error code="XUTY0013"/></result>"#,
            r#"<test update="true">error()</test>
               <test>42</test><result><error code="FOER0000"/></result>"#,
        ] {
            run_case(Path::new("."), case, true).unwrap_or_else(|err| panic!("{case}: {err:?}"));
        }
    }

    #[test]
    fn multi_document_steps_rebind_focus_variables_and_uris() {
        let dir = std::env::temp_dir().join(format!("yax-qt-multi-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        fs::write(root.join("left.xml"), "<a><x/></a>").unwrap();
        fs::write(
            root.join("right.xml"),
            b"<?xml version='1.0' encoding='ISO-8859-1'?><b>\xe9</b>",
        )
        .unwrap();
        let case = r#"<environment>
            <source role="$b" file="right.xml" mutable="true"/>
            <source role="." file="left.xml" mutable="true"/>
            </environment>
            <test update="true">rename node /a/x as 'y', insert node /a/x into $b/b</test>
            <test update="true">insert node doc('right.xml')/b/x into /a</test>
            <test>. is doc('left.xml') and $b is doc('right.xml') and exists(/a/y) and exists(/a/x) and string($b/b) = 'é'</test>
            <result><assert-true/></result>"#;
        run_case(&root, case, true).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("left.xml")).unwrap(),
            "<a><x/></a>"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn update_steps_rebind_the_document_and_check_errors() {
        let dir = std::env::temp_dir().join(format!("yax-qt-upd-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let xml = r#"<?xml version="1.0" encoding="ISO-8859-1"?><r><x/></r>"#;
        fs::write(root.join("doc.xml"), xml).unwrap();
        let env = r#"<dependency type="spec" value="XQUF10+"/><dependency type="feature" value="XQUpdate"/><environment><source role="$doc" mutable="true" file="doc.xml"/></environment>"#;
        let noop = r#"<test>declare updating function local:noop() { () }; local:noop()</test>
            <result><assert-empty/></result>"#;
        run_case(&root, &format!("{env}{noop}"), true).unwrap();
        let steps = r#"<test update="true">rename node $doc/r/x as 'a'</test>
            <test update="true">.</test>
            <test update="true">copy $c := $doc modify delete node $c/r/a return $c</test>
            <test update="true">rename node /r/a as 'b'</test>
            <test>exists($doc/r/b) and . is $doc and doc('doc.xml') is $doc</test>
            <result><assert-true/></result>"#;
        run_case(&root, &format!("{env}{steps}"), true).unwrap();
        let err = r#"<test update="true">rename node /r/x as 'a', rename node /r/x as 'b'</test><result><error code="XUDY0015"/></result>"#;
        run_case(&root, &format!("{env}{err}"), true).unwrap();
        assert_eq!(
            run_case(
                &root,
                &format!("{env}{err}").replace("XUDY0015", "XUDY0017"),
                true
            )
            .unwrap_err()
            .0,
            "FAIL"
        );
        assert_eq!(fs::read_to_string(root.join("doc.xml")).unwrap(), xml);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn schema_bindings_share_types_across_focus_params_and_collections() {
        let dir = std::env::temp_dir().join(format!("yax-qt-schema-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        fs::write(root.join("qty.xsd"),r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:test" targetNamespace="urn:test">
          <xs:simpleType name="Quantity"><xs:restriction base="xs:positiveInteger"/></xs:simpleType>
          <xs:element name="qty" type="t:Quantity"/>
        </xs:schema>"#).unwrap();
        fs::write(root.join("qty.xml"), "<qty xmlns='urn:test'>003</qty>").unwrap();
        fs::write(root.join("bad.xml"), "<qty xmlns='urn:test'>0</qty>").unwrap();
        fs::write(
            root.join("other.xml"),
            "<other><qty xmlns='urn:test'>5</qty></other>",
        )
        .unwrap();
        let env = r#"<dependency type="feature" value="schemaImport"/>
          <dependency type="feature" value="schemaValidation"/>
          <environment>
            <source role="." file="qty.xml" uri="focus.xml" validation="strict"/>
            <source role="$doc" file="qty.xml" uri="var.xml" validation="strict"/>
            <collection uri="items"><source file="qty.xml" uri="in-collection.xml" validation="strict"/></collection>
            <schema uri="urn:test" file="qty.xsd"/>
            <namespace prefix="t" uri="urn:test"/>
            <param name="p" select="data($doc/*)" as="t:Quantity"/>
          </environment>"#;
        let test = r#"<test>. is doc('focus.xml') and $doc is doc('var.xml') and
            collection('items') is doc('in-collection.xml') and
            data(doc('focus.xml')/*) instance of t:Quantity and
            data(collection('items')/*) instance of t:Quantity and $p eq 3</test>
            <result><assert-true/></result>"#;
        outcome_in(&root, &format!("{env}{test}")).unwrap();
        outcome_in(
            &root,
            &format!(
                "{env}<test>data(/*)</test><result><assert-type>t:Quantity</assert-type></result>"
            ),
        )
        .unwrap();
        run_case(&root,&format!("{env}<test>import schema namespace q='urn:test'; validate {{ &lt;q:qty>2&lt;/q:qty> }}</test><result><assert-type>schema-element(t:qty)</assert-type></result>"),true).unwrap();
        let one = |mode: &str, file: &str, expr: &str| {
            outcome_in(
                &root,
                &format!(
                    r#"<environment>
            <schema file="qty.xsd" uri="urn:test"/><source role="." validation="{mode}" file="{file}"/>
            </environment><test>{expr}</test><result><assert-true/></result>"#
                ),
            )
        };
        one("skip", "bad.xml", "data(/*) instance of xs:untypedAtomic").unwrap();
        one("lax", "other.xml", "data(/*/*) instance of xs:integer").unwrap();
        for (mode, file) in [
            ("strict", "bad.xml"),
            ("strict", "other.xml"),
            ("lax", "bad.xml"),
        ] {
            let (status, detail) = one(mode, file, "true()").unwrap_err();
            assert_eq!(status, "SKIP");
            assert!(detail.contains("source validation"), "{detail}");
        }
        // Resolve dependencies relative to the environment schema, independent
        // of the query's static base. A listed dependency is compiled only once.
        fs::create_dir(root.join("schemas")).unwrap();
        fs::write(
            root.join("schemas/main.xsd"),
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:test">
          <xs:include schemaLocation="../qty.xsd"/>
        </xs:schema>"#,
        )
        .unwrap();
        let composed = env
            .replace(
                "<environment>",
                r#"<environment><static-base-uri uri="https://elsewhere.invalid/q"/>"#,
            )
            .replace("qty.xsd", "schemas/main.xsd");
        outcome_in(&root, &format!("{composed}{test}")).unwrap();
        let listed = composed.replace(
            "</environment>",
            r#"<schema file="qty.xsd"/></environment>"#,
        );
        outcome_in(&root, &format!("{listed}{test}")).unwrap();
        let mismatch = env.replace("uri=\"urn:test\" file", "uri=\"urn:wrong\" file");
        let err = outcome_in(&root, &format!("{mismatch}{test}")).unwrap_err();
        assert!(err.1.contains("namespace mismatch"), "{err:?}");
        fs::remove_dir_all(dir).unwrap();
    }
}
