#[path = "support/xee.rs"]
mod xee;
use yax_db::{
    Document,
    NameKind::{Attribute, Element},
};

#[test]
fn lookups_match_scan_by_kind_uri_and_local_name() {
    let doc = Document::from_xml(r#"<r xmlns:a="urn:x" xmlns:b="urn:x"><a:x b:x="1" x="2"><b:x/></a:x><x/><x xmlns="urn:y"/><?x data?></r>"#).unwrap();
    let index = doc.name_index();
    for (kind, uri, local, expected) in [
        (Element, "urn:x", "x", vec![2, 5]),
        (Attribute, "urn:x", "x", vec![3]),
        (Attribute, "", "x", vec![4]),
        (Element, "", "x", vec![6]),
        (Element, "urn:y", "x", vec![7]),
        (Attribute, "urn:y", "x", vec![]),
        (Element, "urn:missing", "x", vec![]),
        (Element, "", "missing", vec![]),
        (Attribute, "", "r", vec![]),
    ] {
        let positions = index.lookup(kind, uri, local);
        assert_eq!(positions.len(), expected.len());
        assert!(positions.eq(expected.iter().copied()));
        assert!(doc.scan_name(kind, uri, local).eq(expected));
    }
}

#[test]
fn exact_attribute_values_match_in_document_order() {
    let doc = Document::from_xml(
        r#"<r xmlns:p="urn:a" xmlns:q="urn:a">
        <a p:key="long external café" key=""/><a q:key="long external café" key="A"/>
        <b key="a" p:key="long external café"/><a key="A"/>
    </r>"#,
    )
    .unwrap();
    let index = doc.name_index();
    for (uri, local, value, count) in [
        ("urn:a", "key", "long external café", 3),
        ("", "key", "long external café", 0),
        ("", "key", "", 1),
        ("", "key", "A", 2),
        ("", "key", "a", 1),
        ("", "key", " A", 0),
        ("", "unknown", "A", 0),
        ("urn:a", "key", "missing", 0),
    ] {
        let expected = doc
            .scan_name(Attribute, uri, local)
            .filter(|&p| doc.value(p) == Some(value));
        let hits = index.lookup_attribute_value(uri, local, value);
        assert_eq!(hits.len(), count);
        assert!(hits.eq(expected));
    }
}

#[test]
fn indexed_predicates_respect_parent_names_and_nested_contexts() {
    let doc = Document::from_xml(r#"<r xmlns:p="urn:a"><a id="0" p:k="x"><a id="1" p:k="x"/><b id="2" p:k="x"/></a><a id="3" p:k=""/><a id="4" p:k="long external café"/></r>"#).unwrap();
    let mut session = doc.queries();
    let mut xee = xee::Reference::new(&doc);
    let bindings = [("k", "urn:a")];
    for expr in [
        "//a[@k:k='x']/@id",
        "/r/a[@k:k='x']/@id",
        "//a[@k:k='x']//a[@k:k='x']/@id",
        "count(//a[@k:k=''])",
        "//a[@k:k='long external café']/@id",
        "//a[@k:k='absent']",
        "//b[@k:k='x']/@id",
    ] {
        let expected = xee.query_with_namespaces(expr, &bindings).unwrap();
        assert_eq!(
            session.query_with_namespaces(expr, &bindings).unwrap(),
            expected,
            "{expr}"
        );
        assert_eq!(
            doc.query_with_namespaces(expr, &bindings).unwrap(),
            expected,
            "{expr}"
        );
    }
}
