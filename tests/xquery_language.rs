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

#[test]
fn global_initializers_see_later_globals_but_not_themselves() {
    use yax_db::query::QName;
    let q = Query::xquery(
        "declare variable $a := $b + 1;
        declare variable $b as xs:integer external := $c;
        declare variable $c := 3; ($a,$b,$c)",
    )
    .unwrap();
    let mut ctx = DynamicContext::default();
    assert_eq!(q.evaluate_xml(&ctx).unwrap(), "4 3 3");
    for local in ["a", "b", "c"] {
        ctx.bind(
            QName {
                uri: String::new(),
                local: local.into(),
            },
            vec![Item::Atomic(Atomic::Integer(9))],
        );
    }
    assert_eq!(q.evaluate_xml(&ctx).unwrap(), "10 9 3");
    assert_eq!(run("declare variable $x := let $x := 2 return $x; $x"), "2");
    assert_eq!(
        Query::xquery("declare variable $x := function(){$x}; 1")
            .unwrap_err()
            .code,
        XPST0008
    );
    assert_eq!(
        Query::xquery("declare variable $a := $b; declare variable $b := $a; $a")
            .unwrap()
            .evaluate(&ctx)
            .unwrap_err()
            .code,
        XQDY0054
    );
    assert_eq!(
        run("declare variable $a := $b; declare variable $b := <n/>; $a is $b"),
        "true"
    );
}

#[test]
fn quantified_bindings_check_each_visited_item() {
    assert_eq!(
        run("every $x as xs:integer in (1,2), $y as item()+ in $x satisfies $x eq $y"),
        "true"
    );
    let typed = "some $x as xs:integer in (1,'bad') satisfies $x eq 1";
    assert_eq!(run(typed), "true");
    assert!(Query::xpath(typed).is_err());
    assert_eq!(
        Query::xquery("every $x as xs:integer in (1,'bad') satisfies true()")
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_err()
            .code,
        XPTY0004
    );
}

#[test]
fn path_primaries_capture_the_step_focus() {
    assert_eq!(run("let $f := <b/>/name#0 return <a/>/$f()"), "b");
    assert_eq!(
        run("let $n := <b k='v'/> return ($n/map{1:@k}?1/string(), $n/[name()]?1, $n/42)"),
        "v b 42"
    );
    assert_eq!(run("let $n := <b><c/></b> return $n/c/(..)/name()"), "b");
    assert_eq!(run("string(<a>]]></a>)"), "]]&gt;");
}

#[test]
fn version_encoding_and_extension_options() {
    assert_eq!(
        run(
            r#"xquery version "3&#46;1" encoding "UTF&#45;8"; declare option Q{urn:test}hint "yes"; 1"#
        ),
        "1"
    );
    assert_eq!(run("xquery encoding 'ISO-8859-1'; 2"), "2");
    for (source, code) in [
        ("xquery version '9.0'; 1", XQST0031),
        ("xquery encoding '1bad'; 1", XQST0087),
        ("declare option unknown 'x'; 1", XQST0123),
    ] {
        assert_eq!(Query::xquery(source).unwrap_err().code, code);
    }
}

#[test]
fn flat_let_and_additive_chains_preserve_order() {
    let source = "let $x := 1 ".repeat(125) + "return 300" + &" - $x".repeat(125) + " eq 175";
    assert_eq!(run(&source), "true");
}

#[test]
fn validation_modes_and_wildcards_require_a_local_name() {
    for source in ["validate { <r/> }", "validate strict { <r/> }"] {
        assert_eq!(
            Query::xquery(source)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            XQDY0084
        );
    }
    assert_eq!(run("validate lax { <r/> }"), "<r/>");
    assert_eq!(run("validate type xs:string { <r/> }"), "<r/>");
    assert_eq!(run("<r><validate/></r>/validate/name()"), "validate");
    assert_eq!(
        Query::xpath("schema-element(*:*)").unwrap_err().code,
        XPST0003
    );
}

#[test]
fn lazy_recursive_arguments_detect_global_cycles() {
    let q = Query::xquery(
        "declare variable $a := local:f(1);
        declare function local:f($x) { local:f($a) }; $a",
    )
    .unwrap();
    assert_eq!(
        q.evaluate(&DynamicContext::default()).unwrap_err().code,
        XQDY0054
    );
}

#[test]
fn wildcard_map_entries_and_occurrence_indicators_do_not_form_qnames() {
    assert_eq!(run("<r><a>x</a></r> ! map{*:*}?x/name()"), "a");
    assert_eq!(run("declare variable $x as item()*:=3; $x"), "3");
}

#[test]
fn schema_import_diagnostics_precede_resolution() {
    for (declaration, code) in [
        ("namespace p := 'urn:test'", XPST0003),
        ("namespace p = ''", XQST0057),
        ("namespace xml = 'urn:test'", XQST0070),
        (
            "default element namespace 'http://www.w3.org/2000/xmlns/'",
            XQST0070,
        ),
        ("'urn:test' at 'a.xsd', '%gg'", XQST0046),
        ("'urn:test' at 'a.xsd',", XPST0003),
        ("namespace p = 'urn:test' at 'a.xsd', 'b.xsd'", XQST0059),
        ("default element namespace 'urn:test'", XQST0059),
        ("''", XQST0059),
    ] {
        let source = format!("import schema {declaration}; 1");
        assert_eq!(Query::xquery(&source).unwrap_err().code, code, "{source}");
    }
}

// QT4 uses 4.0 shorthand or XQuery declarations in several 3.1 cases.
// Exercise the same operations with 3.1 syntax without rewriting the catalog.
#[test]
fn qt4_operations_in_standard_31_syntax() {
    for maps in ["()", "(map{'a':1}, map{'a':2})"] {
        let source = format!("map:merge({maps}, map{{'duplicates':'use-none'}})");
        for q in [Query::xpath(&source), Query::xquery(&source)] {
            let err = q.unwrap().evaluate(&DynamicContext::default()).unwrap_err();
            assert!(matches!(err.code, XPTY0004 | FOJS0005), "{err}");
        }
    }
    for body in ["name#0", "42!name#0"] {
        assert_eq!(
            run(&format!(
                "let $f := function($x){{{body}}} return function-arity($f)"
            )),
            "1"
        );
    }
    for (source, expected) in [
        (
            "let $f := function($x as xs:integer) as xs:integer {$x + 1} return deep-equal((1,2,$f), (1,2,$f))",
            FOTY0015,
        ),
        (
            "let $f := function($x) {if ($x) then xs:duration('P2M') else xs:yearMonthDuration('P2M')} return $f(true()) div 2",
            XPTY0004,
        ),
        (
            "let $f := function($x) {if ($x) then xs:duration('P1M') else xs:dayTimeDuration('P1D')} return $f(true()) div 2",
            XPTY0004,
        ),
    ] {
        let err = Query::xpath(source)
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_err();
        assert_eq!(err.code, expected, "{source}");
    }
}

#[test]
fn physical_line_endings_are_normalized_before_character_references() {
    assert_eq!(
        run("string-to-codepoints('a\r\nb\rc&#13;&#xA;')"),
        "97 10 98 10 99 13 10"
    );
    assert_eq!(
        run("string-to-codepoints('&#x10000;&#x10FFFF;')"),
        "65536 1114111"
    );
    for reference in [
        "&#0;",
        "&#x1F;",
        "&#xD800;",
        "&#xFFFE;",
        "&#65535;",
        "&#x110000;",
        "&#999999999999999;",
    ] {
        for source in [format!("'{reference}'"), format!("<e>{reference}</e>")] {
            assert_eq!(
                Query::xquery(&source).unwrap_err().code,
                XQST0090,
                "{source}"
            );
        }
    }
    for source in ["'&#xZZ;'", "'&unknown;'", "'&#-1;'"] {
        assert_eq!(
            Query::xquery(source).unwrap_err().code,
            XPST0003,
            "{source}"
        );
    }
}

#[test]
fn language_inheritance_stops_at_the_visible_root() {
    assert_eq!(
        run(
            r#"let $e := <e xml:lang="fr-CA"><a x="1"/><b xml:lang="en"/></e>
        return (lang("fr",attribute xml:lang {"fr"}),lang("fr",$e/a/@x),lang("fr",$e/b))"#
        ),
        "false true false"
    );
}

#[test]
fn intermediate_path_steps_and_final_steps_report_distinct_errors() {
    for (suffix, code) in [("", XPTY0018), ("/a", XPTY0019), ("//a", XPTY0019)] {
        let source = format!("<r><a/><a/></r>/a/(if (position() eq 1) then 1 else .){suffix}");
        assert_eq!(
            Query::xquery(&source)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            code
        );
    }
}

#[test]
fn general_comparison_resolves_untyped_qnames_in_static_context() {
    assert_eq!(
        run(
            r#"declare namespace a = "urn:t"; declare namespace b = "urn:t";
      let $x := xs:untypedAtomic("a:n"), $y := xs:QName("b:n") return ($x = $y, $y = $x, $x != $y)"#
        ),
        "true true false"
    );
    assert_eq!(
        run("try {xs:QName('fn:f') = xs:untypedAtomic('missing:f')} catch err:FONS0004 {true()}"),
        "true"
    );
}

#[test]
fn invalid_xml_base_percent_escape_is_a_lexical_error() {
    assert_eq!(
        run(r#"try {base-uri(<e xml:base="%gg"/>)} catch err:FORG0001 {true()}"#),
        "true"
    );
    assert_eq!(
        run(r#"base-uri(<e xml:base="https://example.org/a%20b"/>)"#),
        "https://example.org/a%20b"
    );
}

#[test]
fn invalid_source_characters_and_expanded_name_references_are_distinct() {
    for source in ["'\0'", "(: \u{FFFF} :) 1", "'\u{FFFE}'"] {
        assert_eq!(Query::xquery(source).unwrap_err().code, XPST0003);
    }
    assert_eq!(
        Query::xquery("Q{urn:&#xD800;}n").unwrap_err().code,
        XQST0090
    );
}
