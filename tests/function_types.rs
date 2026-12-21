use yax_db::query::{Atomic, DynamicContext, ErrorCode::*, Item, Query};

fn check(expr: &str, expected: &[&str]) {
    for q in [Query::xpath(expr), Query::xquery(expr)] {
        let values = q
            .unwrap_or_else(|e| panic!("{expr}: {e}"))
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
fn parameter_and_result_variance_and_cardinality() {
    check(
        "let $f := function($x as xs:decimal*) as xs:integer {error()} return (
        $f instance of function(xs:integer) as xs:decimal?,
        $f instance of function(empty-sequence()) as item()+,
        $f instance of function(xs:numeric) as xs:integer,
        $f instance of function(xs:integer) as xs:byte,
        $f instance of function() as xs:integer,
        $f instance of function(xs:integer+) as empty-sequence())",
        &["true", "true", "false", "false", "false", "false"],
    );
    check(
        "function() as empty-sequence() {} instance of function() as item()?,
        function($x){1} instance of function(xs:integer) as xs:integer,
        function($x as node()+) as element(a){error()} instance of function(element(b)) as node(),
        function($x as element(a)){()} instance of function(element()) as item()*",
        &["true", "false", "true", "false"],
    );
}

#[test]
fn typed_tests_cover_builtin_constructor_partial_and_nested_signatures() {
    check(
        "count#1 instance of function(item()*) as xs:integer,
      upper-case#1 instance of function(xs:string) as xs:string,
      xs:integer#1 instance of function(xs:string?) as xs:decimal?,
      substring(?, 2) instance of function(xs:string?) as xs:string,
      concat(?, '-', ?) instance of function(xs:string, xs:integer) as xs:string,
      (true#0,false#0) instance of (function() as xs:boolean)+,
      (true#0 treat as function() as xs:boolean)(),
      concat#123456 instance of function() as item()*",
        &[
            "true", "true", "true", "true", "true", "true", "true", "false",
        ],
    );
    check(
        "function($f as function(xs:integer) as item()*) as function() as xs:integer {error()}
        instance of function(function(item()) as xs:string) as function() as xs:decimal",
        &["true"],
    );
}

#[test]
fn coercion_is_lazy_and_preserves_name_and_environment() {
    check("function($f as function(xs:integer) as xs:string){42}(function($s as xs:string){1}),
        function($f as function(xs:string) as item()*){function-name($f) eq xs:QName('fn:upper-case')}(upper-case#1),
        function($f as function(xs:string) as item()*){$f instance of function(xs:string?) as xs:string}(upper-case#1)",
        &["42","true","false"]);
    check(
        "let $n := 5, $f := function() as function(xs:integer) as xs:double {function($x){$x+$n}}()
        return ($f(2),$f(2) instance of xs:double,empty(function-name($f)))",
        &["7", "true", "true"],
    );
}

#[test]
fn coercion_converts_each_argument_and_result_at_the_correct_boundary() {
    check(
        "function($f as function(xs:double) as xs:boolean){$f(1)}
        (function($v){$v instance of xs:double}),
        function($f as function(xs:integer) as xs:boolean){$f(2)}
        (function($v as xs:double){$v instance of xs:double}),
        function($fs as (function() as xs:double)+){$fs ! .()}
        ((function(){1}, function(){2}))",
        &["true", "true", "1", "2"],
    );
    let result = Query::xpath("function() as function() as xs:double {function(){3}}")
        .unwrap()
        .evaluate(&DynamicContext::default())
        .unwrap();
    let [Item::Function(make)] = result.as_slice() else {
        panic!()
    };
    let returned = make.invoke(vec![]).unwrap();
    let [Item::Function(f)] = returned.as_slice() else {
        panic!()
    };
    assert_eq!(
        f.invoke(vec![]).unwrap(),
        [Item::Atomic(Atomic::Double(3.0))]
    );
}

#[test]
fn arity_type_and_invocation_errors_are_distinct() {
    for (expr, code) in [
        ("count#1 treat as function() as xs:integer", XPDY0050),
        (
            "function($f as function() as item()*){1}(count#1)",
            XPTY0004,
        ),
        ("function($f as function() as item()*){1}(3)", XPTY0004),
        (
            "function($f as function(xs:integer) as item()*){$f('s')}(function($x){$x})",
            XPTY0004,
        ),
        (
            "function($f as function(xs:integer) as item()*){$f(1)}(function($s as xs:string){$s})",
            XPTY0004,
        ),
        (
            "function($f as function() as xs:integer){$f()}(function(){'wrong'})",
            XPTY0004,
        ),
        (
            "function($f as function() as xs:integer){$f()}(function(){error()})",
            FOER0000,
        ),
    ] {
        let error = Query::xpath(expr)
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_err();
        assert_eq!(error.code, code, "{expr}");
    }
    for expr in [
        "1 instance of function()",
        "1 instance of function(xs:int,) as item()",
        "1 instance of function(*,xs:int) as item()",
    ] {
        assert_eq!(Query::xpath(expr).unwrap_err().code, XPST0003, "{expr}");
    }
}

#[test]
fn nested_node_annotations_and_empty_types() {
    check("function() as element(a,xs:int) {error()} instance of function() as element(*,xs:integer?),
        function() as element(a,xs:int?) {error()} instance of function() as element(a,xs:int),
        function() as document-node(element(a)) {error()} instance of function() as document-node(element()),
        function() as xs:error? {()} instance of function() as empty-sequence(),
        function() as xs:error {error()} instance of function() as xs:integer",
        &["true","false","true","true","true"]);
}

#[test]
fn standalone_type_checks_use_static_namespaces() {
    let mut sc = yax_db::query::StaticContext::default();
    sc.namespace("s", "http://www.w3.org/2001/XMLSchema");
    let values = Query::xpath("count#1")
        .unwrap()
        .evaluate(&DynamicContext::default())
        .unwrap();
    assert!(
        sc.matches_type(&values, "function(item()*) as s:integer")
            .unwrap()
    );
    assert_eq!(
        sc.matches_type(&values, "function(*) or true()")
            .unwrap_err()
            .code,
        XPST0003
    );
    let nested = format!("{}item()", "function() as ".repeat(80));
    assert_eq!(
        sc.matches_type(&values, &nested).unwrap_err().code,
        Unsupported
    );
}
