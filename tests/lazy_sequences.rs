use yax_db::query::{DynamicContext, ErrorCode, Item, Query};

fn check(source: &str, expected: &[&str]) {
    for query in [Query::xpath(source), Query::xquery(source)] {
        let query = query.unwrap();
        let ctx = DynamicContext::default();
        let values = query
            .evaluate(&ctx)
            .unwrap_or_else(|e| panic!("{source}: {e}"));
        assert_eq!(
            values.iter().map(Item::string_value).collect::<Vec<_>>(),
            expected,
            "{source}"
        );
        assert_eq!(
            query
                .evaluate_iter(&ctx)
                .map(|item| item.unwrap().string_value())
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn iterator_defers_errors_and_terminates_after_the_first() {
    let q = Query::xpath("(1, 2, error(), 4)").unwrap();
    let mut iter = q.evaluate_iter(&DynamicContext::default());
    assert_eq!(iter.next().unwrap().unwrap().string_value(), "1");
    assert_eq!(iter.next().unwrap().unwrap().string_value(), "2");
    assert_eq!(iter.next().unwrap().unwrap_err().code, ErrorCode::FOER0000);
    assert!(iter.next().is_none());
    check(
        "head((1,error())), exists((2,error())), empty((3,error()))",
        &["1", "true", "false"],
    );
    let q = Query::xpath("1 to 1000000000000000000000000").unwrap();
    assert_eq!(
        q.evaluate_iter(&DynamicContext::default()).take(5).count(),
        5
    );
    assert_eq!(
        q.evaluate(&DynamicContext::default()).unwrap_err().code,
        ErrorCode::Unsupported
    );
}

#[test]
fn slicing_and_replaying_arbitrary_precision_ranges() {
    check(
        "let $r := 1 to 1000000000000000000000 return
        (count($r),head(tail($r)),head(reverse($r)), $r[999999999999999999999],
        subsequence(reverse($r),2,2), count(subsequence($r,0,3)),
        (function(){head(reverse($r))})())",
        &[
            "1000000000000000000000",
            "2",
            "1000000000000000000000",
            "999999999999999999999",
            "999999999999999999999",
            "999999999999999999998",
            "2",
            "1000000000000000000000",
        ],
    );
    check(
        "count(2 to 1),empty(reverse(2 to 1)),subsequence(1 to 100000000,99999999,4)",
        &["0", "true", "99999999", "100000000"],
    );
}

#[test]
fn streaming_pipeline_preserves_focus_and_scopes() {
    check(
        "subsequence(for $i in 1 to 100000000 return ($i, -$i), 3, 3),
        head((1 to 100000000)[. mod 2 = 0]),head((1 to 100000000) ! (last() - position())),
        some $i in 1 to 100000000 satisfies $i = 2,
        every $i in 1 to 100000000 satisfies $i lt 2",
        &["2", "-2", "3", "2", "99999999", "true", "false"],
    );
    check(
        "head(for-each(1 to 100000000,function($v){$v+1})),
        head(filter(1 to 100000000,function($v){$v gt 3})),
        for-each-pair(1 to 100000000, (2,3),function($x,$y){$x*$y})",
        &["2", "4", "2", "6"],
    );
}

#[test]
fn folds_preserve_direction_and_only_stop_at_proven_fixed_points() {
    check("fold-left(1 to 100000000,0,function($a,$i){if ($a gt 1000) then $a else $a+$i}),
        fold-right(1 to 100000000,100000000,function($i,$a){if ($a lt 0) then $a else $a - $i idiv 1000}),
        fold-left(1 to 5,0,function($a,$i){if ($i lt 4) then $a else $a+$i}),
        fold-right(1 to 3,0,function($i,$a){$a*10+$i})",
        &["1035","-99000","9","321"]);
    let q =
        Query::xpath("fold-left((1,2,error()),0,function($a,$i){if ($a gt 0) then $a else $i})")
            .unwrap();
    assert_eq!(
        q.evaluate(&DynamicContext::default()).unwrap_err().code,
        ErrorCode::FOER0000
    );
}

#[test]
fn static_bindings_and_dynamic_errors_are_distinct() {
    for (source, code) in [
        ("some $x in (1,$x) satisfies true()", ErrorCode::XPST0008),
        ("head((1,$unknown))", ErrorCode::XPST0008),
        (
            "for-each-pair((1,error()),1,function($a,$b){$a})",
            ErrorCode::FOER0000,
        ),
        ("subsequence((1,error(),3),3,1)", ErrorCode::FOER0000),
    ] {
        let q = Query::xpath(source).unwrap();
        let ctx = DynamicContext::default();
        assert_eq!(q.evaluate(&ctx).unwrap_err().code, code);
        assert_eq!(
            q.evaluate_iter(&ctx)
                .collect::<Result<Vec<_>, _>>()
                .unwrap_err()
                .code,
            code
        );
    }
    check(
        "let $x := 3 return some $x in (1,$x) satisfies $x eq 3",
        &["true"],
    );
}

#[test]
fn range_aggregates_and_focus_sensitive_pipelines() {
    check(
        "let $r := reverse(1 to 100000000) return
           (sum($r),avg($r),min($r),max($r),$r[last()],sum(1 to 0),empty(avg(1 to 0)))",
        &[
            "5000000050000000",
            "50000000.5",
            "1",
            "100000000",
            "1",
            "0",
            "true",
        ],
    );
    check(
        "head((1 to 100000000)[. mod 2 = 0][. > 5] ! (. + position())),
           ((1 to 10)[. mod 2 = 0] ! last())[1], (1 to 10)[. mod 2 = 0][last()]",
        &["7", "5", "10"],
    );
}

#[test]
fn bindings_defer_replay_and_retain_focus() {
    check(
        "let $unused := error(), $s := (for $n in 1 to 100000000 return $n * 2)
        return (head($s),$s[3],$s[2],head($s))",
        &["2", "6", "4", "2"],
    );
    check(
        "let $s := (parse-xml('<a/>'),error()) return head($s) is head($s)",
        &["true"],
    );
    check(
        "let $x := 7, $s := ($x, error()), $x := 3 return (head($s),$x)",
        &["7", "3"],
    );
    check(
        "let $fs := (2,3) ! (let $x := (.,position(),last(),error()) return function(){subsequence($x,1,3)}) return ($fs[2](),$fs[1]())",
        &["3", "2", "2", "2", "1", "2"],
    );
}

#[test]
fn dynamic_calls_pull_only_consumed_arguments_and_results() {
    check(
        "function($unused){42}(error()), head#1((1,error())),
        function($s){(head($s),head($s))}((2,error())),
        function($s as item()*) as item()* {head($s)}((3,error())),
        head(function($s){$s}(1 to 100000000)),
        count#1(1 to 100000000), head(tail#1(1 to 100000000)),
        function-lookup(xs:QName('fn:head'),1)((4,error()))",
        &["42", "1", "2", "2", "3", "1", "100000000", "2", "4"],
    );
    check(
        "let $p := subsequence((1,2,error()),?,1) return ($p(2),$p(1)),
        head(for-each(1,function($n){$n to 100000000})),
        head(for-each-pair(1,2,function($x,$y){($x+$y,error())}))",
        &["2", "1", "1", "3"],
    );
}

#[test]
fn typed_streams_convert_incrementally_and_preserve_cardinality() {
    check(
        "function($v as xs:integer*){count($v)}(1 to 100000000),
        function($v as xs:double+){head($v) instance of xs:double}((1,error())),
        head(function() as xs:double* {(2,error())}()),
        function($f as function(item()*) as item()*){$f((3,error()))}(head#1)",
        &["100000000", "true", "2", "3"],
    );
    for source in [
        "function($s as xs:integer+){1}(())",
        "function($s as xs:integer){1}(1 to 100000000)",
        "function($s as xs:integer*){$s}((1,'bad'))",
        "function() as xs:integer+ {()}()",
    ] {
        assert_eq!(
            Query::xpath(source)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            ErrorCode::XPTY0004
        );
    }
}

#[test]
fn escaped_readers_share_values_and_terminal_errors() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let mut ctx = DynamicContext::default();
    ctx.set_trace_handler(|_, _| {
        CALLS.fetch_add(1, Ordering::SeqCst);
    });
    let items=Query::xpath("let $s := (trace(1,'first'),trace(2,'second'),error()) return function($i){subsequence($s,$i,1)}").unwrap().evaluate(&ctx).unwrap();
    drop(ctx);
    let Item::Function(f) = &items[0] else {
        panic!()
    };
    assert_eq!(CALLS.load(Ordering::SeqCst), 0);
    let read = |n| f.invoke(vec![vec![Item::Atomic(yax_db::query::Atomic::Integer(n))]]);
    for i in [2, 1, 2] {
        assert_eq!(read(i).unwrap()[0].string_value(), i.to_string());
    }
    for _ in 0..2 {
        assert_eq!(read(3).unwrap_err(), ErrorCode::FOER0000);
    }
    assert_eq!(CALLS.load(Ordering::SeqCst), 2);
}

#[test]
fn partial_function_replays_a_fixed_stream_after_the_query_is_dropped() {
    use yax_db::query::Atomic;
    let result = Query::xpath("subsequence((1, 2, error()), ?, 1)")
        .unwrap()
        .evaluate(&DynamicContext::default())
        .unwrap();
    let Item::Function(f) = &result[0] else {
        panic!()
    };
    std::thread::scope(|scope| {
        for n in [2, 1, 2, 1] {
            scope.spawn(move || {
                let position = Item::Atomic(Atomic::Integer(n));
                assert_eq!(f.invoke(vec![vec![position.clone()]]).unwrap(), [position]);
            });
        }
    });
    assert_eq!(
        f.invoke(vec![vec![Item::Atomic(Atomic::Integer(3))]])
            .unwrap_err(),
        ErrorCode::FOER0000
    );
}

#[test]
fn aggregates_cross_the_collection_limit_and_promote_late() {
    let q = Query::xpath("let $s := (1 to 1000000, 1) return sum($s)").unwrap();
    let values = q.evaluate(&DynamicContext::default()).unwrap();
    assert_eq!(values[0].string_value(), "500000500001");
    check(
        "sum((9007199254740993,-9007199254740992,0e0)),
           sum((16777217,-16777216,xs:float(0))),
           avg((1,2,3.5,3.5)),min((2,3.5)) instance of xs:decimal,
           max((2,xs:float(1),0e0)) instance of xs:double,
           min((xs:anyURI('a'),'b')) instance of xs:string,
           sum(([1,[2,3]],4)),avg#1((1,2,3)),sum((),42)",
        &["0", "0", "2.5", "true", "true", "true", "10", "2", "42"],
    );
    check(
        "let $s := (for $i in 1 to 3 return xs:yearMonthDuration('P1M')) return sum($s)",
        &["P3M"],
    );
}

#[test]
fn general_comparisons_stop_as_soon_as_a_pair_matches() {
    check(
        "(1,error()) = 1, 2 != (1,error()), (1,error()) < 2,
           2 > (1,error()), (1,error()) <= 1, 1 >= (1,error()),
           (for $i in 1 to 100000000 return $i * 2) = 10,
           10 = (for $i in 1 to 100000000 return $i * 2),
           (1,2,3) = (4,5,2), (4,5,2) = (1,2), (1,2) = (3,4,5),
           [1,[2,3]] = (4,3), () != (1,2)",
        &[
            "true", "true", "true", "true", "true", "true", "true", "true", "true", "true",
            "false", "true", "false",
        ],
    );
    check(
        "let $r := reverse(1 to 100000000000000000000) return
          ($r = (100000000000000000000 to 100000000000000000001),
           $r < 1, $r != $r, $r > 99999999999999999999, (2 to 1) = $r)",
        &["true", "false", "true", "true", "false"],
    );
    for expr in ["(1,error()) = 3", "max((1,error()))", "sum((1,error()))"] {
        assert_eq!(
            Query::xpath(expr)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            ErrorCode::FOER0000
        );
    }
}

#[test]
fn repeated_contexts_and_aliases_keep_a_shared_producer() {
    check(
        "let $a := parse-xml('<a/>') return (for $i in 1 to 2 return $a)[1] is $a",
        &["true"],
    );
    check(
        "let $a := parse-xml('<a/>'), $b := $a return $b is $b,
           let $a := parse-xml('<b/>') return function($x){$x is $x}($a),
           let $a := parse-xml('<c/>'), $f := function(){$a} return $f() is $f()",
        &["true", "true", "true"],
    );
}

#[test]
fn single_syntactic_read_in_a_loop_still_replays() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static READS: AtomicUsize = AtomicUsize::new(0);
    let mut ctx = DynamicContext::default();
    ctx.set_trace_handler(|_, _| {
        READS.fetch_add(1, Ordering::SeqCst);
    });
    let q = Query::xpath(
        "let $v := (trace(1,'a'),trace(2,'b')) return
        sum(for $i in 1 to 5 return sum($v))",
    )
    .unwrap();
    assert_eq!(q.evaluate(&ctx).unwrap()[0].string_value(), "15");
    assert_eq!(READS.load(Ordering::SeqCst), 2);
    check(
        "sum([(),[(),(2,3)],4]),min([(),[3,2]]),[[],[1,2]] > [(),1]",
        &["9", "2", "true"],
    );
}

#[test]
fn positional_comparisons_stop_at_the_last_possible_match() {
    // QT4 predicate-530. Consuming the entire result must not pull item four.
    check(
        r#"let $zero := year-from-date(current-date()) idiv 10000
           return ("a", "b", "c", 1 idiv $zero)[position() = 1]"#,
        &["a"],
    );
    for predicate in ["position() eq 2", "2 = position()", "2 eq fn:position()"] {
        check(&format!("(1,2,error())[{predicate}]"), &["2"]);
    }
    for predicate in [
        "position() < 3",
        "position() le 2",
        "3 gt position()",
        "2 >= position()",
    ] {
        check(&format!("(1,2,error())[{predicate}]"), &["1", "2"]);
    }
    for predicate in [
        "position() > 1",
        "position() ge 2",
        "1 lt position()",
        "2 <= position()",
    ] {
        check(&format!("(1 to 3)[{predicate}]"), &["2", "3"]);
    }
    check(
        "(1, error())[position() = 0], (1,error())[position() lt 1]",
        &[],
    );
    check(
        "(1 to 3)[position() ge 0][position() > 0]",
        &["1", "2", "3"],
    );
    check(
        "(1 to 100000000000000000001)[position() gt 99999999999999999999][position() eq 2]",
        &["100000000000000000001"],
    );
}

#[test]
fn positional_comparisons_preserve_required_errors_and_dynamic_operands() {
    for expr in [
        "(1,error(),3)[position() = 2]",
        "(1,error(),3)[3 eq position()]",
        "(1,error(),3)[position() gt 2]",
    ] {
        for q in [Query::xpath(expr), Query::xquery(expr)] {
            assert_eq!(
                q.unwrap()
                    .evaluate(&DynamicContext::default())
                    .unwrap_err()
                    .code,
                ErrorCode::FOER0000,
                "{expr}"
            );
        }
    }
    check("(1 to 4)[position() = (1,3)]", &["1", "3"]);
    check("(1 to 4)[position() != 2]", &["1", "3", "4"]);
    check("(1 to 4)[position() = last()]", &["4"]);
    check("(1 to 4)[position() < 2.5]", &["1", "2"]);
}

#[test]
fn string_consumers_stream_large_inputs_and_replay_typed_ranges() {
    let ctx = DynamicContext::default();
    let join =
        Query::xpath("string-length(string-join#1(for $i in 1 to 1000001 return 'x'))").unwrap();
    assert_eq!(join.evaluate(&ctx).unwrap()[0].string_value(), "1000001");

    let query = Query::xquery(
        "declare variable $points as xs:integer+ := (9, (5 to 2, 65536 to 1114111));
         (string-length(codepoints-to-string($points)), head($points), count($points))",
    )
    .unwrap();
    let values = query.evaluate(&ctx).unwrap();
    assert_eq!(
        values.iter().map(Item::string_value).collect::<Vec<_>>(),
        ["1048577", "9", "1048577"]
    );
}

#[test]
fn streaming_strings_preserve_atomization_cardinality_and_errors() {
    check(
        "string-join(('', ['a', ['b']], ''), '|'), string-join((), '-'),
         codepoints-to-string#1([65, [66, 67]])",
        &["|a|b|", "", "ABC"],
    );
    for (source, code) in [
        ("string-join((), ())", ErrorCode::XPTY0004),
        ("string-join('a', 1 to 10000000)", ErrorCode::XPTY0004),
        ("string-join(('a', error()))", ErrorCode::FOER0000),
        (
            "codepoints-to-string(65 to 4294967296)",
            ErrorCode::FOCH0001,
        ),
        ("codepoints-to-string((65, '66'))", ErrorCode::XPTY0004),
        (
            "declare variable $v as xs:integer+ := (2 to 1); count($v)",
            ErrorCode::XPTY0004,
        ),
        (
            "declare variable $v as xs:string* := (1, 2 to 3); count($v)",
            ErrorCode::XPTY0004,
        ),
    ] {
        assert_eq!(
            Query::xquery(source)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            code,
            "{source}"
        );
    }
}
