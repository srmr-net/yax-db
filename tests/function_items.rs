use yax_db::{
    Document,
    query::{
        Atomic, DynamicContext, ErrorCode::*, ErrorPhase, Item, Language, QName, Query,
        StaticContext,
    },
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
fn references_are_values_and_postfix_calls_compose() {
    check("let $f := fn:upper-case#1 return $f('abc')", &["ABC"]);
    check(
        "(lower-case#1, upper-case#1)[2]('a'),
        (if (true()) then count#1 else sum#1)((1,2,3)),
        head#1((concat#3,upper-case#1))('a','b','c'),
        reverse#1((1,2,3))[1], true#0(), xs:integer#1('42') + 1,
        Q{http://www.w3.org/2005/xpath-functions}count#1(())",
        &["A", "3", "abc", "3", "true", "43", "0"],
    );
}

#[test]
fn function_types_and_introspection() {
    check(
        "true#0 instance of function(*), (true#0,count#1) instance of function(*)+,
        true#0 instance of map(*), true#0 instance of array(*),
        count#1 instance of xs:anyAtomicType, (true#0 treat as function(*))(),
        function-arity#1(concat#4), function-name(xs:integer#1) eq xs:QName('xs:integer')",
        &[
            "true", "true", "false", "false", "false", "true", "4", "true",
        ],
    );
}

#[test]
fn captured_context_survives_rebinding() {
    let mut sc = StaticContext::default();
    sc.namespace("p", "urn:captured");
    sc.set_default_collation(
        "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive",
    )
    .unwrap();
    let mut original = DynamicContext::default();
    original
        .set_focus(Item::Atomic(Atomic::String("start".into())), 2, 3)
        .unwrap();
    let values = sc
        .compile(
            Language::XPath,
            "(position#0,last#0,string#0,xs:QName#1,compare#2)",
        )
        .unwrap()
        .evaluate(&original)
        .unwrap();
    let Item::Function(f) = &values[0] else {
        panic!()
    };
    assert_eq!(f.name().unwrap().local, "position");
    assert_eq!(f.arity(), 0);
    assert_eq!(
        f.invoke(vec![]).unwrap(),
        [Item::Atomic(Atomic::Integer(2))]
    );
    assert_eq!(f.invoke(vec![vec![]]), Err(XPTY0004));
    assert_eq!(values[0].atomize(), Err(FOTY0013));
    let mut ctx = DynamicContext::default();
    ctx.bind(
        QName {
            uri: String::new(),
            local: "f".into(),
        },
        values,
    );
    let items = Query::xquery("$f[1](),$f[2](),$f[3](),$f[4]('p:n'),$f[5]('A','a')")
        .unwrap()
        .evaluate(&ctx)
        .unwrap();
    assert_eq!(
        items.iter().map(Item::string_value).collect::<Vec<_>>(),
        ["2", "3", "start", "p:n", "0"]
    );
    assert!(
        matches!(items[3].atomize().unwrap().primitive(), Atomic::QName(q) if q.uri == "urn:captured")
    );
}

#[test]
fn stored_nodes_pass_through_dynamic_calls() {
    let doc = Document::from_xml("<r><n>12</n><n>34</n></r>").unwrap();
    let items = doc
        .query_typed("head#1(/r/n) is /r/n[1], /r/n ! xs:integer#1(.)")
        .unwrap();
    assert_eq!(
        items.iter().map(Item::string_value).collect::<Vec<_>>(),
        ["true", "12", "34"]
    );
}

#[test]
fn reference_errors_are_static() {
    for (expr, code) in [
        ("count#0", XPST0017),
        ("xs:string#2", XPST0017),
        ("Q{urn:missing}f#1", XPST0017),
        ("p:f#1", XPST0081),
        ("if#1", XPST0003),
        ("count#", XPST0003),
        ("count#-1", XPST0003),
        ("count#1.0", XPST0003),
        ("Q{http://www.w3.org/2000/xmlns/}name#0", XQST0070),
    ] {
        let error = Query::xpath(expr).unwrap_err();
        assert_eq!(
            (error.code, error.phase),
            (code, ErrorPhase::Static),
            "{expr}"
        );
    }
}

#[test]
fn invocation_and_conversion_errors_are_dynamic() {
    for (expr, code) in [
        ("count#1()", XPTY0004),
        ("()()", XPTY0004),
        ("42()", XPTY0004),
        ("(true#0,false#0)()", XPTY0004),
        ("function-arity(1)", XPTY0004),
        ("position#0()", XPDY0002),
        ("data(count#1)", FOTY0013),
        ("count#1 = 1", FOTY0013),
        ("xs:string#1(true#0)", FOTY0013),
        ("string(count#1)", FOTY0014),
        ("boolean(count#1)", FORG0006),
        ("deep-equal(true#0,true#0)", FOTY0015),
    ] {
        let error = Query::xpath(expr)
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_err();
        assert_eq!(
            (error.code, error.phase),
            (code, ErrorPhase::Dynamic),
            "{expr}"
        );
    }
}

#[test]
fn inline_functions_capture_lexical_variables() {
    check(
        "let $x := 7 return let $f := function($y) { $x + $y } return let $x := 90 return $f(2)",
        &["9"],
    );
    check(
        "function($x){function($y){$x * $y}}(6)(7),
        function($f as function(*), $x){$f($x)}(upper-case#1,'abc'),
        function($x){function($x){$x}}(1)(2),
        function(){1,2}(),empty(function(){}()),empty(function-name(function(){})),
        function-arity(function($a,$b){$a})",
        &["42", "ABC", "2", "1", "2", "true", "true", "2"],
    );
}

#[test]
fn partial_calls_capture_values_and_keep_holes_in_order() {
    check(
        "concat(?, '-', ?)('a','b'), concat#4(?, 'b', ?, ?)(?, 'c', ?)('a','d'),
        xs:integer(?)('12'),function($x,$y){$x - $y}(?, 2)(5),
        function-arity(substring(?,2,?)),empty(function-name(count(?))),
        insert-before((1,4),2,?)((2,3))",
        &["a-b", "abcd", "12", "3", "2", "true", "1", "2", "3", "4"],
    );
    check(
        "let $x := 'a' return let $p := concat($x, ?) return let $x := 'b' return ($p('1'),$p('2'))",
        &["a1", "a2"],
    );
}

#[test]
fn closure_outlives_query_and_external_bindings() {
    let x = QName {
        uri: String::new(),
        local: "x".into(),
    };
    let mut ctx = DynamicContext::default();
    ctx.bind(x.clone(), vec![Item::Atomic(Atomic::Integer(3))]);
    let items = Query::xpath("let $y := 4 return function($z){$x+$y+$z}")
        .unwrap()
        .evaluate(&ctx)
        .unwrap();
    ctx.bind(x, vec![]);
    drop(ctx);
    let Item::Function(f) = &items[0] else {
        panic!()
    };
    assert_eq!(f.name(), None);
    assert_eq!(
        f.invoke(vec![vec![Item::Atomic(Atomic::Integer(5))]])
            .unwrap(),
        [Item::Atomic(Atomic::Integer(12))]
    );
}

#[test]
fn inline_conversion_and_absent_focus() {
    let doc = Document::from_xml("<r n='41'/>").unwrap();
    let values = doc
        .query_typed(
            "function($n as xs:integer) as xs:double {$n+1}(/r/@n),
        function($n as element(r)) as element(r) {$n}(/r) is /r,
        function($x as xs:integer*) as xs:integer* {$x}((1,2))",
        )
        .unwrap();
    assert_eq!(values[0], Item::Atomic(Atomic::Double(42.0)));
    assert_eq!(values.len(), 4);
    for expr in [
        "function(){.}()",
        "function(){position()}()",
        "function(){last()}()",
    ] {
        assert_eq!(doc.query_typed(expr).unwrap_err().code, XPDY0002);
    }
    check(
        "let $fs := ('a','b') ! concat(.,?) return ($fs[1]('1'),$fs[2]('2'))",
        &["a1", "b2"],
    );
}

#[test]
fn inline_errors_and_bounded_recursion() {
    assert_eq!(
        Query::xpath("function($x, $x){$x}").unwrap_err().code,
        XQST0039
    );
    for source in [
        "function($x as xs:integer){$x}('1')",
        "function() as xs:string {1}()",
        "function($x as item()){$x}(())",
        "concat(?, 'x')()",
        "function($x){$x}(?,?)",
    ] {
        assert_eq!(
            Query::xpath(source)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            XPTY0004,
            "{source}"
        );
    }
    check(
        "let $f := function($self,$n){if ($n eq 0) then 1 else $n * $self($self,$n - 1)} return $f($f,5)",
        &["120"],
    );
    let q = Query::xpath("let $f := function($self){$self($self)} return $f($f)").unwrap();
    assert_eq!(
        q.evaluate(&DynamicContext::default()).unwrap_err().code,
        Unsupported
    );
}

#[test]
fn lexical_bindings_share_sequences_and_shadow_in_order() {
    check(
        "let $items := 1 to 10000, $fs := (1 to 100) ! function(){count($items)}, $items := () return ($fs[1](),$fs[100](),count($items))",
        &["10000", "10000", "0"],
    );
    check(
        "let $x := 5, $make := function($y){function($z){$x+$y+$z}}, $x := 15 return $make(2)(3)",
        &["10"],
    );
}

#[test]
fn fixed_arguments_are_evaluated_at_binding_time() {
    check("let $f := concat(error(),?) return 42", &["42"]);
    let error = Query::xpath("let $f := concat(error(),?) return function-arity($f)")
        .unwrap()
        .evaluate(&DynamicContext::default())
        .unwrap_err();
    assert_eq!(error.code, FOER0000);
    check(
        "function($x as xs:double*) as xs:double {sum($x,0e0)}((1,xs:float(0.25),0.5))",
        &["1.75"],
    );
    check(
        "function($x as xs:string?){empty($x)}(()),function($x as xs:string){$x}(xs:anyURI('abc'))",
        &["true", "abc"],
    );
}
