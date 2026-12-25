use std::io::BufReader;
use yax_db::{Document, NodeKind, Value, ValueKind};

const XML: &str = r#"<books><book id="7">Rust</book></books>"#;

#[test]
fn books_import() {
    let doc = Document::from_xml(XML).unwrap();
    let t = doc.table();
    assert_eq!(t.records().len(), 5);
    assert_eq!(doc.name(1).unwrap().local, "books");
    assert_eq!(doc.name(2).unwrap().local, "book");
    assert_eq!(doc.name(3).unwrap().local, "id");
    assert_eq!(doc.value(3), Some("7"));
    assert_eq!(doc.value(4), Some("Rust"));
    assert_eq!(t.first_child(2), Some(4));
    assert_eq!(t.records()[2].subtree_size(), 3);
}

#[test]
fn query_reference_document() {
    let doc = Document::from_xml(XML).unwrap();
    assert_eq!(doc.query("string(/books/book/text())").unwrap(), ["Rust"]);
}

#[test]
fn mixed_content_across_small_reads() {
    let xml = "<?xml version='1.0' encoding='UTF-8'?>\n<?style test?>\n<r a='x&amp;y&#10;z'> café &amp;<![CDATA[ <x>]]>&#x1F600;!<e/> \r\n<!--hi-->z</r>\n";
    let doc = Document::from_reader(BufReader::with_capacity(2, xml.as_bytes())).unwrap();
    let records = doc.table().records();
    assert_eq!(doc.name(1).unwrap().local, "style");
    assert_eq!(doc.value(1), Some("test"));
    assert_eq!(doc.value(3), Some("x&y\nz"));
    assert_eq!(doc.value(4), Some(" café & <x>😀!"));
    assert!(matches!(records[4].value(), Some(Value::External { .. })));
    assert_eq!(doc.name(5).unwrap().local, "e");
    assert_eq!(doc.value(6), Some(" \n"));
    assert_eq!(records[7].kind(), NodeKind::Value(ValueKind::Comment));
    assert_eq!(doc.value(8), Some("z"));
    assert_eq!(records.len(), 9);
}

#[test]
fn namespace_scopes() {
    let xml = r#"<r xmlns="urn:r" xmlns:p="urn:a&amp;b" x="1" p:x="2"><p:e xmlns:p="urn:c"/><p:e/><e xmlns=""/></r>"#;
    let doc = Document::from_xml(xml).unwrap();
    assert_eq!(doc.name(1).unwrap().uri, "urn:r");
    assert_eq!(doc.name(2).unwrap().uri, "");
    assert_eq!(doc.name(3).unwrap().uri, "urn:a&b");
    assert_eq!(doc.name(3).unwrap().prefix, "p");
    assert_eq!(doc.name(4).unwrap().uri, "urn:c");
    assert_eq!(doc.name(5).unwrap().uri, "urn:a&b");
    assert_eq!(doc.name(6).unwrap().uri, "");
}

#[test]
fn reject_invalid_or_unsupported_input() {
    for xml in [
        "",
        "<a>",
        "<a></b>",
        "<a/><b/>",
        "outside<a/>",
        "<r/>tail",
        "<1/>",
        "<:a/>",
        "<a:b/>",
        "<a b:x='x'/>",
        "<r a='1' a='2'/>",
        "<r xmlns:p='u' xmlns:q='u' p:x='1' q:x='2'/>",
        "<!DOCTYPE r SYSTEM 'file:///missing'><r/>",
        "<r>&unknown;</r>",
        "<r>&#1;</r>",
        "<r a='&unknown;'/>",
        "<r><!--bad--comment--></r>",
        "<r><![CDATA[x</r>",
        "<?xml version='1.0' encoding='ISO-8859-1'?><r/>",
        "<r><?xml version='1.0'?></r>",
    ] {
        assert!(Document::from_xml(xml).is_err(), "{xml}");
    }
    let deep = format!("{}{}", "<a>".repeat(1025), "</a>".repeat(1025));
    assert!(Document::from_xml(&deep).is_err());
}

#[test]
fn ascii_declaration_allows_character_references_but_rejects_literal_non_ascii() {
    let decl = "<?xml version='1.0' encoding='US-ASCII'?>";
    let doc = Document::from_xml(&format!("{decl}<r>&#233;</r>")).unwrap();
    assert_eq!(doc.value(2), Some("é"));
    for xml in ["<r>é</r>", "<r name='é'/>", "<é/>", "<r><![CDATA[é]]></r>"] {
        assert!(Document::from_xml(&format!("{decl}{xml}")).is_err());
    }
}

#[test]
fn imported_xml_ids_use_collapsed_xml_whitespace() {
    let doc = Document::from_xml(
        r#"<r xmlns:p="urn:test"><e xml:id="  &#x9;idABC&#xA; " id="  plain " p:id=" other "/></r>"#,
    ).unwrap();
    assert_eq!(
        doc.query("id('idABC')/@xml:id/string()").unwrap(),
        ["idABC"]
    );
    assert_eq!(doc.query("/r/e/@id/string()").unwrap(), ["  plain "]);
    assert_eq!(
        doc.query("/r/e/@Q{urn:test}id/string()").unwrap(),
        [" other "]
    );
    let doc = Document::from_xml(r#"<e xml:id=" a  &#13; b "/>"#).unwrap();
    assert_eq!(doc.value(2), Some("a b"));
    assert!(doc.query("id('a')").unwrap().is_empty());
}
