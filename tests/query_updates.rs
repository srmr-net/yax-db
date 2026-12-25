use yax_db::{
    Document, Name,
    query::{DynamicContext, ErrorCode::*, ErrorPhase, Node, Query, update::*},
};

fn q(source: &str) -> Query {
    Query::xquery(source).unwrap()
}
fn doc() -> Document {
    Document::from_xml("<r><a id='1'>old</a><a/></r>").unwrap()
}
fn code(error: UpdateError) -> yax_db::query::ErrorCode {
    let UpdateError::Query(error) = error else {
        panic!("{error}")
    };
    assert_eq!(
        error.phase,
        if matches!(error.code, XUST0001 | XUST0002) {
            ErrorPhase::Static
        } else {
            ErrorPhase::Dynamic
        }
    );
    error.code
}
#[test]
fn classification_precedes_evaluation() {
    use ExpressionClass::*;
    let d = doc();
    let ctx = DynamicContext::default();
    for source in [
        "()",
        "if (true()) then () else error()",
        "for $n in /r return ()",
        "try { () } catch * { () }",
    ] {
        assert_eq!(q(source).expression_class(), Vacuous);
    }
    assert_eq!(q("/r/missing").expression_class(), Simple);
    let delete = UpdateExpr::Apply(q("/r/a"), Action::Delete);
    let mixed = UpdateExpr::Sequence(vec![
        UpdateExpr::Value(q("error()")),
        delete.clone(),
        UpdateExpr::Value(q("42")),
    ]);
    assert_eq!(code(mixed.plan(&d, &ctx).unwrap_err()), XUST0001);
    assert_eq!(
        code(UpdateExpr::Value(q("1")).plan(&d, &ctx).unwrap_err()),
        XUST0002
    );
    let plan = UpdateExpr::Sequence(vec![delete, UpdateExpr::Value(q("error()"))]);
    assert_eq!(plan.expression_class().unwrap(), Updating);
    assert_eq!(code(plan.plan(&d, &ctx).unwrap_err()), FOER0000);
}
#[test]
fn selectors_see_original_snapshot() {
    let d = doc();
    let plan = UpdateExpr::Sequence(vec![
        UpdateExpr::Apply(q("/r/a[1]"), Action::Rename(Name::unqualified("b"))),
        UpdateExpr::Apply(q("/r/a[1]"), Action::ReplaceValue("new".into())),
        UpdateExpr::Apply(q("/r/a"), Action::Delete),
        UpdateExpr::Apply(q("/r/b"), Action::Delete),
    ]);
    let list = plan.plan(&d, &DynamicContext::default()).unwrap();
    assert_eq!(list.snapshot(), d.metadata());
    assert_eq!(
        list.entries().iter().map(|u| u.target).collect::<Vec<_>>(),
        [2, 2, 2, 5].map(|pre| d.node_ref(pre).unwrap())
    );
    assert_eq!(d.query("string(/r/a[1])").unwrap(), ["old"]);
}
#[test]
fn conflicts_are_atomic_across_lists() {
    let d = doc();
    for (action, expected) in [
        (Action::Rename(Name::unqualified("b")), XUDY0015),
        (Action::ReplaceNode(vec![]), XUDY0016),
        (Action::ReplaceValue("x".into()), XUDY0017),
    ] {
        let update = |pre| PendingUpdate {
            target: d.node_ref(pre).unwrap(),
            action: action.clone(),
        };
        let mut list = PendingUpdateList::new(&d);
        list.push(update(2)).unwrap();
        let mut other = PendingUpdateList::new(&d);
        other.push(update(5)).unwrap();
        other.push(update(2)).unwrap();
        assert_eq!(code(list.merge(other).unwrap_err()), expected);
        assert_eq!(list.entries().len(), 1);
        list.push(update(5)).unwrap();
        assert_eq!(code(list.push(update(2)).unwrap_err()), expected);
        assert_eq!(list.entries().len(), 2);
    }
}
#[test]
fn rejects_foreign_missing_and_constructed_targets() {
    let d = doc();
    let other = doc();
    let mut list = PendingUpdateList::new(&d);
    let mut missing = d.node_ref(1).unwrap();
    missing.node_id = u64::MAX;
    for target in [other.node_ref(1).unwrap(), missing] {
        assert!(matches!(
            list.push(PendingUpdate {
                target,
                action: Action::Delete
            }),
            Err(UpdateError::InvalidTarget)
        ));
    }
    assert!(matches!(
        list.merge(PendingUpdateList::new(&other)),
        Err(UpdateError::SnapshotMismatch)
    ));
    let mut ctx = DynamicContext::default();
    ctx.bind_document("urn:other", &other);
    for source in ["<a/>", "doc('urn:other')/r"] {
        assert!(matches!(
            UpdateExpr::Apply(q(source), Action::Delete).plan(&d, &ctx),
            Err(UpdateError::InvalidTarget)
        ));
    }
}
#[test]
fn operand_errors_and_repeatable_inserts() {
    let d = doc();
    let attr = Node::stored(&d, 3).unwrap();
    let text = Node::stored(&d, 4).unwrap();
    for (source, action, expected) in [
        ("()", Action::Rename(Name::unqualified("b")), XUDY0027),
        ("1", Action::Delete, XUTY0007),
        ("/r/a", Action::ReplaceValue("x".into()), XUTY0008),
        (
            "/r/a/text()",
            Action::Rename(Name::unqualified("b")),
            XUTY0012,
        ),
        (
            "/r/a/@id",
            Action::ReplaceNode(vec![text.clone()]),
            XUTY0011,
        ),
        ("/r", Action::ReplaceNode(vec![attr.clone()]), XUTY0010),
        (
            "/",
            Action::Insert(Placement::Into, vec![attr.clone()]),
            XUTY0022,
        ),
        (
            "/r",
            Action::Insert(Placement::Before, vec![attr.clone()]),
            XUDY0030,
        ),
        (
            "/r",
            Action::Insert(Placement::Last, vec![text.clone(), attr]),
            XUTY0004,
        ),
    ] {
        assert_eq!(
            code(
                UpdateExpr::Apply(q(source), action)
                    .plan(&d, &DynamicContext::default())
                    .unwrap_err()
            ),
            expected
        );
    }
    let insert = UpdateExpr::Apply(q("/r"), Action::Insert(Placement::First, vec![text]));
    let mut list = insert.plan(&d, &DynamicContext::default()).unwrap();
    list.merge(insert.plan(&d, &DynamicContext::default()).unwrap())
        .unwrap();
    assert_eq!(list.entries().len(), 2);
}

#[test]
fn parse_and_plan_update_sequence() {
    let d = doc();
    let query = q(r#"declare namespace p="urn:book";
        (insert node <b>{ /r/a[1]/@id }</b> as first into /r,
         replace node /r/a[2] with (<c/>, <d/>),
         replace value of node /r/a[1]/@id with (2, 3),
         rename node /r/a[1] as "p:book",
         delete nodes /r/a)"#);
    assert_eq!(query.expression_class(), ExpressionClass::Updating);
    assert_eq!(
        query.evaluate(&DynamicContext::default()).unwrap_err().code,
        XUST0001
    );
    let list = query.plan_updates(&d, &DynamicContext::default()).unwrap();
    let entries = list.entries();
    assert_eq!(entries.len(), 6);
    let Action::Insert(Placement::First, nodes) = &entries[0].action else {
        panic!()
    };
    let mut xml = vec![];
    nodes[0].write_xml(&mut xml).unwrap();
    assert_eq!(String::from_utf8(xml).unwrap(), r#"<b id="1"/>"#);
    assert!(matches!(&entries[1].action,Action::ReplaceNode(n) if n.len()==2));
    assert!(matches!(&entries[2].action,Action::ReplaceValue(v) if v=="2 3"));
    assert!(
        matches!(&entries[3].action,Action::RenameComputed{prefix,name} if prefix=="p" && name.uri=="urn:book" && name.local=="book")
    );
    assert_eq!(entries[4].target, d.node_ref(2).unwrap());
    assert_eq!(entries[5].target, d.node_ref(5).unwrap());
}
#[test]
fn update_bindings_and_content() {
    let d = doc();
    let ctx = DynamicContext::default();
    let list=q("for $a at $i in /r/a return if ($i eq 1) then replace value of node $a with $i else delete node $a").plan_updates(&d,&ctx).unwrap();
    assert_eq!(list.entries().len(), 2);
    assert!(matches!(&list.entries()[0].action,Action::ReplaceValue(s) if s=="1"));
    for (syntax, expected) in [
        ("into", Placement::Into),
        ("as last into", Placement::Last),
        ("before", Placement::Before),
        ("after", Placement::After),
    ] {
        let list = q(&format!(
            "insert nodes (1, 2, document {{ <b/> }}) {syntax} /r/a[1]"
        ))
        .plan_updates(&d, &ctx)
        .unwrap();
        assert!(
            matches!(&list.entries()[0].action,Action::Insert(pos,n) if pos==&expected && n.len()==2 && n[0].string_value()=="1 2")
        );
    }
}
#[test]
fn update_syntax_errors_and_boundaries() {
    for source in [
        "delete node /r, 1",
        "insert node (delete node /r) into /r",
        "count(delete node /r)",
        "<a>{delete node /r}</a>",
        "if (false()) then delete node /r else 1",
        "let $a := delete node /r return ()",
    ] {
        assert_eq!(
            Query::xquery(source).unwrap_err().code,
            XUST0001,
            "{source}"
        );
    }
    for source in [
        "insert node <a/> as first /r",
        "replace value node /r with 1",
        "rename node /r with 'x'",
        "replace node /r",
        "delete node",
    ] {
        assert_eq!(
            Query::xquery(source).unwrap_err().code,
            XPST0003,
            "{source}"
        );
    }
    assert!(Query::xpath("delete node /r").is_err());
    assert_eq!(
        q("/insert/delete/rename/replace").expression_class(),
        ExpressionClass::Simple
    );
    let d = doc();
    for (source, expected) in [
        ("delete node 42", XUTY0007),
        ("rename node /r/a as 'x'", XUTY0012),
        ("replace node /r/missing with ()", XUDY0027),
        ("rename node /r as 'x', rename node /r as 'y'", XUDY0015),
    ] {
        assert_eq!(
            code(
                q(source)
                    .plan_updates(&d, &DynamicContext::default())
                    .unwrap_err()
            ),
            expected
        );
    }
}

#[test]
fn caught_errors_discard_only_protected_updates() {
    let d = doc();
    let query = q(
        "delete node /r/a[2], try { rename node /r as 'failed', error() } catch * { rename node /r as 'ok' }",
    );
    let list = query.plan_updates(&d, &DynamicContext::default()).unwrap();
    assert_eq!(list.entries().len(), 2);
    assert!(
        matches!(&list.entries()[1].action,Action::RenameComputed{name,..} if name.local=="ok")
    );
}
