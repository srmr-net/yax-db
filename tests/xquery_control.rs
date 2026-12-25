use yax_db::query::{DynamicContext, ErrorCode::*, Item, Query};

fn check(source: &str, expected: &[&str]) {
    let query = Query::xquery(source).unwrap();
    let context = DynamicContext::default();
    for result in [
        query.evaluate(&context),
        query.evaluate_iter(&context).collect(),
    ] {
        let items = result.unwrap_or_else(|e| panic!("{source}: {e}"));
        assert_eq!(
            items.iter().map(Item::string_value).collect::<Vec<_>>(),
            expected,
            "{source}"
        );
    }
}

#[test]
fn switch_atomizes_and_stops_at_first_match() {
    check(
        r#"
        switch ("42") case 42 return error() case <n>42</n> case error() return 1 default return error(),
        switch (()) case () return 2 default return error(),
        switch (xs:double("NaN")) case xs:float("NaN") return 3 default return error(),
        switch ([4]) case 4 return 4 default return error(),
        switch ("x") case "z" return error() default return 5
    "#,
        &["1", "2", "3", "4", "5"],
    );
    for source in [
        "switch ((1,2)) case 1 return 0 default return 1",
        "switch (0) case (1,2) return 0 default return 1",
    ] {
        assert_eq!(
            Query::xquery(source)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            XPTY0004
        );
    }
}

#[test]
fn typeswitch_preserves_bindings_and_sequence_identity() {
    check(
        r#"let $x := <a/> return (
        typeswitch ($x) case $y as xs:string | element(a) return $x is $y
            case node() return error() default return error(),
        typeswitch ((1,2)) case $x as xs:integer+ return function(){sum($x)}() default return error(),
        typeswitch (()) case empty-sequence() return 4 default return error(),
        typeswitch ("other") case xs:integer return error() default $x return $x,
        name($x))"#,
        &["true", "3", "4", "other", "a"],
    );
}

#[test]
fn catch_discards_partial_results_and_preserves_custom_payload() {
    check(
        r#"declare namespace ex="urn:test";
        declare function local:fail($n) {error(QName("urn:test","ex:BAD"),"oops",($n, map{"n":7}))};
        let $node := <test/> return try { 1,2,local:fail($node) }
            catch err:* { error() }
            catch *:OTHER | ex:BAD {
                prefix-from-QName($err:code), local-name-from-QName($err:code),
                $err:description, $err:value[1] is $node, $err:value[2]?n,
                $err:line-number gt 0, $err:column-number gt 0, $err:additional
            } catch * { error() }"#,
        &["ex", "BAD", "oops", "true", "7", "true", "true"],
    );
    check(
        "try { try { 1 div 0 } catch * { error() } catch * { 0 } } catch err:FOER0000 { 1 }",
        &["1"],
    );
    check(
        "try { try { 1 div 0 } catch *:OTHER { 0 } } catch err:* { 2 }",
        &["2"],
    );
}

#[test]
fn lazy_errors_belong_to_their_binding_scope() {
    check(
        "try { let $x := (1, 1 div 0) return try { $x } catch * { 0 } } catch * { 1 }",
        &["1"],
    );
    check(
        "try { let $x := (1, 1 div 0) return $x } catch * { 2 }",
        &["2"],
    );
    check("let $x := error() return try { 3 } catch * { 0 }", &["3"]);
}

#[test]
fn static_errors_and_language_boundaries() {
    for source in [
        "switch (1) case 1 return 2 default return 3",
        "typeswitch (1) case item() return 2 default return 3",
        "try {1} catch * {0}",
    ] {
        assert!(Query::xpath(source).is_err());
    }
    for source in [
        "try {1}",
        "switch (0) default return 1",
        "typeswitch (1) case item() return 1 default $v as item() return $v",
    ] {
        assert_eq!(Query::xquery(source).unwrap_err().code, XPST0003);
    }
    for source in [
        "try { $missing } catch * { 0 }",
        "try { 1 } catch * { 0 }, $err:code",
        "typeswitch (1) case $v as item() return 1 default return $v",
    ] {
        assert_eq!(
            Query::xquery(source)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            XPST0008
        );
    }
}

#[test]
fn switch_uses_default_collation_and_streams_selected_branch() {
    check(
        r#"declare default collation "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive";
        head(switch ("HELLO") case "hello" return 1 to 10000000000 default return error())"#,
        &["1"],
    );
    check(
        "try { switch (1 to 10000000000) case 2 return 1 default return 2 } catch err:XPTY0004 { 3 }",
        &["3"],
    );
}

#[test]
fn nested_catches_shadow_and_restore_error_variables() {
    check(
        r#"try { error((), "outer", 1) } catch * {
        $err:value,
        try { error((), "inner", 2) } catch * { $err:value, $err:description },
        $err:description, $err:value
    }"#,
        &["1", "2", "inner", "outer", "1"],
    );
    check("try {} catch * {1}, try { error() } catch * {}", &[]);
}

#[test]
fn parentless_typeswitch_results_raise_catchable_document_errors() {
    check(
        r#"let $copy := typeswitch (<a/>) case $e as element() return element {node-name($e)} {} default return error()
        return (try { id("x", $copy) } catch err:FODC0001 { 1 },
                try { idref("x", $copy) } catch err:FODC0001 { 2 },
                try { element-with-id("x", $copy) } catch err:FODC0001 { 3 },
                empty(id("x",document {$copy})))"#,
        &["1", "2", "3", "true"],
    );
}
