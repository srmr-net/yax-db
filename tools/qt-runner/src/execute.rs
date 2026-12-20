use super::*;
use yax_db::{
    Document,
    query::{DynamicContext, Item, Node, QName, StaticContext},
};

fn skip(reason: impl Into<String>) -> (&'static str, String) {
    ("SKIP", reason.into())
}

fn read(base: &Path, file: &str, root: &Path) -> Check<String> {
    let path = base
        .join(file)
        .canonicalize()
        .map_err(|_| skip(format!("missing file {file}")))?;
    if !path.starts_with(root) {
        return Err(skip("resource outside suite"));
    }
    fs::read_to_string(path).map_err(|_| skip(format!("unreadable resource {file}")))
}

pub struct Set<'a> {
    pub catalog: &'a Element,
    pub root: &'a Path,
    pub set: &'a Element,
    pub dir: &'a Path,
    pub lang: Language,
    pub scan: bool,
}

fn permits_error(result: &Element) -> bool {
    result.name == "error" || result.children.iter().any(permits_error)
}

impl Set<'_> {
    pub fn run(&self, case: &Element) -> Check<()> {
        catalog::eligible(self.set, case, self.lang)?;
        let result = case.child("result").ok_or_else(|| skip("missing result"))?;
        let test = case.child("test").ok_or_else(|| skip("missing test"))?;
        let source = if let Some(file) = test.attr("file") {
            read(self.dir, file, self.root)?
        } else if test.children.is_empty() {
            test.text.clone()
        } else {
            return Err(skip("nested test variants"));
        };
        if test.attr("update").is_some() || case.named("test").count() != 1 {
            return Err(skip("update sequence"));
        }
        let mut sc = StaticContext::default();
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

        let mut docs = Vec::new();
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
                    "namespace" => sc.namespace(entry.get("prefix"), entry.get("uri")),
                    "description" | "created" | "modified" => {}
                    "source" if matches!(entry.get("validation"), "" | "skip") => {
                        let role = entry.get("role");
                        if role != "." && !role.starts_with('$') {
                            return Err(skip("source role"));
                        }
                        let xml = read(dir, entry.get("file"), self.root)?;
                        let doc = Document::from_xml(&xml)
                            .map_err(|_| skip("unsupported source document"))?;
                        docs.push((role, doc));
                    }
                    other => return Err(skip(format!("environment {other}"))),
                }
            }
        }
        let mut ctx = DynamicContext::default();
        for (role, doc) in &docs {
            let node = Item::Node(Node::stored(doc, 0).unwrap());
            if *role == "." {
                ctx.set_focus(node, 1, 1).unwrap()
            } else if role.contains(':') {
                return Err(skip("qualified variable"));
            } else {
                ctx.bind(
                    QName {
                        uri: String::new(),
                        local: role[1..].into(),
                    },
                    vec![node],
                );
            }
        }
        ctx.use_indexes(!self.scan);
        // The native API never delegates to Xee. A parser rejection is
        // tracked separately from a wrong answer on an executable query.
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
            if assertions::matches_error(result, &e.code.to_string()) {
                Ok(())
            } else {
                Err(("FAIL", e.to_string()))
            }
        };
        let query = match sc.compile(self.lang, source.trim_start_matches('\u{feff}')) {
            Ok(q) => q,
            Err(e) => return handle(e, "REJECTED"),
        };
        let items = match query.evaluate(&ctx) {
            Ok(items) => items,
            Err(e) => return handle(e, "FAIL"),
        };
        if !assertions::check(result, &items)? {
            let sample: Vec<_> = items
                .iter()
                .take(3)
                .map(|i| i.string_value().chars().take(80).collect::<String>())
                .collect();
            return Err((
                "FAIL",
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
    fn outcome(case: &str) -> Check<()> {
        let root = Path::new(".");
        let catalog = catalog::parse("<catalog/>").unwrap();
        let case = catalog::parse(&format!("<test-case>{case}</test-case>")).unwrap();
        Set {
            catalog: &catalog,
            set: &catalog,
            dir: root,
            root,
            lang: Language::XPath,
            scan: false,
        }
        .run(&case)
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
    fn errors_are_not_false_passes() {
        outcome("<test>1 div 0</test><result><any-of><assert-empty/><error code='FOAR0001'/></any-of></result>").unwrap();
        outcome("<test>xs:int('abc')</test><result><error code='FORG0001'/></result>").unwrap();
        for (expr, result, status) in [
            ("translate('a', 'a', 'A')", "<error code='*'/>", "SKIP"),
            ("1 div 0", "<error code='FOAR0002'/>", "FAIL"),
            ("1", "<error code='XPST0003'/>", "FAIL"),
            (
                "translate('a', 'a', 'A')",
                "<assert-string-value>A</assert-string-value>",
                "REJECTED",
            ),
            ("true()", "<assert>1</assert>", "SKIP"),
        ] {
            assert_eq!(
                outcome(&format!("<test>{expr}</test><result>{result}</result>"))
                    .unwrap_err()
                    .0,
                status
            )
        }
    }
}
