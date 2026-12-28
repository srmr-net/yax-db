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

fn utf16(xml: &str, little: bool, bom: bool) -> Vec<u8> {
    let unit = if little {
        u16::to_le_bytes
    } else {
        u16::to_be_bytes
    };
    bom.then_some(0xfeff)
        .into_iter()
        .chain(xml.encode_utf16())
        .flat_map(unit)
        .collect()
}

#[test]
fn byte_encodings_round_trip_through_query_serialization() {
    use yax_db::query::{DynamicContext, Query};
    for enc in [
        "UTF-8",
        "UTF-16",
        "UTF-16LE",
        "UTF-16BE",
        "ISO-8859-1",
        "US-ASCII",
    ] {
        let query=Query::xquery(&format!("declare option output:encoding '{enc}'; declare option output:omit-xml-declaration 'no'; <r a='é'>café 😀 &amp; 東京</r>")).unwrap();
        let bytes = query.evaluate_bytes(&DynamicContext::default()).unwrap();
        for capacity in [1, 2, 3, 7, 8192] {
            let doc = Document::from_reader(BufReader::with_capacity(capacity, bytes.as_slice()))
                .unwrap_or_else(|e| panic!("{enc}: {e}"));
            assert_eq!(doc.value(2), Some("é"));
            assert_eq!(doc.value(3), Some("café 😀 & 東京"));
            let mut out = vec![];
            doc.write_xml(&mut out).unwrap();
            assert_eq!(
                Document::from_xml(std::str::from_utf8(&out).unwrap())
                    .unwrap()
                    .value(3),
                doc.value(3)
            );
        }
    }
}

#[test]
fn detect_bom_and_split_utf16_code_units() {
    for little in [true, false] {
        let unmarked = utf16(" \n<r>東京</r>", little, false);
        assert_eq!(
            Document::from_reader(unmarked.as_slice()).unwrap().value(2),
            Some("東京")
        );
        for text in [
            "<é xmlns='urn:東京'>😀</é>".to_owned(),
            format!("<é xmlns='urn:東京'>{}😀</é>", "x".repeat(8171)),
        ] {
            let bytes = utf16(&text, little, true);
            for window in [1, 3, 8192] {
                let doc =
                    Document::from_reader(BufReader::new(ShortReads(bytes.as_slice(), window)))
                        .unwrap();
                assert_eq!(doc.name(1).unwrap().uri, "urn:東京");
                assert_eq!(doc.name(1).unwrap().local, "é");
                assert!(doc.value(2).unwrap().ends_with('😀'));
            }
        }
    }
    let doc = Document::from_reader(&b"\xef\xbb\xbf<r>\xc3\xa9</r>"[..]).unwrap();
    assert_eq!(doc.value(2), Some("é"));
}

struct ShortReads<'a>(&'a [u8], usize);
impl std::io::Read for ShortReads<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = out.len().min(self.1);
        self.0.read(&mut out[..n])
    }
}

#[test]
fn latin1_is_not_windows_1252_and_does_not_guess_utf8() {
    let bytes=b"<?xml\nversion='1.0' encoding = 'iSo-8859-1' standalone='yes'?><\xe9 a='\x80'>\x91\xc3\xa9&#x1f600;</\xe9>";
    let doc = Document::from_reader(bytes.as_slice()).unwrap();
    assert_eq!(doc.name(1).unwrap().local, "é");
    assert_eq!(doc.value(2), Some("\u{80}"));
    assert_eq!(doc.value(3), Some("\u{91}Ã©😀"));
    let xml = yax_db::decode_xml(bytes).unwrap();
    assert!(xml.contains("encoding = 'UTF-8' standalone='yes'"));
    assert_eq!(Document::from_xml(&xml).unwrap().value(3), doc.value(3));
}

#[test]
fn reject_conflicting_and_malformed_byte_encodings() {
    let mut odd = utf16("<r/>", true, true);
    odd.push(1);
    for input in [
        odd,
        b"<r>\xe9</r>".to_vec(),
        b"<r>\xed\xa0\x80</r>".to_vec(),
        b"\xef\xbb\xbf<?xml version='1.0' encoding='ISO-8859-1'?><r/>".to_vec(),
        b"\xef\xbb\xbf\xef\xbb\xbf<r/>".to_vec(),
        b"<?xml version='1.0' encoding='UTF-16LE'?><r/>".to_vec(),
        b"<?xml version='1.0' encoding='US-ASCII'?><r>\x80</r>".to_vec(),
        b"<?xml version='1.0' encoding='Windows-1252'?><r/>".to_vec(),
        b"<?xml version='1.0' encoding='UTF-8' encoding='ISO-8859-1'?><r/>".to_vec(),
        utf16("<?xml version='1.0' encoding='UTF-8'?><r/>", true, true),
        utf16("<?xml version='1.0' encoding='UTF-16LE'?><r/>", false, true),
        utf16("<?xml version='1.0' encoding='UTF-16'?><r/>", false, false),
        utf16("<!DOCTYPE r><r/>", true, true),
        [
            utf16("<r>", false, true),
            vec![0xd8, 0],
            utf16("</r>", false, false),
        ]
        .concat(),
        [
            utf16("<r>", true, true),
            vec![0, 0xdc],
            utf16("</r>", true, false),
        ]
        .concat(),
        [utf16("<r/>", true, true), vec![0, 0xd8]].concat(),
    ] {
        assert!(
            Document::from_reader(input.as_slice()).is_err(),
            "accepted {input:?}"
        );
    }
}
