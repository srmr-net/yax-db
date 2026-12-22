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
