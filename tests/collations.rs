use yax_db::{
    Document,
    query::{DynamicContext, ErrorCode::*, ErrorPhase, Item, Language, Query, StaticContext},
};

const UCA: &str = "http://www.w3.org/2013/collation/UCA";
const CODEPOINT: &str = "http://www.w3.org/2005/xpath-functions/collation/codepoint";

fn check(expr: &str, expected: &[&str]) {
    let expr = expr.replace("UCA?", &format!("{UCA}?"));
    for q in [Query::xpath(&expr), Query::xquery(&expr)] {
        let values = q
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_or_else(|e| panic!("{expr}: {e}"));
        assert_eq!(
            values.iter().map(Item::string_value).collect::<Vec<_>>(),
            expected,
            "{expr}"
        );
    }
}

#[test]
fn language_tailoring_strength_and_order() {
    check(
        "compare('ä','z','UCA?lang=de'),compare('ä','z','UCA?lang=sv'),
        compare('I','ı','UCA?lang=tr;strength=primary'),
        compare('Résumé','resume','UCA?lang=en;strength=primary'),
        compare('Résumé','resume','UCA?lang=en;strength=secondary') ne 0,
        compare('é','é','UCA?lang=fr;strength=identical'),
        compare('A','a','UCA?caseFirst=upper'),compare('a','A','UCA?caseFirst=lower'),
        compare('A','a','UCA?strength=primary;caseLevel=yes') ne 0",
        &["-1", "1", "0", "0", "true", "0", "-1", "-1", "true"],
    );
    check(
        "min(('z','å','ä'),'UCA?lang=sv'),max(('chapter9','chapter10'),'UCA?numeric=yes'),
        compare('data-base','database','UCA?alternate=blanked;strength=quaternary'),
        compare('data-base','database','UCA?alternate=shifted;strength=quaternary') ne 0",
        &["z", "chapter10", "0", "true"],
    );
}

#[test]
fn searches_preserve_original_spelling_and_boundaries() {
    check(
        "substring-before('🌍Straße!','STRASSE','UCA?lang=de;strength=primary'),
        substring-after('🌍Straße!','STRASSE','UCA?lang=de;strength=primary'),
        substring-after('AéB','É','UCA?lang=fr;strength=secondary'),
        contains('é','e','UCA?lang=fr;strength=secondary'),
        substring-before('a\u{ad}b\u{ad}c','b','UCA?strength=primary'),
        substring-after('a\u{ad}b\u{ad}c','b','UCA?strength=primary'),
        starts-with('-a-b-c','ab','UCA?alternate=blanked'),
        ends-with('x-y-z-','yz','UCA?alternate=blanked'),
        substring-after('a-b','-','UCA?alternate=blanked'),
        substring-after('Chapter-001!','ter-1','UCA?numeric=yes'),
        contains('Chapter-100','Chapter-10','UCA?numeric=yes')",
        &[
            "🌍", "!", "B", "false", "a\u{ad}", "\u{ad}c", "true", "true", "a-b", "!", "false",
        ],
    );
}

#[test]
fn compiled_defaults_apply_to_predicates_and_can_be_overridden() {
    let doc = Document::from_xml(
        "<r><a k='café'>first</a><a k='CAFE'>second</a><a k='tea'>third</a></r>",
    )
    .unwrap();
    let mut sc = StaticContext::default();
    let uri = format!("{UCA}?lang=fr;strength=primary");
    sc.set_default_collation(&uri).unwrap();
    assert_eq!(sc.set_default_collation("urn:bad"), Err(FOCH0002));
    let q=sc.compile(Language::XPath,&format!("default-collation(), //a[@k='cafe'], 'A' eq 'a',codepoint-equal('A','a'),compare('A','a','{CODEPOINT}'),contains('café','CAFE')")).unwrap();
    sc.set_default_collation(CODEPOINT).unwrap();
    let mut ctx = DynamicContext::document(&doc);
    let indexed = q.evaluate(&ctx).unwrap();
    ctx.use_indexes(false);
    assert_eq!(indexed, q.evaluate(&ctx).unwrap());
    assert_eq!(
        indexed.iter().map(Item::string_value).collect::<Vec<_>>(),
        [
            uri.as_str(),
            "first",
            "second",
            "true",
            "false",
            "-1",
            "true"
        ]
    );
    assert!(doc.query_typed("//a[@k='cafe']").unwrap().is_empty());
}

#[test]
fn xquery_prolog_and_invalid_uris() {
    let q=Query::xquery(&format!("xquery version '3.1'; declare default collation '{UCA}?lang=sv'; 'ä' gt 'z', max(('z','ä')), default-collation()")).unwrap();
    let result = q.evaluate(&DynamicContext::default()).unwrap();
    assert_eq!(result[0].string_value(), "true");
    assert_eq!(result[1].string_value(), "ä");
    assert_eq!(result[2].string_value(), format!("{UCA}?lang=sv"));
    for source in [
        "declare default collation 'urn:no'; 1",
        &format!("declare default collation '{UCA}'; declare default collation '{UCA}'; 1"),
    ] {
        let e = Query::xquery(source).unwrap_err();
        assert_eq!((e.code, e.phase), (XQST0038, ErrorPhase::Static));
    }
    for options in [
        "strength=wrong;fallback=no",
        "fallback=no;lang=bad!",
        "reorder=Latn;fallback=no",
    ] {
        let q = Query::xpath(&format!("compare('a','b','{UCA}?{options}')")).unwrap();
        assert_eq!(
            q.evaluate(&DynamicContext::default()).unwrap_err().code,
            FOCH0002
        );
    }
    check(
        "compare('résumé','resume','UCA?unknown=a;strength=primary;fallback=yes'),compare('A','a','UCA?strength=%70rimary')",
        &["0", "0"],
    );
}
