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
