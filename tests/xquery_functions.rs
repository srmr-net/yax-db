use yax_db::{
    Document,
    query::{DynamicContext, ErrorCode::*, Item, Query},
};

fn check(source: &str, expected: &str) {
    let query = Query::xquery(source).unwrap();
    assert_eq!(
        query.evaluate_xml(&DynamicContext::default()).unwrap(),
        expected,
        "{source}"
    );
}

#[test]
fn recursive_forward_calls_resolve_by_expanded_name_and_arity() {
    check(
        "declare namespace a='urn:m'; declare namespace b='urn:m';
        declare function a:even($n as xs:integer) as xs:boolean {
            if ($n eq 0) then true() else b:odd($n - 1)
        };
        declare function a:odd($n) { if ($n eq 0) then false() else a:even($n - 1) };
        declare function b:even() { b:even(100) };
        (a:even(), 7 => b:even(), a:odd(3))",
        "true false true",
    );
    check(
        "declare default function namespace 'urn:m';
           declare function twice($x) { $x + $x };
           (twice(4),Q{urn:m}twice(5),fn:count((1,2)))",
        "8 10 2",
    );
}

#[test]
fn declared_functions_are_first_class_and_keep_module_scope() {
    check("declare variable $n := 2;
        declare function local:add($x as xs:integer, $y as xs:integer) as xs:integer { $x + $y + $n };
        let $n := 100, $f := local:add(?,1), $g := function-lookup(xs:QName('local:add'),2)
        return (for-each((1,2),$f),$g(1,2),function-name(local:add#2) eq xs:QName('local:add'),
          empty(function-lookup(xs:QName('local:add'),1)))","4 5 5 true true");
    let result = Query::xquery(
        "declare function local:f(){ local:g() };
        declare function local:g(){ 42 }; local:f#0",
    )
    .unwrap()
    .evaluate(&DynamicContext::default())
    .unwrap();
    let Item::Function(f) = &result[0] else {
        panic!()
    };
    assert_eq!(f.invoke(vec![]).unwrap()[0].string_value(), "42");
}

#[test]
fn globals_can_call_later_functions_and_reference_later_globals() {
    check(
        "declare variable $f := local:g#0; declare function local:g(){$x};
           declare variable $x := <x/>; $f() is $x",
        "true",
    );
    check(
        "declare variable $f := local:add#1;
        declare function local:add($x) { $x + $n };
        declare variable $n := function-arity($f);
        $f(4)",
        "5",
    );
    check(
        "declare variable $n := local:constant();
        declare function local:constant() { 7 };
        declare function local:get() { $n };
        let $n := 9 return (local:get(), $n)",
        "7 9",
    );
}

#[test]
fn functions_convert_types_preserve_nodes_and_stream_arguments() {
    let doc = Document::from_xml("<r><n>7</n></r>").unwrap();
    let query = Query::xquery(
        "declare function local:inc($n as xs:integer) as xs:double { $n + 1 };
        declare function local:id($n as node()) as node() { $n };
        <out same='{local:id(/r/n) is /r/n}'>{local:inc(/r/n) instance of xs:double}</out>",
    )
    .unwrap();
    assert_eq!(
        query.evaluate_xml(&DynamicContext::document(&doc)).unwrap(),
        r#"<out same="true">true</out>"#
    );
    check(
        "declare function local:values($xs as xs:integer*) as xs:integer* { $xs };
           head(local:values(1 to 100000000))",
        "1",
    );
}

#[test]
fn invalid_declarations_and_unresolved_calls_are_static_errors() {
    for (source, code) in [
        (
            "declare function local:f() {1}; declare function local:f() {2}; 0",
            XQST0034,
        ),
        ("declare function local:f($a,$a){1}; 0", XQST0039),
        ("declare function fn:count($x){1}; 0", XQST0045),
        ("declare function Q{}f(){1}; 0", XQST0060),
        (
            "declare default function namespace 'u'; declare function item(){1}; 0",
            XPST0003,
        ),
        ("declare function local:f(){local:absent()}; 0", XPST0017),
        (
            "declare function local:f(){1}; <out>{local:f(1)}</out>",
            XPST0017,
        ),
        ("declare function local:f(){1}; local:f#1", XPST0017),
    ] {
        assert_eq!(Query::xquery(source).unwrap_err().code, code, "{source}");
    }
    assert!(Query::xpath("declare function local:f(){1}; local:f()").is_err());
}

#[test]
fn invalid_calls_fail_without_borrowing_caller_focus_or_locals() {
    let doc = Document::from_xml("<r/>").unwrap();
    for (source, code) in [
        (
            "declare function local:f($x as xs:integer){$x}; local:f('1')",
            XPTY0004,
        ),
        (
            "declare function local:f() as xs:integer {()}; local:f()",
            XPTY0004,
        ),
        ("declare function local:f(){.}; local:f()", XPDY0002),
        ("declare function local:f(){e}; <e/>/local:f()/1", XPDY0002),
        (
            "declare function local:f(){$x}; let $x := 2 return local:f()",
            XPST0008,
        ),
        (
            "declare function local:f(){local:f()}; local:f()",
            Unsupported,
        ),
        (
            "declare variable $n := local:f(); declare function local:f(){$n}; $n",
            XQDY0054,
        ),
    ] {
        let err = Query::xquery(source)
            .unwrap()
            .evaluate(&DynamicContext::document(&doc))
            .unwrap_err();
        assert_eq!(err.code, code, "{source}: {err}");
    }
}

#[test]
fn tail_calls_reuse_frames_for_accumulators_and_mutual_recursion() {
    check(
        "declare function local:sum($n, $total) {
            if ($n eq 0) then $total else local:sum($n - 1, $total + $n)
        }; local:sum(10000, 0)",
        "50005000",
    );
    check(
        "declare function local:even($n as xs:integer) as xs:boolean {
            let $next := $n - 1
            return if ($n eq 0) then true() else $next => local:odd()
         };
         declare function local:odd($n as xs:integer) as xs:boolean {
            if ($n eq 0) then false() else local:even($n - 1)
         };
         for-each((1000,1001), local:even#1)",
        "true false",
    );
}

#[test]
fn tail_sequence_prefixes_are_lazy_and_preserve_result_types() {
    check(
        "declare function local:down($n as xs:integer) as xs:integer* {
            if ($n eq 0) then () else ($n, local:down($n - 1))
         };
         (sum(local:down(1000)), head(local:down(1000000000)))",
        "500500 1000000000",
    );
    check(
        "declare function local:prefix($n as xs:integer) {
            ($n, local:prefix(error()))
         }; head(local:prefix(42))",
        "42",
    );
    for source in [
        "declare function local:f($x as xs:integer){local:f('wrong')}; local:f(1)",
        "declare function local:f($n) as xs:integer {
            if ($n eq 0) then 'bad' else local:f($n - 1)
         }; local:f(500)",
        "declare function local:f($n) as xs:integer {local:g($n)};
         declare function local:g($n) {'bad'}; local:f(1)",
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
fn non_tail_calls_keep_the_recursion_guard() {
    let q = Query::xquery(
        "declare function local:f($n as xs:integer) {
            if ($n eq 0) then 0 else 1 + local:f($n - 1)
        }; local:f(500)",
    )
    .unwrap();
    assert_eq!(
        q.evaluate(&DynamicContext::default()).unwrap_err().code,
        Unsupported
    );
}
