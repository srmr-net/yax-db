use yax_db::{
    Document,
    query::{DynamicContext, ErrorCode::*, ErrorPhase, Item, Language, Query, StaticContext},
};

fn check(source: &str, expected: &[&str]) {
    for q in [Query::xpath(source), Query::xquery(source)] {
        let values = q
            .unwrap_or_else(|e| panic!("{source}: {e}"))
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
fn cardinality_and_schema_derivation() {
    check(
        "() instance of empty-sequence(), () instance of xs:int?,
        () instance of item()+, (1,2) instance of (xs:decimal)+,
        (1,'a') instance of xs:anyAtomicType*, (1,'a') instance of xs:numeric*,
        xs:byte(1) instance of xs:integer, xs:unsignedShort(1) instance of xs:nonNegativeInteger,
        xs:ID('abc') instance of xs:token, xs:anyURI('a') instance of xs:string,
        xs:dayTimeDuration('PT1H') instance of xs:duration,
        xs:dateTimeStamp('2020-01-01T00:00:00Z') instance of xs:dateTime,
        1 instance of function(*), () treat as empty-sequence()",
        &[
            "true", "true", "false", "true", "true", "false", "true", "true", "true", "false",
            "true", "true", "false",
        ],
    );
}

#[test]
fn casts_atomize_and_castable_only_handles_conversion_failures() {
    check(
        "() cast as xs:integer?, () castable as xs:int?, () castable as xs:int,
        (1,2) castable as xs:int, 'bad' castable as xs:date,
        '42' cast as xs:integer + 1, 'a b' cast as xs:NMTOKENS,
        '128' castable as xs:byte, 'a:b' castable as xs:QName,
        if ('9' castable as xs:int) then '9' cast as xs:int else error()",
        &[
            "true", "false", "false", "false", "43", "a", "b", "false", "false", "9",
        ],
    );
    for (source, code) in [
        ("(1 div 0) castable as xs:int", FOAR0001),
        ("'bad' cast as xs:int", FORG0001),
        ("() cast as xs:string", XPTY0004),
        ("(1,2) cast as xs:int?", XPTY0004),
        ("'1' treat as xs:integer", XPDY0050),
        ("(1,2) treat as item()?", XPDY0050),
        ("'P768614336404564651Y' cast as xs:duration", FODT0002),
        (
            "'99999999999999999999999999-XX' cast as xs:gYearMonth",
            FORG0001,
        ),
    ] {
        let e = Query::xpath(source)
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_err();
        assert_eq!((e.code, e.phase), (code, ErrorPhase::Dynamic), "{source}");
    }
}

#[test]
fn node_tests_preserve_identity_and_resolve_names() {
    let doc = Document::from_xml("<!--ok--><r xmlns:p='urn:p'><p:a n='7'>42</p:a><?go test?></r>")
        .unwrap();
    let mut sc = StaticContext::default();
    sc.namespace("v", "urn:p");
    sc.namespace("s", "http://www.w3.org/2001/XMLSchema");
    let source="(.) instance of document-node(element(r)), /r/v:a instance of element(v:a, s:untyped),
        /r/v:a/@n instance of attribute(n,s:untypedAtomic),
        /r/v:a instance of s:untypedAtomic, data(/r/v:a) instance of s:untypedAtomic,
        /r/v:a/text() instance of text(), /r/processing-instruction() instance of processing-instruction(go),
        /comment() instance of comment(), (/r/v:a treat as element(*)) is /r/v:a,
        /r/v:a cast as s:int, /r/v:a/@n cast as s:integer,
        'v:a' cast as s:QName eq xs:QName('v:a')";
    let query = sc.compile(Language::XPath, source).unwrap();
    let mut ctx = DynamicContext::document(&doc);
    let result = query.evaluate(&ctx).unwrap();
    ctx.use_indexes(false);
    assert_eq!(result, query.evaluate(&ctx).unwrap());
    assert_eq!(
        result.iter().map(Item::string_value).collect::<Vec<_>>(),
        [
            "true", "true", "true", "false", "true", "true", "true", "true", "true", "42", "7",
            "true"
        ]
    );
}

#[test]
fn precedence_and_result_types() {
    check(
        "'1' cast as xs:integer castable as xs:boolean treat as xs:boolean instance of xs:boolean,
        -1 cast as xs:string, (1,2) ! string(.) instance of xs:string+,
        xs:short(1) cast as xs:numeric instance of xs:short,
        (xs:float(1) + 2) instance of xs:float,
        (xs:float(1) + 2e0) instance of xs:double,
        -xs:float(1) instance of xs:float, sum(xs:unsignedShort(1)) instance of xs:unsignedShort,
        (xs:byte(1) treat as xs:decimal) instance of xs:byte",
        &[
            "true", "-1", "true", "true", "true", "true", "true", "true", "true",
        ],
    );
}

#[test]
fn type_errors_are_static_even_in_unselected_branches() {
    for (source, code) in [
        (
            "if (false()) then 1 castable as xs:NOTATION else 0",
            XPST0080,
        ),
        ("'x' cast as xs:anyAtomicType", XPST0080),
        ("1 instance of xs:missing", XPST0051),
        ("1 treat as unknown:int", XPST0081),
        ("1 instance of xs:int instance of xs:boolean", XPST0003),
        ("1 treat as xs:int cast as xs:string", XPST0003),
        ("1 castable as node()", XPST0003),
        ("() instance of empty-sequence()?", XPST0003),
    ] {
        let e = Query::xpath(source).unwrap_err();
        assert_eq!((e.code, e.phase), (code, ErrorPhase::Static), "{source}");
    }
    assert_eq!(
        Query::xquery("1 cast as xs:missing").unwrap_err().code,
        XQST0052
    );
}

#[test]
fn array_casts_atomize_members_before_checking_cardinality() {
    for source in [
        "[] castable as xs:int?",
        "[[1]] cast as xs:int eq 1",
        "not([1,2] castable as xs:int)",
        "not([] castable as xs:int)",
    ] {
        for query in [Query::xpath(source), Query::xquery(source)] {
            assert_eq!(
                query
                    .unwrap()
                    .evaluate_xml(&DynamicContext::default())
                    .unwrap(),
                "true",
                "{source}"
            );
        }
    }
    for (source, code) in [
        ("map{} castable as xs:int", FOTY0013),
        ("error(())", FOER0000),
        ("error#1(())", FOER0000),
    ] {
        assert_eq!(
            Query::xpath(source)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            code
        );
    }
}
