use yax_db::{
    Document,
    query::{DynamicContext, ErrorCode::*, Query, update::*},
};

fn run(src: &str) -> Result<UpdateResult<'static>, UpdateError> {
    Query::xquery(src)?.apply_updates_with_puts(&[], &DynamicContext::default())
}

#[test]
fn put_serializes_the_final_tree_and_resolves_relative_uris() {
    let result = run(r#"declare base-uri "https://example.org/lib/query.xq";
        let $d := <r><item>before</item></r> return (
        put($d,"../all.xml"), put($d/item,"child.xml"),
        replace value of node $d/item with "after")"#)
    .unwrap();
    assert_eq!(result.puts[0].uri, "https://example.org/all.xml");
    assert_eq!(result.puts[0].bytes, b"<r><item>after</item></r>");
    assert_eq!(result.puts[1].bytes, b"<item>after</item>");
}

#[test]
fn serialization_parameters_and_dynamic_calls() {
    let result=run(r#"declare namespace o="http://www.w3.org/2010/xslt-xquery-serialization";
        let $f := fn:put#3
        return invoke updating $f(<n>café</n>,"urn:test",
        <o:serialization-parameters><o:method value="text"/><o:encoding value="ISO-8859-1"/></o:serialization-parameters>)"#).unwrap();
    assert_eq!(result.puts[0].bytes, b"caf\xe9");
    for f in [
        "fn:put#2",
        "function-lookup(xs:QName('fn:put'),2)",
        "fn:put(?,?)",
    ] {
        let result = run(&format!(
            "let $f := {f} return invoke updating $f(<n/>,'urn:test')"
        ))
        .unwrap();
        assert_eq!(result.puts[0].bytes, b"<n/>");
    }
    assert!(Query::xpath("fn:put#2").is_err());
    assert!(
        Query::xpath("function-lookup(xs:QName('fn:put'),2)")
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn invalid_puts_fail_and_caught_errors_discard_writes() {
    for (src, expected) in [
        ("put(text{'x'},'urn:a')", FOUP0001),
        ("put(<a/>,'bad uri')", FOUP0002),
        ("put(<a/>,'urn:a',<bad/>)", XPTY0004),
        ("put(<a/>,'urn:a'), 42", XUST0001),
        ("<a/> transform with {put(.,'urn:a')}", XUDY0037),
        (
            "declare base-uri 'https://example.org/'; put(<a/>,'x'), put(<b/>,'./x')",
            XUDY0031,
        ),
        (
            "put(<a/>,'urn:x'), try {put(<b/>,'urn:x')} catch * {()}",
            XUDY0031,
        ),
        ("let $f := fn:put#2 return $f(<a/>,'urn:a')", XUDY0038),
    ] {
        let err = Query::xquery(src)
            .and_then(|q| {
                if q.expression_class() == ExpressionClass::Simple {
                    return q.evaluate(&DynamicContext::default()).map(|_| ());
                }
                q.apply_updates_with_puts(&[], &DynamicContext::default())
                    .map(|_| ())
                    .map_err(|e| match e {
                        UpdateError::Query(e) => e,
                        _ => panic!("{e}"),
                    })
            })
            .unwrap_err();
        assert_eq!(err.code, expected, "{src}");
    }
    let result = run("try {put(<wrong/>,'urn:a'),error()} catch * {put(<ok/>,'urn:a')}").unwrap();
    assert_eq!(result.puts.len(), 1);
    assert_eq!(result.puts[0].bytes, b"<ok/>");
}

#[test]
fn stored_targets_follow_ids_and_unhandled_writes_cannot_commit() {
    let doc = Document::from_xml("<r><a/></r>").unwrap();
    let plan = Query::xquery(
        "put(/r/a,'urn:a'), insert node <first/> before /r/a, rename node /r/a as 'last'",
    )
    .unwrap()
    .plan_updates(&doc, &DynamicContext::default())
    .unwrap();
    assert_eq!(plan.put_uris().collect::<Vec<_>>(), ["urn:a"]);
    assert!(matches!(
        plan.apply(),
        Err(UpdateError::PutDestinationRequired)
    ));
    let batch = plan.apply_with_puts().unwrap();
    assert_eq!(batch.puts[0].bytes, b"<last/>");
    assert_eq!(doc.query("name(/r/*)").unwrap(), ["a"]);
    let mut other = Query::xquery("put(<x/>,'urn:a')")
        .unwrap()
        .plan_updates(&doc, &DynamicContext::default())
        .unwrap();
    assert!(matches!(other.merge(plan),Err(UpdateError::Query(e)) if e.code==XUDY0031));
    assert_eq!(other.apply_with_puts().unwrap().puts[0].bytes, b"<x/>");
}

#[test]
fn commit_never_publishes_a_partial_batch() {
    let dir = std::env::temp_dir().join(format!("yax-put-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("db.yax");
    let doc = Document::from_xml("<r/>").unwrap();
    doc.save_new(&path).unwrap();
    let plan = Query::xquery("rename node /r as 'changed', put(/r,'urn:target')")
        .unwrap()
        .plan_updates(&doc, &DynamicContext::default())
        .unwrap();
    assert!(matches!(
        plan.commit(&path),
        Err(yax_db::CommitError::Update(_))
    ));
    assert_eq!(Document::open(&path).unwrap().metadata(), doc.metadata());
    std::fs::remove_dir_all(dir).unwrap();
}
