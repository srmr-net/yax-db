use yax_db::{
    Document,
    query::{Atomic, DynamicContext, ErrorCode::*, Item, Language, QName, Query, StaticContext},
};

fn check(source: &str, expected: &[&str]) {
    for query in [Query::xpath(source), Query::xquery(source)] {
        let values = query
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
fn lookup_by_expanded_name_and_exact_arity() {
    check("function-lookup(QName('http://www.w3.org/2005/xpath-functions','alias:concat'),3)('a','b','c'),
      function-lookup(xs:QName('xs:integer'),1)('41') + 1,
      function-lookup(function-name(upper-case#1),1)('abc'),
      empty(function-lookup(xs:QName('fn:count'),2)),
      empty(function-lookup(xs:QName('fn:count'),-1)),
      empty(function-lookup(QName('urn:other','count'),1)),
      empty(function-lookup(xs:QName('fn:missing'),0)),
      empty(function-lookup(QName((),'count'),1))",
      &["abc","42","ABC","true","true","true","true","true"]);
}

#[test]
fn lookup_retains_context_across_dynamic_calls() {
    let mut sc = StaticContext::default();
    sc.namespace("p", "urn:test");
    sc.set_default_collation(
        "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive",
    )
    .unwrap();
    let mut ctx = DynamicContext::default();
    ctx.set_focus(Item::Atomic(Atomic::Integer(99)), 2, 3)
        .unwrap();
    let lookup = sc
        .compile(Language::XPath, "function-lookup#2")
        .unwrap()
        .evaluate(&ctx)
        .unwrap();
    let mut other = DynamicContext::default();
    other.bind(
        QName {
            uri: String::new(),
            local: "get".into(),
        },
        lookup,
    );
    let values = Query::xpath(
        "$get(xs:QName('fn:position'),0)(), $get(xs:QName('fn:last'),0)(),
        $get(xs:QName('fn:compare'),2)('A','a'),$get(xs:QName('xs:QName'),1)('p:n')",
    )
    .unwrap()
    .evaluate(&other)
    .unwrap();
    assert_eq!(
        values.iter().map(Item::string_value).collect::<Vec<_>>(),
        ["2", "3", "0", "p:n"]
    );
    assert!(
        matches!(values[3].atomize().unwrap().primitive(),Atomic::QName(n) if n.uri=="urn:test")
    );
}

#[test]
fn mapping_preserves_order_and_flattens_results() {
    check(
        "let $n := 3 return for-each((1,2,3),function($x){if ($x eq 2) then () else ($x,$x*$n)})",
        &["1", "3", "3", "9"],
    );
    check(
        "for-each#2(('a','b'),upper-case#1),
       for-each-pair((1,2,3),('a','b'),function($x,$y){($y,$x)}),
       for-each-pair(('a'),('1','2'),concat#2),
       for-each-pair((),1,function($x,$y){error()}),
       for-each(?,concat('id-',?))((3,4))",
        &["A", "B", "a", "1", "b", "2", "a1", "id-3", "id-4"],
    );
}

#[test]
fn filter_keeps_original_nodes_and_requires_booleans() {
    let doc = Document::from_xml("<r><n>1</n><n>2</n><n>3</n></r>").unwrap();
    let values = doc
        .query_typed(
            "filter(/r/n,function($v as xs:integer){$v eq 2}) is /r/n[2],
        for-each(/r/n,xs:integer#1),filter((1,2,3),function($v){xs:untypedAtomic('true')})",
        )
        .unwrap();
    assert_eq!(
        values.iter().map(Item::string_value).collect::<Vec<_>>(),
        ["true", "1", "2", "3", "1", "2", "3"]
    );
}

#[test]
fn folds_use_sequence_accumulators_and_opposite_argument_order() {
    check(
        "fold-left(1 to 3,0,function($acc,$x){$acc - $x}),
        fold-right(1 to 3,0,function($x,$acc){$x - $acc}),
        fold-left(1 to 3,(),function($acc,$x){$x,$acc}),
        fold-right(1 to 3,(),function($x,$acc){$x,$acc}),
        fold-left((),(5,6),function($a,$b){error()}),
        fold-right((),(7,8),function($a,$b){error()})",
        &["-6", "2", "3", "2", "1", "1", "2", "3", "5", "6", "7", "8"],
    );
    check(
        "fold-left(1 to 2000,0,function($acc,$x){$acc+$x})",
        &["2001000"],
    );
}

#[test]
fn higher_order_signatures_and_nested_lookup() {
    check("filter#2 instance of function(item()*,function(item()) as xs:boolean) as item()*,
        fold-right#3 instance of function(item()*,item()*,function(item(),item()*) as item()*) as item()*,
        function-lookup#2 instance of function(xs:QName,xs:integer) as function(*)?,
        function-lookup(xs:QName('fn:for-each'),2)(('A','B'),lower-case#1),
        for-each((1,2),function($x){fold-left(1 to $x,0,function($a,$b){$a+$b})})",
        &["true","true","true","a","b","1","3"]);
}

#[test]
fn bad_callbacks_and_lookup_arguments_report_standard_errors() {
    for (expr, code) in [
        ("for-each((),true#0)", XPTY0004),
        ("filter((),())", XPTY0004),
        ("fold-right((),0,count#1)", XPTY0004),
        ("for-each-pair((),(),1)", XPTY0004),
        ("filter(1,function($x){1})", XPTY0004),
        ("filter(1,function($x){()})", XPTY0004),
        ("filter(1,function($x){true(),false()})", XPTY0004),
        ("for-each(1,function($x){error()})", FOER0000),
        ("for-each(1,function($x){position()})", XPDY0002),
        ("function-lookup('fn:true',0)", XPTY0004),
        ("function-lookup(xs:untypedAtomic('fn:true'),0)", XPTY0117),
        ("function-lookup(xs:QName('fn:true'),())", XPTY0004),
        ("QName((),'p:x')", FOCA0002),
        ("QName('urn:p','a:b:c')", FOCA0002),
    ] {
        let e = Query::xpath(expr)
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_err();
        assert_eq!(e.code, code, "{expr}");
    }
    for expr in [
        "filter(1)",
        "for-each#1",
        "fold-left#2",
        "fold-right#4",
        "for-each-pair#2",
        "function-lookup#1",
    ] {
        assert_eq!(Query::xpath(expr).unwrap_err().code, XPST0017, "{expr}");
    }
}
