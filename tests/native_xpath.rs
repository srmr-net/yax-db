use yax_db::{
    Document,
    query::{DynamicContext, Item, Language, Query, StaticContext},
};

const XML: &str = r#"<r><g><a k="x" n="1">A</a><a k="y" n="2">B</a><a k="x" n="3">C</a></g><g><a k="x" n="4">D</a></g><!--ok--><?p data?></r>"#;

fn compare(expressions: &[(&str, &[&str])]) {
    let doc = Document::from_xml(XML).unwrap();
    let indexed = DynamicContext::document(&doc);
    let mut scan = DynamicContext::document(&doc);
    scan.use_indexes(false);
    for &(source, expected) in expressions {
        let query = Query::xpath(source).unwrap_or_else(|e| panic!("{source}: {e}"));
        let items = query
            .evaluate(&indexed)
            .unwrap_or_else(|e| panic!("{source}: {e}"));
        assert_eq!(items, query.evaluate(&scan).unwrap(), "{source}");
        assert_eq!(
            items,
            Query::xquery(source).unwrap().evaluate(&indexed).unwrap(),
            "{source}"
        );
        let actual: Vec<_> = items.iter().map(Item::string_value).collect();
        assert_eq!(actual, expected, "{source}");
    }
}

#[test]
fn axes_and_proximity() {
    compare(&[
        (
            "/child::r/descendant::a/attribute::n",
            &["1", "2", "3", "4"],
        ),
        ("//a[1]", &["A", "D"]),
        ("(//a)[1]", &["A"]),
        ("//a[last()]", &["C", "D"]),
        ("//a[position() mod 2 = 1]", &["A", "C", "D"]),
        ("//a[@k='x'][last()]", &["C", "D"]),
        ("//a[@k='x']/text()", &["A", "C", "D"]),
        ("//a[2]/preceding-sibling::*[1]", &["A"]),
        ("//a[3]/preceding-sibling::a[1]", &["B"]),
        ("(//a[3]/preceding-sibling::a)[1]", &["A"]),
        ("//a[1]/following-sibling::a[1]", &["B"]),
        ("//a[@n='3']/ancestor::*[1]", &["ABC"]),
        (
            "//a/ancestor-or-self::element()",
            &["ABCD", "ABC", "A", "B", "C", "D", "D"],
        ),
        ("//a[2]/preceding::a[1]", &["A"]),
        ("//a[@n='2']/following::a[1]", &["C"]),
        ("//@n/parent::a", &["A", "B", "C", "D"]),
        ("//a/../self::g", &["ABC", "D"]),
        (
            "//g/descendant-or-self::*",
            &["ABC", "A", "B", "C", "D", "D"],
        ),
        ("/r/node()", &["ABC", "D", "ok", "data"]),
        ("//comment()", &["ok"]),
        ("//processing-instruction()", &["data"]),
        ("//a/@*", &["x", "1", "y", "2", "x", "3", "x", "4"]),
        ("/r/g/a[text()='B']", &["B"]),
        ("/r/*[a[@n > 2]]", &["ABC", "D"]),
        ("//a[not(@k = 'y')]", &["A", "C", "D"]),
        ("//a[@n >= 2 and @n < 4]", &["B", "C"]),
        ("//a[.='A' or .='D']", &["A", "D"]),
        ("(//g)[1]/a[last()-1]", &["B"]),
        ("let $g := //g return $g/a[1]", &["A", "D"]),
        ("//a/ancestor::document-node()", &["ABCD"]),
    ]);
}

#[test]
fn operators_and_precedence() {
    compare(&[
        ("1 + 2 * 3", &["7"]),
        ("10 - 2 - 3", &["5"]),
        ("-(1 + 2)", &["-3"]),
        ("-5 idiv 2", &["-2"]),
        ("-5 mod 2", &["-1"]),
        ("5 div 2", &["2.5"]),
        ("1.5 + 2.5", &["4"]),
        ("1 to 2 + 2", &["1", "2", "3", "4"]),
        ("(1 to 5)[position() > 2]", &["3", "4", "5"]),
        ("'a' || 'b'", &["ab"]),
        ("true() or false() and false()", &["true"]),
        ("(1,2) = 2", &["true"]),
        ("(1,2) != 2", &["true"]),
        ("() eq 3", &[]),
        ("3 ge 3", &["true"]),
        ("4 lt 2", &["false"]),
        ("2 ne 3", &["true"]),
        ("3 le 4", &["true"]),
        ("(//a)[1] is (//a)[1]", &["true"]),
        ("(//a)[1] << (//a)[2]", &["true"]),
        ("(//a)[2] >> (//a)[1]", &["true"]),
        ("//a[1] | //a[2]", &["A", "B", "D"]),
        ("//a except //a[1]", &["B", "C"]),
        ("//a intersect //a[@k='x']", &["A", "C", "D"]),
        ("count(//a[@k='x']) + 1", &["4"]),
        ("//a[@n = (1,3)]", &["A", "C"]),
        ("//a[@n + 1 = 3]", &["B"]),
    ]);
}

#[test]
fn namespace_wildcards_and_index_scope() {
    let doc =
        Document::from_xml(r#"<r xmlns:p="urn:p"><p:a p:id="x"/><a/><g><p:a p:id="x"/></g></r>"#)
            .unwrap();
    let mut sc = StaticContext::default();
    sc.namespace("n", "urn:p");
    let ctx = DynamicContext::document(&doc);
    for (source, count) in [
        ("//n:*", 2),
        ("//*:a", 3),
        ("/r/n:a[@n:id='x']", 1),
        ("//n:a[@n:id='x']", 2),
        ("//@*:id", 2),
        ("//n:a[@id='x']", 0),
    ] {
        let q = sc.compile(Language::XPath, source).unwrap();
        let indexed = q.evaluate(&ctx).unwrap();
        assert_eq!(indexed.len(), count, "{source}");
        let mut scan = DynamicContext::document(&doc);
        scan.use_indexes(false);
        assert_eq!(indexed, q.evaluate(&scan).unwrap());
    }
}

#[test]
fn invalid_operands_and_short_circuit() {
    let doc = Document::from_xml(XML).unwrap();
    for source in [
        "1 div 0",
        "true() + 1",
        "(1,2) eq 2",
        "//a is //a",
        "1 | 2",
        "//a[1,2]",
        "1 = 2 = 3",
        "1 to 2 to 3",
        "//a[]",
        "//a[1",
        "unknown::a",
        "1/child::*",
    ] {
        assert!(doc.query_typed(source).is_err(), "{source}");
    }
    for source in ["false() and (1 div 0)", "true() or (1 div 0)"] {
        assert!(doc.query_typed(source).is_ok())
    }
}

#[test]
fn kind_tests_map_focus_and_text_identity() {
    let doc = Document::from_xml(XML).unwrap();
    for (source, expected) in [
        ("//processing-instruction('p')", vec!["data"]),
        ("//processing-instruction('other')", vec![]),
        (
            "//element(a)/attribute::attribute(n)",
            vec!["1", "2", "3", "4"],
        ),
        (
            "//a ! (position() || ':' || string(.))",
            vec!["1:A", "2:B", "3:C", "4:D"],
        ),
        ("(3,1,3) ! (. * 2)", vec!["6", "2", "6"]),
    ] {
        assert_eq!(
            doc.query_typed(source)
                .unwrap()
                .iter()
                .map(Item::string_value)
                .collect::<Vec<_>>(),
            expected
        );
    }
    let mut b = yax_db::DocumentBuilder::default();
    b.start_element(yax_db::Name::unqualified("r")).unwrap();
    b.text("one").unwrap();
    b.text("two").unwrap();
    b.end_element().unwrap();
    let d = b.finish().unwrap();
    assert_eq!(d.query_typed("//text()").unwrap().len(), 1);
    assert_eq!(
        d.query_typed("//text()[1]").unwrap()[0].string_value(),
        "onetwo"
    );
}

#[test]
fn text_runs_stop_at_the_parent_boundary() {
    let doc = Document::from_xml("<r><a>inside</a>outside</r>").unwrap();
    let items = doc.query_typed("//text()").unwrap();
    assert_eq!(
        items.iter().map(Item::string_value).collect::<Vec<_>>(),
        ["inside", "outside"]
    );
    assert_eq!(
        doc.query_typed("count(/r/child::node())").unwrap()[0].string_value(),
        "2"
    );
}

#[test]
fn parenthesized_steps_use_the_path_focus_and_normalize_nodes() {
    let doc = Document::from_xml(XML).unwrap();
    for (source, expected) in [
        ("/r/g/a/(string(.))", vec!["A", "B", "C", "D"]),
        ("/r/g/(a)[last()]/(@n)", vec!["3", "4"]),
        ("/r//(a[1])/(string(.))", vec!["A", "D"]),
        ("//(a[1])", vec!["A", "D"]),
        ("/(r)/g/(a[3], a[1], a[1])/@n", vec!["1", "3", "4"]),
        ("/r/g/(position(), last())", vec!["1", "2", "2", "2"]),
        ("/r/g/()", vec![]),
    ] {
        let query = Query::xpath(source).unwrap_or_else(|e| panic!("{source}: {e}"));
        for indexed in [true, false] {
            let mut ctx = DynamicContext::document(&doc);
            ctx.use_indexes(indexed);
            let items = query.evaluate(&ctx).unwrap();
            assert_eq!(
                items.iter().map(Item::string_value).collect::<Vec<_>>(),
                expected,
                "{source}"
            );
        }
    }
    use yax_db::query::ErrorCode::{XPTY0018, XPTY0019};
    for (source, code) in [("/r/g/(.,1)", XPTY0018), ("(1,2)/(.)", XPTY0019)] {
        assert_eq!(doc.query_typed(source).unwrap_err().code, code, "{source}");
    }
    assert!(Query::xpath("/r/g/(a").is_err());
}

#[test]
fn lone_root_before_less_than_is_xpath_specific() {
    let doc = Document::from_xml("<a>2</a>").unwrap();
    let ctx = DynamicContext::document(&doc);
    for (predicate, expected) in [
        ("/ < 5", "1"),
        ("/ < a", "0"),
        ("/ < /b", "0"),
        ("/<a div 3", "0"),
    ] {
        let source = format!("count(.[{predicate}])");
        let result = Query::xpath(&source).unwrap().evaluate(&ctx).unwrap();
        assert_eq!(result[0].string_value(), expected, "{source}");
        assert_eq!(
            Query::xquery(&source).unwrap_err().code,
            yax_db::query::ErrorCode::XPST0003,
            "{source}"
        );
    }
    for source in ["// < 5", "/a/ < 5"] {
        assert!(Query::xpath(source).is_err(), "{source}");
    }
}
