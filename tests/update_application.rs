use yax_db::{
    Document, Name,
    query::{DynamicContext, ErrorCode::*, Query, update::*},
};

fn apply(d: &Document, source: &str) -> Result<Document, UpdateError> {
    Query::xquery(source)
        .unwrap()
        .plan_updates(d, &DynamicContext::default())?
        .apply()
}
fn xml(d: &Document) -> String {
    let mut bytes = vec![];
    d.write_xml(&mut bytes).unwrap();
    String::from_utf8(bytes).unwrap()
}
fn ids(d: &Document) -> Vec<u64> {
    d.table().records().iter().map(|r| r.id()).collect()
}
fn error(e: UpdateError) -> yax_db::query::ErrorCode {
    let UpdateError::Query(e) = e else {
        panic!("{e}")
    };
    e.code
}

#[test]
fn preserves_survivors_and_copies_original_subtrees_with_fresh_ids() {
    let d = Document::from_xml("<r><a id='1'>old</a><z/></r>").unwrap();
    let meta = d.metadata();
    let next = apply(
        &d,
        r#"
        insert node /r/a as first into /r,
        rename node /r/a as "b",
        replace value of node /r/a/@id with "new",
        replace value of node /r/a/text() with "changed",
        replace node /r/z with <c/>"#,
    )
    .unwrap();
    assert_eq!(
        xml(&next),
        r#"<r><a id="1">old</a><b id="new">changed</b><c/></r>"#
    );
    assert_eq!(ids(&next), [0, 1, 6, 7, 8, 2, 3, 4, 9]);
    assert_eq!(next.metadata().database_uuid, meta.database_uuid);
    assert_eq!(next.metadata().generation, meta.generation + 1);
    assert_eq!(next.metadata().next_id, 10);
    assert_eq!(next.resolve(d.node_ref(5).unwrap()), None);
    assert_eq!(next.resolve(d.node_ref(2).unwrap()), Some(5));
    let last = apply(
        &next,
        "delete nodes (/r/a,/r/c), insert node <d/> before /r/b",
    )
    .unwrap();
    assert_eq!(ids(&last), [0, 1, 10, 2, 3, 4]);
    assert_eq!(last.metadata().next_id, 11);
    assert_eq!(last.resolve(d.node_ref(2).unwrap()), Some(3));
    assert_eq!(last.resolve(next.node_ref(8).unwrap()), None);
    assert_eq!(d.metadata(), meta);
    assert_eq!(xml(&d), r#"<r><a id="1">old</a><z/></r>"#);
    assert_eq!(
        apply(&last, "delete nodes /r/missing").unwrap().metadata(),
        last.metadata()
    );
}

#[test]
fn phases_use_original_anchors_and_keep_source_order_within_positions() {
    let d = Document::from_xml("<r><a/><b/></r>").unwrap();
    let result = apply(
        &d,
        r#"
        delete node /r/a, delete node /r/b,
        insert node <last/> as last into /r,
        insert node <plain/> into /r,
        insert node <after/> after /r/b,
        insert node <one/> before /r/a,
        insert node <two/> before /r/a,
        replace node /r/a with (<x/>,<y/>),
        rename node /r/a as "ignored",
        insert node <first/> as first into /r"#,
    )
    .unwrap();
    assert_eq!(
        xml(&result),
        "<r><first/><one/><two/><x/><y/><after/><plain/><last/></r>"
    );
    let result=apply(&d,"replace value of node /r with 'text', insert node <x/> into /r, insert node attribute id {3} into /r, replace node /r/a with <c/>").unwrap();
    assert_eq!(xml(&result), r#"<r id="3">text</r>"#);
    assert_eq!(ids(&result), [0, 1, 4, 5]);
}

#[test]
fn text_normalization_retains_the_leftmost_nonempty_contributor() {
    let d = Document::from_xml("<r>one<a/>two<b/>three</r>").unwrap();
    let merged = apply(&d, "delete nodes /r/*").unwrap();
    assert_eq!(ids(&merged), [0, 1, 2]);
    assert_eq!(xml(&merged), "<r>onetwothree</r>");
    let replaced = apply(
        &d,
        "replace value of node /r/text()[1] with (), delete nodes /r/*",
    )
    .unwrap();
    assert_eq!(ids(&replaced), [0, 1, 4]);
    let inserted = apply(&merged, "insert node 'prefix' before /r/text()").unwrap();
    assert_eq!(ids(&inserted), [0, 1, 7]);
    assert_eq!(xml(&inserted), "<r>prefixonetwothree</r>");
}

#[test]
fn final_validation_is_atomic_and_allows_transient_duplicates() {
    let d = Document::from_xml("<r a='1'><x/></r>").unwrap();
    for source in [
        "delete node /r",
        "insert node <other/> after /r",
        "replace node /r with 'text'",
        "insert node attribute a {2} into /r",
        "delete node /r/x, insert nodes (attribute a {1},attribute a {2}) into /r/x",
    ] {
        assert_eq!(error(apply(&d, source).unwrap_err()), XUDY0021, "{source}");
    }
    let result = apply(&d, "insert node attribute a {2} into /r, delete node /r/@a").unwrap();
    assert_eq!(xml(&result), r#"<r a="2"><x/></r>"#);
    assert_eq!(ids(&result), [0, 1, 4, 3]);
    for action in [
        Action::Rename(Name::unqualified("bad name")),
        Action::ReplaceValue("bad\0".into()),
    ] {
        let mut list = PendingUpdateList::new(&d);
        list.push(PendingUpdate {
            target: d.node_ref(1).unwrap(),
            action,
        })
        .unwrap();
        assert_eq!(error(list.apply().unwrap_err()), XUDY0021);
    }
    assert_eq!(xml(&d), r#"<r a="1"><x/></r>"#);
}

#[test]
fn namespace_reconciliation_and_conflict_codes() {
    let d = Document::from_xml("<r xmlns:p='urn:old'><x a='1' b='2'/></r>").unwrap();
    for (source, expected) in [
        ("rename node /r/x as QName('urn:new','p:x')", XUDY0023),
        (
            "insert node attribute {QName('urn:new','p:z')} {2} into /r/x",
            XUDY0023,
        ),
        (
            "rename node /r/x/@a as QName('u','q:a'), rename node /r/x/@b as QName('v','q:b')",
            XUDY0024,
        ),
        (
            "rename node /r/x as QName('u','q:x'), insert node attribute {QName('v','q:a')} {1} into /r/x",
            XUDY0024,
        ),
        (
            "rename node /r/x/@a as QName('u','q:a'), rename node /r/x/@b as QName('u','t:a')",
            XUDY0021,
        ),
    ] {
        assert_eq!(error(apply(&d, source).unwrap_err()), expected, "{source}");
    }
    let updated=apply(&d,"rename node /r/x as QName('urn:new','q:new'), insert node attribute {QName('urn:other','value')} {42} into /r/x").unwrap();
    for tree in [&updated, &Document::from_xml(&xml(&updated)).unwrap()] {
        assert_eq!(tree.query("namespace-uri(/r/*)").unwrap(), ["urn:new"]);
        assert_eq!(
            tree.query("string(/r/*/@Q{urn:other}value)").unwrap(),
            ["42"]
        );
    }
}

#[test]
fn merged_lists_keep_each_copy_policy_and_resolve_default_namespaces() {
    let d = Document::from_xml("<r xmlns:p='urn:unused'><x/><dest xmlns='urn:dest'/></r>").unwrap();
    let plan = |source| {
        Query::xquery(source)
            .unwrap()
            .plan_updates(&d, &DynamicContext::default())
            .unwrap()
    };
    let mut list =
        plan("declare copy-namespaces preserve, no-inherit; insert node /r/x into /r/*[2]");
    list.merge(plan(
        "declare copy-namespaces no-preserve, no-inherit; insert node /r/x into /r/*[2]",
    ))
    .unwrap();
    let result = list.apply().unwrap();
    assert_eq!(
        result
            .query("namespace-uri-for-prefix('p',/r/*[2]/x[1])")
            .unwrap(),
        ["urn:unused"]
    );
    assert!(
        result
            .query("namespace-uri-for-prefix('p',/r/*[2]/x[2])")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        Document::from_xml(&xml(&result))
            .unwrap()
            .query("count(/r/*[2]/x)")
            .unwrap(),
        ["2"]
    );
}

#[test]
fn transforms_and_stored_updates_share_phase_and_conflict_rules() {
    let d = Document::from_xml("<r><x/></r>").unwrap();
    let source =
        "copy $c := <r><x/></r> modify (delete node $c/x, replace node $c/x with <y/>) return $c";
    let result = Query::xquery(source)
        .unwrap()
        .evaluate_xml(&DynamicContext::default())
        .unwrap();
    assert_eq!(
        result,
        xml(&apply(&d, "replace node /r/x with <y/>, delete node /r/x").unwrap())
    );
    let source = "copy $c := <r/> modify (rename node $c as QName('w','p:r'), insert node attribute {QName('u','p:x')} {1} into $c) return $c";
    assert_eq!(
        Query::xquery(source)
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_err()
            .code,
        XUDY0024
    );
}

#[test]
fn multiple_document_updates_preserve_identity_and_original_reads() {
    let a = Document::from_xml("<a><x/></a>").unwrap();
    let b = Document::from_xml("<b><y/></b>").unwrap();
    let c = Document::from_xml("<c/>").unwrap();
    let mut ctx = DynamicContext::document(&a);
    ctx.bind_document("urn:b", &b);
    let query = Query::xquery(
        "rename node /a/x as 'changed', insert node /a/x into doc('urn:b')/b,
         rename node doc('urn:b')/b/y as 'other'",
    )
    .unwrap();
    let results = query.apply_document_updates(&[&b, &c, &a], &ctx).unwrap();
    let [Some(next_b), None, Some(next_a)] = results.as_slice() else {
        panic!("only targeted documents should change")
    };
    assert_eq!(xml(next_a), "<a><changed/></a>");
    assert_eq!(xml(next_b), "<b><other/><x/></b>");
    for (base, next) in [(&a, next_a), (&b, next_b)] {
        assert_eq!(next.resolve(base.node_ref(2).unwrap()), Some(2));
        assert_eq!(next.metadata().generation, base.metadata().generation + 1);
    }
    assert!(matches!(
        query.apply_document_updates(&[&a, &a], &ctx),
        Err(UpdateError::SnapshotMismatch)
    ));
    assert!(query.apply_document_updates(&[&a], &ctx).is_err());
    let invalid = Query::xquery("delete node /a/x, delete node doc('urn:b')/b").unwrap();
    assert!(invalid.apply_document_updates(&[&a, &b], &ctx).is_err());
    assert_eq!(xml(&a), "<a><x/></a>");
    assert_eq!(xml(&b), "<b><y/></b>");
}
