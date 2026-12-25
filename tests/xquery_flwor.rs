use yax_db::{
    Document,
    query::{DynamicContext, ErrorCode, Item, Query},
};

fn check(source: &str, expected: &[&str]) {
    let query = Query::xquery(source).unwrap();
    let values = query.evaluate(&DynamicContext::default()).unwrap();
    assert_eq!(
        values.iter().map(Item::string_value).collect::<Vec<_>>(),
        expected,
        "{source}"
    );
}

#[test]
fn chained_clauses_preserve_tuple_order_and_sequence_boundaries() {
    check(
        "let $xs := (2, 1), $base := 10
         for $x in $xs
         let $ys := 1 to $x
         for $y in $ys, $z in (0, 1)
         let $n := $base * $x + $y
         return $n * 10 + $z",
        &["210", "211", "220", "221", "110", "111"],
    );
    check(
        "for $i in (1,2) for $j in (3,4) return ($i,$j), 5",
        &["1", "3", "1", "4", "2", "3", "2", "4", "5"],
    );
    check("let $xs := () let $n := count($xs) return $n", &["0"]);
    check("for $x in () let $y := error() for $z in $y return $z", &[]);
}

#[test]
fn shadowing_uses_the_previous_binding_and_closures_capture_each_tuple() {
    check(
        "let $x := (1,2) for $x in $x
         let $f := function() { $x }
         let $x := $x + 10
         for $x in ($x, $x + 10)
         return ($f(), $x)",
        &["1", "11", "1", "21", "2", "12", "2", "22"],
    );
    check(
        "let $v := 5 return ((for $v in 1 to 2 let $v := $v + 1 return $v), $v)",
        &["2", "3", "5"],
    );
}

#[test]
fn chained_clauses_read_stored_nodes_and_construct_xml() {
    let doc = Document::from_xml("<r><g><n>A</n><n>B</n></g><g/><g><n>C</n></g></r>").unwrap();
    let query = Query::xquery(
        r#"serialize(<out>{
        for $group in /r/g
        let $nodes := $group/n
        for $node in $nodes
        let $label := string($node)
        return <entry size="{count($nodes)}">{$label}</entry>
    }</out>)"#,
    )
    .unwrap();
    let items = query.evaluate(&DynamicContext::document(&doc)).unwrap();
    assert_eq!(
        items[0].string_value(),
        r#"<out><entry size="2">A</entry><entry size="2">B</entry><entry size="1">C</entry></out>"#
    );
}

#[test]
fn chained_iteration_is_lazy_and_propagates_late_errors() {
    let q = Query::xquery(
        "let $xs := 1 to 1000000000 for $x in $xs
        let $ys := if ($x = 2) then error() else ($x, -$x)
        for $y in $ys return $y",
    )
    .unwrap();
    let mut stream = q.evaluate_iter(&DynamicContext::default());
    assert_eq!(stream.next().unwrap().unwrap().string_value(), "1");
    assert_eq!(stream.next().unwrap().unwrap().string_value(), "-1");
    assert_eq!(
        stream.next().unwrap().unwrap_err().code,
        ErrorCode::FOER0000
    );
    assert!(stream.next().is_none());
}

#[test]
fn only_xquery_flwor_accepts_chains() {
    assert!(Query::xpath("let $x := 1 for $y in $x return $y").is_err());
    assert!(Query::xquery("some $x in 1 let $y := $x satisfies $y").is_err());
    assert!(Query::xquery("let $x := 1 for $y in $x").is_err());
    assert!(Query::xquery("let $x := 1 for $y := $x return $y").is_err());
    let too_deep = "let $x := 1 ".repeat(257) + "return $x";
    assert!(Query::xquery(&too_deep).is_err());
}

#[test]
fn order_by_sorts_tuples_before_evaluating_the_return_expression() {
    check(
        "for $x in (2,1) let $ys := (1,3,2) for $y in $ys
        where $x != $y order by $y descending, $x ascending
        return ($x,$y)",
        &["1", "3", "2", "3", "1", "2", "2", "1"],
    );
    check(
        "for $x in (3,1,2) order by $x let $y := -$x
        stable order by $x mod 2 return $y",
        &["-2", "-1", "-3"],
    );
    check(
        "for $x in (2,1) let $n := <n>{$x}</n> order by $n
        return ($n is $n, $n)",
        &["true", "1", "true", "2"],
    );
    check(
        "for $x in (3,1,2) order by $x where $x != 2 return $x",
        &["1", "3"],
    );
    check("for $x in () order by error() return error()", &[]);
}

#[test]
fn order_by_handles_stability_collations_and_relative_uris() {
    check(
        r#"declare base-uri "http://www.w3.org/2005/xpath-functions/";
        for $x in ('b','a','A','B')
        stable order by $x collation "collation/html-ascii-case-insensitive"
        return $x"#,
        &["a", "A", "b", "B"],
    );
    check(
        r#"declare default collation "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive";
        for $x in ('b','a','A','B') order by $x, $x collation "http://www.w3.org/2005/xpath-functions/collation/codepoint"
        return $x"#,
        &["A", "a", "B", "b"],
    );
    check(
        "for $x in ('c','b','a') stable order by () return $x",
        &["c", "b", "a"],
    );
}

#[test]
fn order_by_empty_nan_and_numeric_promotion() {
    check("declare default order empty greatest;
        for $x in (3,1,2,0) order by (if ($x=0) then () else if ($x=2) then xs:double('NaN') else $x)
        return $x", &["1","3","2","0"]);
    check(
        "declare default order empty greatest;
        for $x in (3,1,2,0) order by (if ($x=0) then () else if ($x=2) then xs:float('NaN') else $x)
        descending empty least return $x",
        &["3", "1", "2", "0"],
    );
    check(
        "for $x in (16777217,16777216,xs:float(0)) stable order by $x return $x",
        &["0", "16777217", "16777216"],
    );
    check(
        "for $x in (-0.0,1.0) order by $x return xs:double($x)",
        &["0", "1"],
    );
    check(
        "for $x in (<a>2</a>,<a>10</a>) order by $x return $x",
        &["10", "2"],
    );
}

#[test]
fn order_by_rejects_bad_modifiers_collations_and_keys() {
    use ErrorCode::*;
    for (source, code) in [
        ("for $x in 1 order by $x empty invalid return $x", XPST0003),
        (
            "for $x in () order by $x collation 'urn:missing' return $x",
            XQST0076,
        ),
        (
            "declare default order empty least; declare default order empty greatest; 1",
            XQST0069,
        ),
        ("for $x in (1,2) order by ($x,1) return $x", XPTY0004),
        ("for $x in (1,'a') order by $x return $x", XPTY0004),
        (
            "for $x in (1,2) order by $x, (if ($x=1) then 1 else 'b') return $x",
            XPTY0004,
        ),
        ("for $x in 1 order by map{} return $x", FOTY0013),
        (
            "for $x in 1 to 1000000000 order by $x return $x",
            Unsupported,
        ),
    ] {
        let err = Query::xquery(source)
            .and_then(|q| q.evaluate(&DynamicContext::default()))
            .unwrap_err();
        assert_eq!(err.code, code, "{source}: {err}");
    }
    assert!(Query::xpath("for $x in 1 order by $x return $x").is_err());
}

#[test]
fn order_by_streams_the_sorted_return_and_keeps_focus() {
    let query =
        Query::xquery("for $i in (2,1) order by $i return if ($i=1) then . else error()").unwrap();
    let doc = Document::from_xml("<root>ok</root>").unwrap();
    let mut stream = query.evaluate_iter(&DynamicContext::document(&doc));
    assert_eq!(stream.next().unwrap().unwrap().string_value(), "ok");
    assert_eq!(
        stream.next().unwrap().unwrap_err().code,
        ErrorCode::FOER0000
    );
    assert!(stream.next().is_none());
}

#[test]
fn positions_restart_for_each_input_and_survive_filtering_and_sorting() {
    check(
        "for $x at $i in (2,0,3), $y allowing empty at $j in 1 to $x
         where $j != 1 order by $j descending, $i
         return ($i, $j, count($y))",
        &["3", "3", "1", "1", "2", "1", "3", "2", "1", "2", "0", "0"],
    );
    check(
        "let $p := (8,9) for $v at $p in $p
         let $f := function() { ($v,$p) }
         for $w at $p in (7,6) return ($f(),$p)",
        &["8", "1", "1", "8", "1", "2", "9", "2", "1", "9", "2", "2"],
    );
}

#[test]
fn allowing_empty_keeps_one_tuple_and_checks_each_binding_type() {
    check(
        "for $x allowing empty at $i in ()
           for $y as xs:integer? allowing empty at $j in $x
           return (empty($x),$i,empty($y),$j)",
        &["true", "0", "true", "0"],
    );
    check("for $x at $i in () return $i", &[]);
    check(
        "for $x as xs:integer allowing empty at $i in (5,6) return ($x,$i)",
        &["5", "1", "6", "2"],
    );
    for source in [
        "for $x as xs:integer allowing empty in () return 1",
        "for $x as xs:integer allowing empty at $p in () order by $p return 1",
        "for $x as xs:integer in (1,'two') return $x",
    ] {
        let error = Query::xquery(source)
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::XPTY0004);
    }
}

#[test]
fn positional_bindings_are_lazy_and_do_not_change_the_focus() {
    let query =
        Query::xquery("for $x allowing empty at $p in (7,error()) return ($p,position(),last(),.)")
            .unwrap();
    let mut ctx = DynamicContext::default();
    ctx.set_focus(Item::Atomic(yax_db::query::Atomic::Integer(8)), 3, 5)
        .unwrap();
    let mut stream = query.evaluate_iter(&ctx);
    for value in ["1", "3", "5", "8"] {
        assert_eq!(stream.next().unwrap().unwrap().string_value(), value);
    }
    assert_eq!(
        stream.next().unwrap().unwrap_err().code,
        ErrorCode::FOER0000
    );
    assert!(stream.next().is_none());
    check(
        "head(for $x allowing empty at $p in 1 to 1000000000 return $p)",
        &["1"],
    );
    let err = Query::xquery("for $x allowing empty at $p in error() return $p")
        .unwrap()
        .evaluate(&ctx)
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::FOER0000);
}

#[test]
fn positional_binding_errors_are_scoped_to_xquery() {
    for (source, code) in [
        ("for $x at $x in 1 return $x", ErrorCode::XQST0089),
        (
            "declare namespace a='u'; declare namespace b='u'; for $a:x at $b:x in 1 return 1",
            ErrorCode::XQST0089,
        ),
        (
            "for $x at $p allowing empty in () return $p",
            ErrorCode::XPST0003,
        ),
        ("for $x at p in 1 return $x", ErrorCode::XPST0003),
        ("for $x at $p in $p return $x", ErrorCode::XPST0008),
        ("(for $x at $p in 1 return $x), $p", ErrorCode::XPST0008),
    ] {
        let err = Query::xquery(source)
            .and_then(|q| q.evaluate(&DynamicContext::default()))
            .unwrap_err();
        assert_eq!(err.code, code, "{source}: {err}");
    }
    assert!(Query::xpath("for $x at $p in 1 return $p").is_err());
    assert!(Query::xpath("for $x allowing empty in () return $x").is_err());
}

#[test]
fn host_values_override_external_defaults_in_for_inputs() {
    use yax_db::query::{Atomic, QName};
    let q = Query::xquery(
        "declare variable $n as xs:integer external := 0;
        for $x allowing empty at $p in 1 to $n return $p",
    )
    .unwrap();
    let mut ctx = DynamicContext::default();
    assert_eq!(
        q.evaluate(&ctx).unwrap(),
        [Item::Atomic(Atomic::Integer(0))]
    );
    ctx.bind(
        QName {
            uri: String::new(),
            local: "n".into(),
        },
        vec![Item::Atomic(Atomic::Integer(2))],
    );
    assert_eq!(
        q.evaluate(&ctx).unwrap(),
        [
            Item::Atomic(Atomic::Integer(1)),
            Item::Atomic(Atomic::Integer(2))
        ]
    );
}

#[test]
fn grouping_concatenates_positions_and_sequences_in_tuple_order() {
    check(
        "for $x at $p in (3,2,5,4) let $pair := ($x,-$x)
         group by $odd := $x mod 2 order by $odd return ($odd,count($x),sum($x),$p,$pair)",
        &[
            "0", "2", "6", "2", "4", "2", "-2", "4", "-4", "1", "2", "8", "1", "3", "3", "-3", "5",
            "-5",
        ],
    );
    check(
        "for $x in (2,3,1,4) order by $x descending group by $k := $x mod 2
           where count($x)=2 group by $all := 1 return ($k,$x)",
        &["0", "1", "4", "2", "3", "1"],
    );
}

#[test]
fn grouping_atomizes_keys_and_preserves_outer_scope_and_identity() {
    check(
        r#"let $book := <book id="7"/> return
        (for $n in ($book,$book) group by $k as xs:untypedAtomic := $n/@id
         return ($k instance of xs:untypedAtomic,$n[1] is $n[2],$n[1] is $book,count($book)))"#,
        &["true", "true", "true", "1"],
    );
    check(
        "for $x in (1,2) let $payload := if ($x=2) then error() else $x
           group by $k := 0 return head($payload)",
        &["1"],
    );
}

#[test]
fn grouping_distinguishes_empty_and_incomparable_keys() {
    check(
        "for $x in (1,2,3) group by $k := if ($x=2) then '' else ()
           return (empty($k),count($x))",
        &["true", "2", "false", "1"],
    );
    check("for $x in () group by $x return 1", &[]);
    check(
        "for $x in (true(),'true',xs:QName('true'),xs:double('NaN'),xs:float('NaN'))
           let $v := 1 group by $x return count($v)",
        &["1", "1", "1", "2"],
    );
}

#[test]
fn grouping_uses_collation_and_dependent_keys() {
    check(
        "for $x in ('Ab','ab','AC') group by $k := substring($x,1,1)
         collation 'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive',
         $suffix := substring($x,2) return ($k,$suffix,count($x))",
        &["A", "b", "2", "A", "C", "1"],
    );
    check(
        "for $x in (1,3,2) group by $y := $x, $y := $y mod 2 return ($y,count($x))",
        &["1", "2", "0", "1"],
    );
}

#[test]
fn grouping_reports_scope_type_and_collation_errors() {
    use ErrorCode::*;
    for (source, code) in [
        (
            "let $a := 1 return (for $x in 1 group by $a return $x)",
            XQST0094,
        ),
        ("for $x in 1 group by $x as xs:integer return $x", XPST0003),
        ("for $x in 1 group by $k := ($x,2) return $x", XPTY0004),
        (
            "for $x in 1 group by $k as xs:string := $x return $x",
            XPTY0004,
        ),
        (
            "for $x in 1 group by $x collation 'urn:missing' return $x",
            XQST0076,
        ),
        ("for $x in 1 group by $k := map{} return $x", FOTY0013),
    ] {
        let err = Query::xquery(source)
            .and_then(|q| q.evaluate(&DynamicContext::default()))
            .unwrap_err();
        assert_eq!(err.code, code, "{source}: {err}");
    }
    assert!(Query::xpath("for $x in 1 group by $x return $x").is_err());
}

#[test]
fn count_numbers_incoming_tuples_across_clauses() {
    check(
        "for $x in (2,1) count $before
           for $y in 1 to 3 where $y ne 2 order by $x,$y descending
           count $after return ($before,$after)",
        &["2", "1", "2", "2", "1", "3", "1", "4"],
    );
    check(
        "for $x in (1,2,1) count $n group by $x count $group
           return ($group,$x,$n)",
        &["1", "1", "1", "3", "2", "2", "2"],
    );
    check("for $x in () count $n return $n", &[]);
    check("for $x allowing empty in () count $n return $n", &["1"]);
    check(
        "head(for $x in 1 to 100000000 count $rank return $rank)",
        &["1"],
    );
}

#[test]
fn tumbling_windows_keep_neighbors_positions_and_final_partial_window() {
    check(
        "for tumbling window $w as xs:integer+ in 1 to 5
           start $s at $i previous $prev next $next when true()
           end $e at $j previous $before next $after when $j - $i eq 1
           count $rank return ($rank, sum($w), $s,$i,$prev,$next,$e,$j,$before,$after)",
        &[
            "1", "3", "1", "1", "2", "2", "2", "1", "3", "2", "7", "3", "3", "2", "4", "4", "4",
            "3", "5", "3", "5", "5", "5", "4", "5", "5", "4",
        ],
    );
    check(
        "for tumbling window $w in 1 to 7 start $s when $s mod 3 = 2
           return ($s, count($w))",
        &["2", "3", "5", "3"],
    );
    check(
        "for tumbling window $w in () start when true() return $w",
        &[],
    );
}

#[test]
fn sliding_windows_preserve_start_order_and_drop_unmatched_starts_only_when_requested() {
    check(
        "for sliding window $w in 1 to 4 start $s when true()
           only end $e when $e + $s = 5 return ($s,$e,sum($w))",
        &["1", "4", "10", "2", "3", "5"],
    );
    check(
        "for sliding window $w in 1 to 4 start at $i when true()
           end at $j when $j - $i = 2 return sum($w)",
        &["6", "9", "7", "4"],
    );
    check(
        "head(for sliding window $w in 1 to 100000000
           start at $s when true() only end at $e when $e - $s = 2 return sum($w))",
        &["6"],
    );
}

#[test]
fn windows_restart_per_tuple_preserve_nodes_and_compose_with_grouping() {
    let doc = Document::from_xml("<r><a>1</a><a>2</a><a>3</a></r>").unwrap();
    let q = Query::xquery(
        "for $x in (1,2)
        for sliding window $w in /r/a start $s at $i when true()
        only end at $j when $j = $i + 1
        where $s is $w[1] count $n group by $i order by $i descending
        return ($i, $n, count($w), $w[1] is $w[3])",
    )
    .unwrap();
    assert_eq!(
        q.evaluate_xml(&DynamicContext::document(&doc)).unwrap(),
        "2 2 4 4 true 1 1 3 4 true"
    );
}

#[test]
fn window_and_count_errors_are_scoped_to_the_clause() {
    use ErrorCode::*;
    for (source, code) in [
        ("for $x in 1 count n return $x", XPST0003),
        ("for $x in 1 count $n,$m return $x", XPST0003),
        (
            "for sliding window $w in 1 start when true() return $w",
            XPST0003,
        ),
        (
            "for tumbling window $w in 1 start $w when true() return $w",
            XQST0103,
        ),
        (
            "for tumbling window $w in 1 start $s when true() end at $s when true() return $w",
            XQST0103,
        ),
        (
            "for tumbling window $w in 1 start when $w return $w",
            XPST0008,
        ),
        (
            "for tumbling window $w in 1 start when (1,2) return $w",
            FORG0006,
        ),
        (
            "for tumbling window $w as xs:integer in 1 to 2 start when true() end when false() return $w",
            XPTY0004,
        ),
    ] {
        let err = Query::xquery(source)
            .and_then(|q| q.evaluate(&DynamicContext::default()))
            .unwrap_err();
        assert_eq!(err.code, code, "{source}: {err}");
    }
    assert!(Query::xpath("for $x in 1 count $n return $n").is_err());
    assert!(Query::xpath("for tumbling window $w in 1 start when true() return $w").is_err());
}

#[test]
fn window_output_declarations_control_xml_serialization() {
    let q = Query::xquery(
        "declare namespace output='http://www.w3.org/2010/xslt-xquery-serialization';
         declare option output:method 'xml'; declare option output:indent 'yes';
         <items>{for tumbling window $w in 1 to 2 start when true() return <i>{$w}</i>}</items>",
    )
    .unwrap();
    assert_eq!(
        q.evaluate_xml(&DynamicContext::default()).unwrap(),
        "<items>\n  <i>1</i>\n  <i>2</i>\n</items>"
    );
}

#[test]
fn flwor_conditions_and_path_steps_accept_direct_constructors() {
    let query = Query::xquery(
        "for tumbling window $w in (<n>1</n>,<n>2</n>)
        start when <yes/> where <yes/> return $w/(<out>{text()}</out>)",
    )
    .unwrap();
    assert_eq!(
        query.evaluate_xml(&DynamicContext::default()).unwrap(),
        "<out>1</out><out>2</out>"
    );
    assert_eq!(
        Query::xquery("for $x in 1 where true(),true() return $x")
            .unwrap_err()
            .code,
        ErrorCode::XPST0003
    );
}

#[test]
fn path_focus_preserves_input_order_but_nodes_use_tree_order() {
    check(
        "let $trees := (<a/>, <b/>, <c/>)
         let $a := $trees[1], $b := $trees[2], $c := $trees[3]
         let $seq := ($b,$a,$b,$c)
         return ($seq/concat(name(),position(),last()),
                 ($seq/.)/name(), $a << $b, $c >> $b,
                 ($c | $a | $b)/name())",
        &[
            "b14", "a24", "b34", "c44", "a", "b", "c", "true", "true", "a", "b", "c",
        ],
    );
    check(
        "let $r := <r><a/><b/></r>
         return (($r/b, $r/a, $r/b)/name(), ($r/b, $r/a, $r/b)/./name())",
        &["b", "a", "b", "a", "b"],
    );
}
