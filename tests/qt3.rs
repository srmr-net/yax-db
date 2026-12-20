//! Small QT3 test-set adapter. Only inline, context-free cases are eligible.
use std::collections::BTreeMap;
use yax_db::{
    Document, NodeKind,
    query::{Atomic, DynamicContext, Item, Node, Query},
};

const NS: &str = "http://www.w3.org/2010/09/qt-fots-catalog";

fn children(doc: &Document, parent: usize) -> impl Iterator<Item = usize> + '_ {
    std::iter::successors(doc.table().first_child(parent), |&p| {
        doc.table().next_sibling(p)
    })
    .filter(|&p| matches!(doc.table().records()[p].kind(), NodeKind::Element(_)))
}

fn name(doc: &Document, p: usize) -> &str {
    doc.name(p).filter(|n| n.uri == NS).map_or("", |n| n.local)
}

fn attr<'a>(doc: &'a Document, p: usize, key: &str) -> Option<&'a str> {
    doc.table()
        .attributes(p)?
        .find(|&i| {
            doc.name(i)
                .is_some_and(|n| n.local == key && n.uri.is_empty())
        })
        .and_then(|i| doc.value(i))
}

fn run_case(doc: &Document, case: usize, language: &str) -> Result<(), &'static str> {
    let mut test = None;
    let mut result = None;
    for child in children(doc, case) {
        match name(doc, child) {
            "test" => test = Some(child),
            "result" => result = Some(child),
            "environment" => return Err("environment"),
            "dependency" => return Err("case dependency"),
            _ => {}
        }
    }
    let test = test.expect("missing test");
    if attr(doc, test, "file").is_some() {
        return Err("external query");
    }
    let assertions: Vec<_> = children(doc, result.expect("missing result")).collect();
    let [assertion] = assertions.as_slice() else {
        return Err("multiple assertions");
    };
    let kind = name(doc, *assertion);
    if !matches!(
        kind,
        "assert-true" | "assert-false" | "assert-empty" | "assert-count" | "assert-string-value"
    ) || attr(doc, *assertion, "normalize-space").is_some()
    {
        return Err("unsupported assertion");
    }
    let value = |p| Node::stored(doc, p).unwrap().string_value();
    let source = value(test);
    let expected = value(*assertion);
    let query = match language {
        "xpath" => Query::xpath(&source),
        "xquery" => Query::xquery(&source),
        _ => panic!("QT3_LANGUAGE must be xpath or xquery"),
    };
    let result = query
        .unwrap_or_else(|e| panic!("{source}: {e}"))
        .evaluate(&DynamicContext::default())
        .unwrap_or_else(|e| panic!("{source}: {e}"));
    match kind {
        "assert-true" | "assert-false" => assert_eq!(
            result,
            [Item::Atomic(Atomic::Boolean(kind == "assert-true"))],
            "{source}"
        ),
        "assert-empty" => assert!(result.is_empty(), "{source}"),
        "assert-count" => assert_eq!(
            result.len(),
            expected.trim().parse::<usize>().unwrap(),
            "{source}"
        ),
        "assert-string-value" => assert_eq!(
            result
                .iter()
                .map(Item::string_value)
                .collect::<Vec<_>>()
                .join(" "),
            expected,
            "{source}"
        ),
        _ => unreachable!(),
    }
    Ok(())
}

fn run(xml: &str, language: &str, selected: &[&str]) -> (usize, usize) {
    let doc = Document::from_xml(xml).unwrap();
    let root = children(&doc, 0).next().unwrap();
    assert_eq!(name(&doc, root), "test-set");
    let dependent = children(&doc, root).any(|p| name(&doc, p) == "dependency");
    let mut passed = 0;
    let mut skipped = BTreeMap::new();
    for case in children(&doc, root).filter(|&p| name(&doc, p) == "test-case") {
        let id = attr(&doc, case, "name").unwrap();
        if !selected.is_empty() && !selected.contains(&id) {
            continue;
        }
        eprintln!("{language} {id}");
        let outcome = if dependent {
            Err("set dependency")
        } else {
            run_case(&doc, case, language)
        };
        match outcome {
            Ok(()) => passed += 1,
            Err(reason) => {
                eprintln!("skipped {id}: {reason}");
                *skipped.entry(reason).or_insert(0usize) += 1;
            }
        }
    }
    eprintln!("{passed} passed, skips by reason: {skipped:?}");
    (passed, skipped.values().sum())
}

#[test]
fn adapter_counts_results_and_skips() {
    let fixture = r#"<test-set xmlns="http://www.w3.org/2010/09/qt-fots-catalog">
    <test-case name="count"><test>(1,2,3)</test><result><assert-count>3</assert-count></result></test-case>
    <test-case name="bool"><test>empty(())</test><result><assert-true/></result></test-case>
    <test-case name="empty"><test>()</test><result><assert-empty/></result></test-case>
    <test-case name="string"><test>('a','b')</test><result><assert-string-value>a b</assert-string-value></result></test-case>
    <test-case name="skip"><test>1</test><result><assert-type>xs:integer</assert-type></result></test-case>
    </test-set>"#;
    assert_eq!(run(fixture, "xpath", &[]), (4, 1));
    assert_eq!(run(fixture, "xquery", &["bool"]), (1, 0));
}

#[test]
#[ignore = "requires QT3_SET pointing to an external W3C QT3 test-set XML file"]
fn external_set() {
    let xml = std::fs::read_to_string(std::env::var("QT3_SET").unwrap()).unwrap();
    let language = std::env::var("QT3_LANGUAGE").unwrap_or_else(|_| "xpath".into());
    let names = std::env::var("QT3_CASES").unwrap_or_default();
    let selected: Vec<_> = names.split_whitespace().collect();
    let (passed, skipped) = run(&xml, &language, &selected);
    assert!(passed > 0, "no eligible cases executed");
    if !selected.is_empty() {
        assert_eq!(
            passed + skipped,
            selected.len(),
            "unknown or duplicate case name"
        )
    }
}
