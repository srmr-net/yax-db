use yax_db::query::{
    DynamicContext, ErrorCode::*, ErrorPhase, Item, Language, Query, StaticContext,
};

fn check(query: Query, expected: &[&str]) {
    let result = query.evaluate(&DynamicContext::default()).unwrap();
    assert_eq!(
        result.iter().map(Item::string_value).collect::<Vec<_>>(),
        expected
    );
}

#[test]
fn custom_symbols_only_affect_the_numeric_part() {
    check(
        Query::xquery(
            r#"
        declare default decimal-format
            decimal-separator="٫" grouping-separator="٬" zero-digit="&#x660;"
            digit="!" minus-sign="−" pattern-separator="|" exponent-separator="E"
            percent="٪" per-mille="؉" infinity="infinite" NaN="unknown";
        format-number(-1234.5, 'v1. !٬!!٠٫٠٠ USD0'),
        format-number(-1234.5, '٠|(٠٫٠)'),
        format-number(0.234,'٠٫٠E٠٠'),
        format-number(0.125, '٠٫٠٪'), format-number(0.125,'٠؉'),
        format-number(xs:double('-INF'), 'pre٠post'), format-number((), '٠')
    "#,
        )
        .unwrap(),
        &[
            "−v1. ١٬٢٣٤٫٥٠ USD0",
            "(١٢٣٤٫٥)",
            "٢٫٣E−٠١",
            "١٢٫٥٪",
            "١٢٥؉",
            "−preinfinitepost",
            "unknown",
        ],
    );
}

#[test]
fn expanded_names_aliases_and_dynamic_invocation() {
    check(
        Query::xquery(
            r#"
        declare decimal-format a:money decimal-separator="," grouping-separator=".";
        declare namespace a="urn:rates";
        declare namespace b="urn:rates";
        declare decimal-format Q{urn:other}money minus-sign="~";
        declare default decimal-format minus-sign="!";
        let $name := concat(' b:', 'money ')
        return (format-number(1234.5,'#.##0,00',$name),
                format-number#3(12.3,'0,00','Q{urn:rates}money'),
                function-lookup(xs:QName('fn:format-number'),3)(-2,'0','Q{urn:other}money'),
                format-number(?, '0', ())(-5))
    "#,
        )
        .unwrap(),
        &["1.234,50", "12,30", "~2", "!5"],
    );
}

#[test]
fn static_context_is_snapshotted_and_invalid_updates_are_atomic() {
    let mut sc = StaticContext::default();
    sc.namespace("d", "urn:d");
    sc.set_decimal_format(Some("d:money"), &[("minus-sign", "~")])
        .unwrap();
    sc.set_decimal_format(None, &[("decimal-separator", ":")])
        .unwrap();
    assert_eq!(
        sc.set_decimal_format(None, &[("decimal-separator", ",")]),
        Err(XQST0098)
    );
    let compiled = sc
        .compile(
            Language::XPath,
            "format-number(2.5,'0:0'), format-number(-1,'0','Q{urn:d}money')",
        )
        .unwrap();
    sc.set_decimal_format(None, &[]).unwrap();
    sc.set_decimal_format(Some("d:money"), &[]).unwrap();
    check(compiled, &["2:5", "~1"]);
    check(
        sc.compile(Language::XPath, "format-number(-2.5,'0.0','d:money')")
            .unwrap(),
        &["-2.5"],
    );
}

#[test]
fn module_format_survives_returning_a_function_reference() {
    let mut sc = StaticContext::default();
    sc.register_module(
        "urn:lib",
        "https://example.org/lib.xqm",
        r#"
        module namespace m="urn:lib";
        declare decimal-format localfmt minus-sign="~";
        declare function m:formatter() { format-number#3 };
    "#,
    )
    .unwrap();
    check(
        sc.compile(
            Language::XQuery,
            r#"
        import module namespace m="urn:lib";
        declare decimal-format localfmt minus-sign="!";
        m:formatter()(-1,'0','localfmt'),format-number(-1,'0','localfmt')
    "#,
        )
        .unwrap(),
        &["~1", "!1"],
    );
}

#[test]
fn declaration_and_picture_errors_have_distinct_phases() {
    for (declaration, code) in [
        ("declare decimal-format a:f;", XPST0081),
        ("declare decimal-format f digit='xx';", XQST0097),
        ("declare decimal-format f zero-digit='١';", XQST0097),
        (
            "declare decimal-format f zero-digit='٠' digit='٦';",
            XQST0098,
        ),
        ("declare decimal-format f digit='?' digit='?';", XQST0114),
        (
            "declare decimal-format f; declare decimal-format Q{}f;",
            XQST0111,
        ),
        (
            "declare default decimal-format; declare default decimal-format;",
            XQST0111,
        ),
        ("declare decimal-format f other='x';", XPST0003),
    ] {
        let e = Query::xquery(&format!("{declaration} 1")).unwrap_err();
        assert_eq!(
            (e.code, e.phase),
            (code, ErrorPhase::Static),
            "{declaration}"
        );
    }
    for (source, code) in [
        ("format-number(1,'0','bad:name')", FODF1280),
        ("format-number(1,'0','')", FODF1280),
        (
            "declare decimal-format n digit='?'; format-number(1,'0.??0','n')",
            FODF1310,
        ),
    ] {
        let e = Query::xquery(source)
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_err();
        assert_eq!((e.code, e.phase), (code, ErrorPhase::Dynamic), "{source}");
    }
}
