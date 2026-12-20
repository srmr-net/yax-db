use yax_db::{
    Document,
    query::{DynamicContext, ErrorCode::*, Item, Query},
};

fn check(source: &str, expected: &[&str]) {
    for query in [Query::xpath(source), Query::xquery(source)] {
        let values = query
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_or_else(|e| panic!("{source}: {e}"));
        assert_eq!(
            values.iter().map(Item::string_value).collect::<Vec<_>>(),
            expected,
            "{source}"
        );
    }
}

#[test]
fn unicode_codepoints_and_collations() {
    check(
        "substring-after('KÉy','ké','http://www.w3.org/2005/xpath-functions/collation/unicode-case-insensitive')",
        &["y"],
    );
    check("string-length('aβ🙂'), substring('aβ🙂z',1.5,2), string-to-codepoints('é🙂'),
           codepoints-to-string((233,128578)), concat('A',(),1,true()), upper-case('straße'), lower-case('É'),
           normalize-space('  a   b c  '), string-join((1,2,3),'-')",
          &["3","β🙂","233","128578","é🙂","A1true","STRASSE","é","a b c","1-2-3"]);
    check("compare('a','b'),codepoint-equal((),'x'),contains((),''),starts-with('hé','h'), ends-with('hé','é'),
        substring-before('abc','b'),substring-after('AbCDe','bc','http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive')",
        &["-1","true","true","true","a","De"]);
}

#[test]
fn sequence_positions_cardinality_and_empty_inputs() {
    check("head((1,2)),tail((3,4,5)),reverse((6,7)),subsequence(10 to 15,0,3),
           remove((1,2,3),2),insert-before((4,5),0,(2,3)),zero-or-one(()),one-or-more((6,7)),exactly-one(8)",
        &["1","4","5","7","6","10","11","1","3","2","3","4","5","6","7","8"]);
    check(
        "substring('12345',0 div 0e0,3),subsequence((1,2),-1e0 div 0e0,1e0 div 0e0),head(()),tail(())",
        &[""],
    );
}

#[test]
fn rounding_and_aggregates() {
    check("abs(-1.25),ceiling(-1.5),floor(-1.5),round(-2.5),round(2.5),round-half-to-even(2.5),
           round-half-to-even(350,-2),round(-125,-1),round(2.345,2),number('bad'),number(()),abs(())",
        &["1.25","-1","-2","-2","3","2","400","-120","2.35","NaN","NaN"]);
    check(
        "sum(()),sum((),()),sum((),42),avg(()),avg((1,2,3.75)),max((1,3.25,2)),min(('z','a')),
           avg((xs:yearMonthDuration('P1Y'),xs:yearMonthDuration('P3M'))),
           sum((xs:dayTimeDuration('PT1H'),xs:dayTimeDuration('-PT1M'))),max((2,xs:double('NaN')))",
        &["0", "42", "2.25", "3.25", "a", "P8M", "PT59M", "NaN"],
    );
}

#[test]
fn implicit_context_and_node_identity() {
    let doc = Document::from_xml("<r><n> 2 </n><n>3</n></r>").unwrap();
    let values=doc.query_typed("sum(/r/n), /r/n ! (normalize-space(),string-length(),number()), head(reverse(/r/n)) is /r/n[2]").unwrap();
    assert_eq!(
        values.iter().map(Item::string_value).collect::<Vec<_>>(),
        ["5", "2", "3", "2", "3", "1", "3", "true"]
    );
}

#[test]
fn function_errors() {
    for (source, expected) in [
        ("fn:concat('only')", XPST0017),
        ("substring('a')", XPST0017),
        ("normalize-space()", XPDY0002),
        ("upper-case((1,2))", XPTY0004),
        ("sum(('a','b'))", FORG0006),
        ("avg((1,xs:dayTimeDuration('PT1S')))", FORG0006),
        ("zero-or-one((1,2))", FORG0003),
        ("one-or-more(())", FORG0004),
        ("exactly-one(())", FORG0005),
        ("codepoints-to-string(0)", FOCH0001),
        ("compare('a','b','urn:missing')", FOCH0002),
        (
            "avg((xs:yearMonthDuration('P768614336404564650Y'),xs:yearMonthDuration('P1Y')))",
            FODT0002,
        ),
    ] {
        let error = Query::xpath(source)
            .and_then(|q| q.evaluate(&DynamicContext::default()))
            .unwrap_err();
        assert_eq!(error.code, expected, "{source}");
    }
}
