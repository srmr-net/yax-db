#[path = "support/xee.rs"]
mod xee;
use xee_xpath::{Documents, Queries, Query};
use yax_db::{Document, DocumentBuilder, Name};

#[test]
fn query_imported_books() {
    let doc = Document::from_xml(r#"<books><book id="7">Rust</book></books>"#).unwrap();
    assert_eq!(doc.query("/books/book/text()").unwrap(), ["Rust"]);
}

#[test]
fn compare_with_xee_source_tree() {
    let xml = r#"<?style data?><books><!--note--><book id="7">Rust &amp; <b>XML</b>!</book><book id="8">An external value café</book><book id="9"/></books>"#;
    let mut stored = Document::from_xml(xml).unwrap().xpath().unwrap();
    let mut reference = Documents::new();
    let handle = reference.add_string_without_uri(xml).unwrap();
    let queries = Queries::default();
    for expr in [
        "/books/book/text()",
        "/books/book",
        "//@id",
        "/books/book[@id='8']/text()",
        "count(//book)",
        "/processing-instruction()",
        "//comment()",
        "//missing",
        "(/books/book[2]/@id, true(), 42)",
        "//b/parent::book/@id",
    ] {
        let q = queries
            .many(expr, |docs, item| Ok(item.string_value(docs.xot())?))
            .unwrap();
        let expected = q.execute(&mut reference, handle).unwrap();
        assert_eq!(stored.query(expr).unwrap(), expected, "{expr}");
    }
    assert!(stored.query("//*[").is_err());
    assert_eq!(stored.query("count(//book)").unwrap(), ["3"]);
}

#[test]
fn namespaces_and_unqualified_attributes() {
    let xml = r#"<r xmlns="urn:r" xmlns:p="urn:p"><p:e p:id="7" id="8"/><e xmlns="">plain</e></r>"#;
    let mut xp = Document::from_xml(xml).unwrap().xpath().unwrap();
    let bindings = [("d", "urn:r"), ("q", "urn:p")];
    assert_eq!(
        xp.query_with_namespaces("/d:r/q:e/@q:id", &bindings)
            .unwrap(),
        ["7"]
    );
    assert_eq!(
        xp.query_with_namespaces("/d:r/q:e/@id", &bindings).unwrap(),
        ["8"]
    );
    assert_eq!(
        xp.query_with_namespaces("/d:r/e", &bindings).unwrap(),
        ["plain"]
    );
    assert_eq!(
        xp.query_with_namespaces("count(/r)", &[("", "urn:r")])
            .unwrap(),
        ["1"]
    );
}

#[test]
fn no_source_xml_required() {
    let mut builder = DocumentBuilder::default();
    builder.start_element(Name::unqualified("root")).unwrap();
    builder.text("stored text with < & >").unwrap();
    builder.end_element().unwrap();
    assert_eq!(
        builder.finish().unwrap().query("/root").unwrap(),
        ["stored text with < & >"]
    );
}

#[test]
fn adjacent_builder_text_matches_xee() {
    let mut b = DocumentBuilder::default();
    b.start_element(Name::unqualified("r")).unwrap();
    b.text("one").unwrap();
    b.text("two").unwrap();
    b.end_element().unwrap();
    let doc = b.finish().unwrap();
    for expr in ["/r/text()", "count(/r/text())"] {
        assert_eq!(
            doc.query(expr).unwrap(),
            xee::Reference::new(&doc).query(expr).unwrap()
        );
    }
}
