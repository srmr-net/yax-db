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
    let too_deep = "let $x := 1 ".repeat(65) + "return $x";
    assert!(Query::xquery(&too_deep).is_err());
}
