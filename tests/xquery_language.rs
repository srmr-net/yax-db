use yax_db::query::{Atomic, DynamicContext, ErrorCode::*, Item, Language, Query, StaticContext};

fn run(source: &str) -> String {
    Query::xquery(source)
        .unwrap()
        .evaluate_xml(&DynamicContext::default())
        .unwrap()
}

#[test]
fn string_interpolation_is_scoped_and_atomizes_each_hole_separately() {
    assert_eq!(
        run(r#"let $x := 7 return ``[a `{[$x,(),(8,9)]}``{<b>10</b>}` `{``[x`{$x}`]``}`!]``"#),
        "a 7 8 910 x7!"
    );
    assert_eq!(
        run(r#"<r a="{``[`{(:empty:)}`]``}">{``[&lt; `{'}`'}`]``}</r>"#),
        r#"<r a="">&amp;lt; }`</r>"#
    );
    assert_eq!(run("``[x\r\ny\rz]``"), "x\ny\nz");
    assert_eq!(
        Query::xquery("``[`{map{}}`]``")
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_err()
            .code,
        FOTY0013
    );
    for source in ["``[", "``[`{1}]``", "``[`{1}`", "`[x]`"] {
        assert_eq!(Query::xquery(source).unwrap_err().code, XPST0003);
    }
}

#[test]
fn pragma_content_is_opaque_and_fallback_keeps_lexical_bindings() {
    assert_eq!(
        run("let $x:=4 return (#local:hint {(: ' (# #)(#unknown#){$x+1}"),
        "5"
    );
    for (source, code) in [
        ("(#local:a#) {}", XQST0079),
        ("(#bad:x #){1}", XPST0081),
        ("(#local:a(text)#){1}", XPST0003),
        ("(#)", XPST0003),
    ] {
        assert_eq!(Query::xquery(source).unwrap_err().code, code);
    }
}

#[test]
fn annotations_validate_names_arguments_and_visibility() {
    assert_eq!(
        run(r#"declare namespace a='urn:example';
        declare %a:x(1,'abc',2.5e1) %private variable $v:=3;
        declare %public %a:y function local:get(){ $v };
        let $f:=%a:x function(){local:get()} return ($f(), $f instance of %a:y function(*))"#),
        "3 true"
    );
    for (source, code) in [
        ("declare %bad variable $x:=1; $x", XQST0045),
        ("declare %xs:x function local:f(){1}; 1", XQST0045),
        ("%local:x(true()) function(){1}", XPST0003),
        ("%public function(){1}", XQST0125),
        ("%private function(){1}", XQST0125),
        ("declare %private %public variable $v:=2; $v", XQST0116),
        (
            "declare %public %private function local:f(){1}; 1",
            XQST0106,
        ),
    ] {
        assert_eq!(Query::xquery(source).unwrap_err().code, code);
    }
}

#[test]
fn ordering_and_construction_modes_allow_stable_untyped_results() {
    assert_eq!(
        run(
            "declare ordering unordered; declare construction preserve; ordered {unordered {3,2}, ordered {}, 1}"
        ),
        "3 2 1"
    );
    assert_eq!(
        run(
            "declare construction strip; declare ordering ordered; <a/> instance of element(a,xs:untyped)"
        ),
        "true"
    );
    for (source, code) in [
        (
            "declare ordering unordered;declare ordering ordered;1",
            XQST0065,
        ),
        (
            "declare construction strip;declare construction preserve;1",
            XQST0067,
        ),
        ("declare construction other;1", XPST0003),
    ] {
        assert_eq!(Query::xquery(source).unwrap_err().code, code);
    }
}

#[test]
fn context_initializer_shares_node_identity_with_globals() {
    assert_eq!(
        run(
            "declare variable $a := <a/>; declare variable $b := .; declare context item := $a; (. is $a, . is $b, position(),last())"
        ),
        "true true 1 1"
    );
    let mut sc = StaticContext::default();
    sc.register_module("urn:m","urn:lib","module namespace m='urn:m';declare context item as element() external; declare variable $m:v:=<a/>;declare variable $m:c:=.;").unwrap();
    let q=sc.compile(Language::XQuery,"import module namespace m='urn:m';declare context item := $m:v; (. is $m:v, . is $m:c)").unwrap();
    assert_eq!(
        q.evaluate_xml(&DynamicContext::default()).unwrap(),
        "true true"
    );
    let wrong = sc
        .compile(
            Language::XQuery,
            "import module 'urn:m';declare context item := 3; 1",
        )
        .unwrap();
    assert_eq!(
        wrong.evaluate(&DynamicContext::default()).unwrap_err().code,
        XPTY0004
    );
}

#[test]
fn external_focus_is_checked_per_evaluation_without_promotion() {
    let q =
        Query::xquery("declare context item as xs:integer external := 4; (.,position(),last())")
            .unwrap();
    let mut ctx = DynamicContext::default();
    assert_eq!(q.evaluate_xml(&ctx).unwrap(), "4 1 1");
    ctx.set_focus(Item::Atomic(Atomic::Integer(7)), 2, 5)
        .unwrap();
    assert_eq!(q.evaluate_xml(&ctx).unwrap(), "7 1 1");
    ctx.set_focus(Item::Atomic(Atomic::String("7".into())), 1, 1)
        .unwrap();
    assert_eq!(q.evaluate(&ctx).unwrap_err().code, XPTY0004);
    for (source, code) in [
        ("declare context item external;1", XPDY0002),
        ("declare context item := ();1", XPTY0004),
        ("declare context item := (1,2);1", XPTY0004),
        ("declare context item := .;1", XPDY0002),
        ("declare context item as xs:double := 1;1", XPTY0004),
    ] {
        assert_eq!(
            Query::xquery(source)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            code
        );
    }
    assert_eq!(
        Query::xquery("declare context item external;declare context item := 1;.")
            .unwrap_err()
            .code,
        XQST0099
    );
}

#[test]
fn xquery_syntax_stays_out_of_xpath() {
    for source in [
        "``[x]``",
        "(#local:x#){1}",
        "ordered {1}",
        "unordered {1}",
        "%Q{urn:a}x function(){1}",
        "declare context item := 1;.",
    ] {
        assert!(Query::xpath(source).is_err(), "{source}");
    }
}

#[test]
fn library_context_rules_and_import_namespace_are_independent() {
    for (library, expected) in [
        (
            "module namespace m='urn:lib';declare context item external := 2;",
            XQST0113,
        ),
        (
            "module namespace m='urn:lib';declare context item := 2;",
            XQST0113,
        ),
        (
            "module namespace m='urn:other';declare variable $m:v:=1;",
            XQST0059,
        ),
    ] {
        let mut sc = StaticContext::default();
        sc.register_module("urn:lib", "urn:source", library)
            .unwrap();
        assert_eq!(
            sc.compile(Language::XQuery, "import module 'urn:lib'; 1")
                .unwrap_err()
                .code,
            expected
        );
    }
}
