use yax_db::{
    Document,
    query::{
        Atomic, DynamicContext, ErrorCode::*, ErrorPhase, Item, Language, Query, StaticContext,
    },
};

fn check(source: &str, expected: &[&str]) {
    for query in [Query::xpath(source), Query::xquery(source)] {
        let items = query
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_or_else(|e| panic!("{source}: {e}"));
        assert_eq!(
            items.iter().map(Item::string_value).collect::<Vec<_>>(),
            expected,
            "{source}"
        );
    }
}

#[test]
fn numeric_bounds_conversion_and_promotion() {
    check(
        "xs:integer(()), xs:int(-2.9), xs:unsignedLong('18446744073709551615'), xs:boolean(' 0 '), xs:decimal('001.20')",
        &["-2", "18446744073709551615", "false", "1.2"],
    );
    check(
        "xs:byte('127') + xs:short(3), xs:float(3.1) eq 3.1, xs:double('INF'), xs:numeric('1e7'), xs:boolean(xs:double('NaN'))",
        &["130", "true", "INF", "1.0E7", "false"],
    );
    check(
        "xs:double('1') div 0, xs:double('0') div 0",
        &["INF", "NaN"],
    );
    let result = Query::xpath("xs:positiveInteger('2'),xs:unsignedByte(255),xs:float(2)")
        .unwrap()
        .evaluate(&DynamicContext::default())
        .unwrap();
    assert_eq!(
        result
            .iter()
            .map(|i| match i {
                Item::Atomic(a) => a.type_name(),
                _ => panic!(),
            })
            .collect::<Vec<_>>(),
        ["positiveInteger", "unsignedByte", "float"]
    );
}

#[test]
fn names_strings_lists_and_binary() {
    check(
        "xs:token('  ab   cd '),xs:normalizedString('a\tb'),xs:NCName('é'),xs:IDREFS('foo  bar'),xs:anyURI(' ab  cd ') ",
        &["ab cd", "a b", "é", "foo", "bar", "ab cd"],
    );
    check(
        "xs:hexBinary(xs:base64Binary('YWI=')), xs:base64Binary(xs:hexBinary('61ff'))",
        &["6162", "Yf8="],
    );
    let mut sc = StaticContext::default();
    sc.namespace("schema", "http://www.w3.org/2001/XMLSchema");
    sc.namespace("p", "urn:sample");
    sc.namespace("q", "urn:sample");
    let doc = Document::from_xml("<r a='42'/>").unwrap();
    let query = sc
        .compile(
            Language::XPath,
            "schema:int(/r/@a), schema:QName('p:x'), xs:QName('p:x') eq xs:QName('q:x')",
        )
        .unwrap();
    let items = query.evaluate(&DynamicContext::document(&doc)).unwrap();
    assert_eq!(
        items[0].atomize().unwrap().primitive(),
        &Atomic::Integer(42)
    );
    assert_eq!(items[1].string_value(), "p:x");
    assert_eq!(items[2], Item::Atomic(Atomic::Boolean(true)));
}

#[test]
fn temporal_validation_and_normalization() {
    check("xs:dayTimeDuration('PT4294967296S')", &["P49710DT6H28M16S"]);
    check(
        "xs:dateTime('2024-02-29T24:00:00+00:00'),xs:time('01:02:03.1200-04:00'),xs:gMonthDay('--02-29')",
        &["2024-03-01T00:00:00Z", "01:02:03.12-04:00", "--02-29"],
    );
    check(
        "xs:duration('-P13M1DT25H60M1.50S'), xs:yearMonthDuration('P0Y'),xs:dayTimeDuration('PT60S')",
        &["-P1Y1M2DT2H1.5S", "P0M", "PT1M"],
    );
    check(
        "xs:date(xs:dateTimeStamp('2020-01-02T03:04:05Z'))",
        &["2020-01-02Z"],
    );
}

#[test]
fn standard_codes_are_structured_and_located() {
    for (expr, code) in [
        ("xs:byte(128)", FORG0001),
        ("xs:dayTimeDuration('P18446744073709551615D')", FODT0002),
        ("xs:date('9999999999-01-01')", FODT0001),
        ("xs:unsignedShort('-1')", FORG0001),
        ("xs:integer('1.5')", FORG0001),
        ("xs:decimal('1e3')", FORG0001),
        ("xs:double('inf')", FORG0001),
        ("xs:positiveInteger(0)", FORG0001),
        ("xs:boolean('yes')", FORG0001),
        ("xs:NCName('p:n')", FORG0001),
        ("xs:date('2023-02-29')", FORG0001),
        ("xs:time('24:01:00')", FORG0001),
        ("xs:dateTimeStamp('2000-01-01T00:00:00')", FORG0001),
        ("xs:yearMonthDuration('P1D')", FORG0001),
        ("xs:hexBinary('f')", FORG0001),
        ("xs:QName('missing:name')", FONS0004),
        ("xs:int((1,2))", XPTY0004),
        ("xs:integer(xs:double('NaN'))", FOCA0002),
        ("xs:decimal(99e100)", FOCA0001),
        ("xs:int()", XPST0017),
        ("xs:NOTATION('x')", XPST0017),
        ("count()", XPST0017),
        ("10div 3", XPST0003),
        ("1 +", XPST0003),
        ("unknown:x", XPST0081),
        ("$missing", XPST0008),
        ("position()", XPDY0002),
        ("boolean((1,2))", FORG0006),
        ("1 div 0", FOAR0001),
        ("2 idiv 0e0", FOAR0001),
        ("1 mod 0", FOAR0001),
        ("1/child::a", XPTY0019),
        ("error()", FOER0000),
        ("unsupported-example()", Unsupported),
    ] {
        let err = Query::xpath(expr)
            .and_then(|q| q.evaluate(&DynamicContext::default()))
            .unwrap_err();
        assert_eq!(err.code, code, "{expr}: {err}");
    }
    let err = Query::xpath("('é',\n xs:int('abc'))")
        .unwrap()
        .evaluate(&DynamicContext::default())
        .unwrap_err();
    assert_eq!(
        (err.phase, err.line, err.column),
        (ErrorPhase::Dynamic, 2, 2)
    );
    assert_eq!(
        Query::xpath("xs:int()").unwrap_err().phase,
        ErrorPhase::Static
    );
}

#[test]
fn string_api_preserves_native_diagnostics() {
    let doc = Document::from_xml("<r/>").unwrap();
    assert_eq!(doc.query("translate('ok', 'o', 'O')").unwrap(), ["Ok"]);
    let mut session = doc.queries();
    let mut owned = doc.xpath().unwrap();
    for (expr, code) in [
        ("xs:int('bad')", FORG0001),
        ("//*[", XPST0003),
        ("fn:unimplemented-function()", Unsupported),
    ] {
        let expected = doc.query_typed(expr).unwrap_err();
        assert_eq!(expected.code, code);
        for result in [doc.query(expr), session.query(expr), owned.query(expr)] {
            let Err(yax_db::QueryError::Native(error)) = result else {
                panic!("expected native error for {expr}: {result:?}");
            };
            assert_eq!(error.phase, expected.phase);
            assert_eq!(error.to_string(), expected.to_string());
        }
    }
}

#[test]
fn integer_promotion_and_exact_arithmetic() {
    check(
        "9223372036854775807 + 1, -9223372036854775808 - 1,
           -9223372036854775808 idiv -1, -9223372036854775808 mod -1,
           abs(-9223372036854775808), (9223372036854775808 - 1) instance of xs:integer",
        &[
            "9223372036854775808",
            "-9223372036854775809",
            "9223372036854775808",
            "0",
            "9223372036854775808",
            "true",
        ],
    );
    check(
        "let $n := 10000000000000000000000000000000000000001
           return ($n * $n idiv $n, -$n mod 10, $n div ($n * 2),
                   $n idiv 0.5, $n gt 99999999999999999999.1, $n + 1 gt $n,
                   sum(($n,1,-$n)), min(($n,-$n)), avg(($n,-$n)))",
        &[
            "10000000000000000000000000000000000000001",
            "-1",
            "0.5",
            "20000000000000000000000000000000000000002",
            "true",
            "true",
            "1",
            "-10000000000000000000000000000000000000001",
            "0",
        ],
    );
    check(
        "round(-100000000000000000005,-1), round-half-to-even(100000000000000000015,-1),
           round(999,-9999999999999999999999), 1e20 idiv 1, xs:integer(1e20)",
        &[
            "-100000000000000000000",
            "100000000000000000020",
            "0",
            "100000000000000000000",
            "100000000000000000000",
        ],
    );
}

#[test]
fn integer_subtypes_and_lexical_space() {
    check(
        "xs:positiveInteger(' +0001000000000000000000000000000000000000000 '),
           xs:unsignedLong('18446744073709551615') + 1,
           18446744073709551616 castable as xs:unsignedLong,
           9223372036854775808 castable as xs:long,
           '-99999999999999999999999999999999999999999' castable as xs:negativeInteger,
           '100_000' castable as xs:integer, xs:integer(-3.99), boolean(99999999999999999999)",
        &[
            "1000000000000000000000000000000000000000",
            "18446744073709551616",
            "false",
            "false",
            "true",
            "false",
            "-3",
            "true",
        ],
    );
    assert_eq!(
        Atomic::parse_integer("-9223372036854775808"),
        Some(Atomic::Integer(i64::MIN))
    );
    for op in ["idiv", "mod", "div"] {
        let q = Query::xpath(&format!("10000000000000000000000000000000000000001 {op} 0")).unwrap();
        assert_eq!(
            q.evaluate(&DynamicContext::default()).unwrap_err().code,
            FOAR0001
        );
    }
}
