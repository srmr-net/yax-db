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

fn transformed(source: &str) -> Result<String, yax_db::query::Error> {
    let d = doc();
    let mut ctx = DynamicContext::default();
    ctx.set_focus(
        yax_db::query::Item::Node(Node::stored(&d, 0).unwrap()),
        1,
        1,
    )
    .unwrap();
    let query = Query::xquery(source)?;
    assert_eq!(query.expression_class(), ExpressionClass::Simple);
    let value = query.evaluate_xml(&ctx)?;
    assert_eq!(d.query("string(/r/a[1])").unwrap(), ["old"]);
    Ok(value)
}

#[test]
fn transform_applies_to_private_tree() {
    let result = transformed(
        r#"copy $c := /r
        modify (rename node $c as "books",
                replace value of node $c/a[1]/@id with 2,
                replace node $c/a[1]/text() with <b/>,
                delete node $c/a[2],
                insert node <first/> as first into $c,
                insert node <last/> as last into $c,
                insert node <before/> before $c/a[2],
                insert node <after/> after $c/a[2])
        return $c"#,
    )
    .unwrap();
    assert_eq!(
        result,
        r#"<books><first/><a id="2"><b/></a><before/><after/><last/></books>"#
    );
    assert_eq!(
        transformed("copy $x := /r/a[1] modify () return ($x is /r/a[1], empty($x/..))").unwrap(),
        "false true"
    );
}
#[test]
fn transform_bindings_are_sequential_and_isolated() {
    assert_eq!(transformed(r#"copy $a := <r><n>old</n></r>, $b := $a/n
        modify (replace value of node $a/n with "new", insert node $b into $a, rename node $b as "copy")
        return ($a,$b)"#).unwrap(),"<r><n>new</n><n>old</n></r><copy>old</copy>");
    assert_eq!(transformed(r#"for $n in /r/a return copy $c := $n modify insert node attribute x {1} into $c return $c"#).unwrap(),r#"<a id="1" x="1">old</a><a x="1"/>"#);
    assert_eq!(
        transformed("copy $d := / modify delete node $d/r/a[2] return $d/r").unwrap(),
        r#"<r><a id="1">old</a></r>"#
    );
    assert_eq!(
        transformed("copy $a := /r/a/@id modify replace value of node $a with 3 return string($a)")
            .unwrap(),
        "3"
    );
}
#[test]
fn transform_errors_are_scoped() {
    for (source, expected) in [
        ("copy $x := () modify () return $x", XUTY0013),
        ("copy $x := /r/a modify () return $x", XUTY0013),
        ("copy $x := 1 modify () return $x", XUTY0013),
        ("copy $x := /r modify delete node /r/a return $x", XUDY0014),
        ("copy $x := /r modify 1 return $x", XUST0002),
        (
            "count(copy $x := /r modify () return delete node $x)",
            XUST0001,
        ),
        ("copy $x := delete node /r modify () return $x", XUST0001),
        (
            "copy $x := /r modify (rename node $x as 'a',rename node $x as 'b') return $x",
            XUDY0015,
        ),
        (
            "copy $x := /r modify insert node attribute id {2} into $x/a[1] return $x",
            XUDY0021,
        ),
        (
            "copy $x := /r modify replace node $x with <a/> return $x",
            XUDY0009,
        ),
    ] {
        assert_eq!(transformed(source).unwrap_err().code, expected, "{source}");
    }
}

#[test]
fn nested_transforms_do_not_leak_updates_or_bindings() {
    assert_eq!(
        transformed(
            r#"let $x := <old/> return (
        copy $x := <outer/> modify insert node
          (copy $x := <inner/> modify rename node $x as 'changed' return $x)
          into $x return $x, $x)"#
        )
        .unwrap(),
        "<outer><changed/></outer><old/>"
    );
    assert_eq!(
        transformed(
            r#"try {copy $x := /r modify delete node /r return $x} catch err:XUDY0014 { "safe" }"#
        )
        .unwrap(),
        "safe"
    );
    assert_eq!(transformed(r#"copy $x := <r>a<d/>b</r> modify delete node $x/d return (count($x/text()),string($x))"#).unwrap(),"1 ab");
    assert_eq!(transformed(r#"declare namespace p="urn:example"; copy $x := <r/> modify rename node $x as "p:item" return (namespace-uri($x),local-name($x))"#).unwrap(),"urn:example item");
}

#[test]
fn updating_functions_share_the_callers_snapshot() {
    let d = doc();
    let ctx = DynamicContext::default();
    let query = q(r#"
      declare %updating function local:run($items as element()*) {
        if (exists($items)) then (local:change(head($items)), local:run(tail($items))) else ()
      };
      declare %private %updating function local:change($a as element()) {
        rename node $a as "book"
      };
      declare function local:change() { "ordinary" };
      local:run(/r/a)"#);
    assert_eq!(query.expression_class(), ExpressionClass::Updating);
    assert_eq!(query.evaluate(&ctx).unwrap_err().code, XUST0001);
    let list = query.plan_updates(&d, &ctx).unwrap();
    assert_eq!(list.entries().len(), 2);
    for (entry, pre) in list.entries().iter().zip([2, 5]) {
        assert_eq!(entry.target, d.node_ref(pre).unwrap());
        assert!(matches!(&entry.action,Action::RenameComputed{name,..} if name.local=="book"));
    }
    assert_eq!(d.query("count(/r/a)").unwrap(), ["2"]);
    let empty = q("declare %updating function local:nothing() { () }; local:nothing()");
    assert_eq!(empty.expression_class(), ExpressionClass::Updating);
    assert!(empty.plan_updates(&d, &ctx).unwrap().entries().is_empty());
}

#[test]
fn updating_functions_in_transforms_and_imports() {
    use yax_db::query::{Language, StaticContext};
    let mut sc = StaticContext::default();
    sc.register_module(
        "urn:edit",
        "urn:edit-lib",
        r#"
      module namespace e="urn:edit";
      declare %private variable $e:value := "changed";
      declare %private %updating function e:set($a){ replace value of node $a with $e:value };
      declare %updating %public function e:apply($r as element()) {
        e:set($r/a[1]), delete node $r/a[2]
      };"#,
    )
    .unwrap();
    let import = "import module namespace e='urn:edit';";
    let query = sc
        .compile(
            Language::XQuery,
            &format!("{import} copy $c := <r><a/><a/></r> modify e:apply($c) return $c"),
        )
        .unwrap();
    assert_eq!(query.expression_class(), ExpressionClass::Simple);
    assert_eq!(
        query.evaluate_xml(&DynamicContext::default()).unwrap(),
        "<r><a>changed</a></r>"
    );
    let query = sc
        .compile(Language::XQuery, &format!("{import} /r => e:apply()"))
        .unwrap();
    let d = doc();
    assert_eq!(
        query
            .plan_updates(&d, &DynamicContext::default())
            .unwrap()
            .entries()
            .len(),
        2
    );
    assert_eq!(
        sc.compile(Language::XQuery, &format!("{import} e:set(/r)"))
            .unwrap_err()
            .code,
        XPST0017
    );
}

#[test]
fn legacy_updating_declarations_share_annotation_and_linking_rules() {
    use yax_db::query::{Language, StaticContext};
    let mut sc = StaticContext::default();
    sc.register_module(
        "urn:legacy",
        "urn:legacy-lib",
        r#"
        module namespace e="urn:legacy";
        declare updating %public function e:run($n) { e:change($n) };
        declare %private updating function e:change($n) { rename node $n as 'changed' };
    "#,
    )
    .unwrap();
    let import = "import module namespace e='urn:legacy';";
    let query = sc
        .compile(Language::XQuery, &format!("{import} e:run(/r)"))
        .unwrap();
    assert_eq!(query.expression_class(), ExpressionClass::Updating);
    let d = doc();
    let ctx = DynamicContext::default();
    let result = query.plan_updates(&d, &ctx).unwrap().apply().unwrap();
    assert_eq!(result.query("name(/*)").unwrap(), ["changed"]);
    assert_eq!(
        sc.compile(Language::XQuery, &format!("{import} e:change(/r)"))
            .unwrap_err()
            .code,
        XPST0017
    );
    let source = "declare updating function local:noop() { () }; local:noop#0 instance of %updating function(*)";
    assert_eq!(transformed(source).unwrap(), "true");
}

#[test]
fn updating_function_static_errors() {
    for (source, expected) in [
        ("declare %updating variable $x := (); 1", XUST0032),
        ("declare updating variable $x := (); 1", XUST0032),
        (
            "declare updating updating function local:f(){()}; 1",
            XUST0033,
        ),
        (
            "declare updating %simple function local:f(){()}; 1",
            XUST0033,
        ),
        (
            "declare %updating updating function local:f(){()}; 1",
            XUST0033,
        ),
        (
            "declare updating function local:f() as xs:string {()}; 1",
            XUST0028,
        ),
        ("declare updating function local:f(){42}; 1", XUST0002),
        (
            "declare updating function local:f(){()}; count(local:f())",
            XUST0001,
        ),
        (
            "declare %updating %updating function local:f(){()}; 1",
            XUST0033,
        ),
        (
            "declare %simple %updating function local:f(){()}; 1",
            XUST0033,
        ),
        (
            "declare %updating function local:f() as xs:string {()}; 1",
            XUST0028,
        ),
        ("declare %updating function local:f(){42}; 1", XUST0002),
        ("declare function local:f($n){delete node $n}; 1", XUST0001),
        (
            "declare function local:g(){local:f()}; declare %updating function local:f(){()}; 1",
            XUST0001,
        ),
        (
            "declare %updating function local:f(){()}; count(local:f())",
            XUST0001,
        ),
        (
            "declare %updating function local:f(){()}; <r>{local:f()}</r>",
            XUST0001,
        ),
        (
            "declare %updating function local:f(){()}; let $x := local:f() return ()",
            XUST0001,
        ),
        (
            "declare %updating function local:f(){()}; local:f(), 1",
            XUST0001,
        ),
        (
            "declare %updating function local:f(){()}; local:f(1)",
            XPST0017,
        ),
    ] {
        let e = Query::xquery(source).unwrap_err();
        assert_eq!(e.code, expected, "{source}");
        assert_eq!(e.phase, ErrorPhase::Static);
    }
}

#[test]
fn updating_function_conflicts_and_dynamic_invocation() {
    let decl = "declare %updating function local:f($x as element()) {rename node $x as 'b'};";
    for (body, expected) in [
        (
            "copy $x := /r modify (local:f($x), local:f($x)) return $x",
            XUDY0015,
        ),
        ("copy $x := /r modify local:f(/r) return $x", XUDY0014),
        ("copy $x := /r modify local:f(1) return $x", XPTY0004),
        ("let $f := local:f#1 return $f(/r)", XUDY0038),
        ("local:f(?)(/r)", XUDY0038),
    ] {
        assert_eq!(
            transformed(&format!("{decl} {body}")).unwrap_err().code,
            expected,
            "{body}"
        );
    }
    assert_eq!(transformed(&format!("{decl} copy $x := /r modify try {{local:f($x),error()}} catch * {{ local:f($x) }} return name($x)")).unwrap(),"b");
}

#[test]
fn updating_function_in_a_simple_wrapper_and_named_reference() {
    let decl =
        "declare %updating function local:clear($d as document-node()) {delete nodes $d/r/a};";
    let wrapper = "declare %simple function local:preview($d){copy $c := $d modify local:clear($c) return $c};";
    assert_eq!(
        transformed(&format!("{wrapper} {decl} local:preview(/)")).unwrap(),
        "<r/>"
    );
    assert_eq!(
        transformed(&format!(
            "{decl} copy $c := / modify local:clear($c) return $c"
        ))
        .unwrap(),
        "<r/>"
    );
    assert_eq!(
        transformed(&format!("{decl} function-arity(local:clear#1)")).unwrap(),
        "1"
    );
    assert_eq!(
        transformed(&format!(
            "{decl} function-lookup(xs:QName('local:clear'),1)(/)"
        ))
        .unwrap_err()
        .code,
        XUDY0038
    );
}

#[test]
fn updating_closures_capture_values_and_use_the_invoking_transform() {
    let result = transformed(
        r#"
        declare function local:make($name as xs:string) as %updating function(*) {
            %updating function($n as element()) { rename node $n as $name }
        };
        let $f := local:make("renamed")
        return (
            copy $c := <a/> modify invoke updating $f($c) return $c,
            copy $c := <b/> modify invoke (: comment :) updating $f($c) return $c
        )"#,
    )
    .unwrap();
    assert_eq!(result, "<renamed/><renamed/>");
    assert_eq!(
        transformed(
            r#"
        declare variable $f := function($n) { local:remove($n) };
        declare %updating function local:remove($n) { delete node $n };
        copy $c := <r><x/><y/></r> modify invoke updating $f($c/x) return $c"#
        )
        .unwrap(),
        "<r><y/></r>"
    );
}

#[test]
fn dynamic_updates_plan_and_propagate_through_coercion_and_partials() {
    let query = q(r#"
        declare %updating function local:apply(
            $f as %updating("required") function(element()) as item()*, $n
        ) { invoke updating $f($n) };
        let $rename := %updating function($name,$node) { rename node $node as $name }
        return local:apply($rename("b",?), /r/a[1])"#);
    assert_eq!(query.expression_class(), ExpressionClass::Updating);
    let d = doc();
    let list = query.plan_updates(&d, &DynamicContext::default()).unwrap();
    assert_eq!(list.entries().len(), 1);
    assert_eq!(list.entries()[0].target, d.node_ref(2).unwrap());
    assert!(matches!(&list.entries()[0].action,Action::RenameComputed{name,..} if name.local=="b"));
    for call in [
        "local:del#1($c/x)",
        "function-lookup(xs:QName('local:del'),1)($c/x)",
        "local:del(?)($c/x)",
        "%updating function($x){delete node $x}($c/x)",
        "(if(true()) then local:del#1 else ( ))($c/x)",
    ] {
        let source = format!(
            "declare %updating function local:del($node){{delete node $node}}; copy $c := <r><x/></r> modify invoke updating {call} return $c"
        );
        assert_eq!(transformed(&source).unwrap(), "<r/>", "{call}");
    }
}

#[test]
fn update_category_assertions_match_function_items() {
    let source = r#"
        let $f := function($n as element()) { delete node $n }
        let $s := function(){()}
        return (
            $f instance of %updating function(*),
            $f instance of %updating("required") function(element()) as item()*,
            $f instance of %updating function(xs:string) as item()*,
            $f instance of %simple function(*),
            $f instance of function(*),
            $s instance of %updating function(*),
            $s instance of %updating("required") function(*),
            $s instance of %updating("prohibited") function(*),
            $f instance of %updating("allowed") function(*),
            map{} instance of %updating("required") function(*),
            typeswitch($f) case %updating("required") function(*) return "u" default return "s"
        )"#;
    assert_eq!(
        transformed(source).unwrap(),
        "true true false false false true false true true false u"
    );
    assert_eq!(
        transformed("copy $c := /r modify invoke updating function(){()}() return name($c)")
            .unwrap(),
        "r"
    );
}

#[test]
fn dynamic_update_errors_and_rollback() {
    let decl =
        "let $f := %updating function($node as element()) { rename node $node as 'x' } return ";
    for (body, code) in [
        ("$f(/r)", XUDY0038),
        ("count(invoke updating $f(/r))", XUST0001),
        ("invoke updating $f(?)", XPST0003),
        ("invoke updating $f", XPST0003),
        (
            "copy $c := /r modify invoke updating $f() return $c",
            XPTY0004,
        ),
        (
            "copy $c := /r modify invoke updating ($f,$f)($c) return $c",
            XPTY0004,
        ),
        (
            "copy $c := /r modify invoke updating $f($c/a/@id) return $c",
            XPTY0004,
        ),
        (
            "copy $c := /r modify invoke updating <x/>() return $c",
            XPTY0004,
        ),
        (
            "copy $c := /r modify invoke updating $f(/r) return $c",
            XUDY0014,
        ),
        (
            "copy $c := /r modify (invoke updating $f($c),invoke updating $f($c)) return $c",
            XUDY0015,
        ),
        ("$f instance of %updating %simple function(*)", XUST0034),
        (
            "let $s as function(element()) as item()* := $f return $s",
            XPTY0004,
        ),
    ] {
        assert_eq!(
            transformed(&format!("{decl}{body}")).unwrap_err().code,
            code,
            "{body}"
        );
    }
    for (source, code) in [
        ("%simple function($x){delete node $x}", XUST0001),
        ("%updating function(){1}", XUST0002),
        ("%updating %simple function(){()}", XUST0033),
        ("function($n) as item()* {delete node $n}", XUST0028),
    ] {
        assert_eq!(Query::xquery(source).unwrap_err().code, code);
    }
    assert_eq!(transformed(&format!("{decl}copy $c := <a/> modify try {{invoke updating $f($c), error()}} catch * {{invoke updating $f($c)}} return $c")).unwrap(),"<x/>");
}

#[test]
fn host_can_inspect_updating_items_without_capturing_an_update_list() {
    use yax_db::query::{Item, StaticContext};
    let ctx = DynamicContext::default();
    let items = q("%updating function() { () }").evaluate(&ctx).unwrap();
    let [Item::Function(f)] = items.as_slice() else {
        panic!()
    };
    assert!(f.is_updating());
    assert_eq!(f.invoke(vec![]).unwrap_err(), XUDY0038);
    let sc = StaticContext::default();
    assert!(
        sc.matches_type(&items, "%updating('required') function(*)")
            .unwrap()
    );
    assert!(!sc.matches_type(&items, "function(*)").unwrap());
    assert!(Query::xpath("invoke updating $f()").is_err());
    assert_eq!(
        Query::xquery("declare %updating function local:f(){()}; invoke updating local:f()")
            .unwrap_err()
            .code,
        XPST0003
    );
}

#[test]
fn lookup_exposes_the_categories_visible_in_the_module() {
    assert_eq!(
        transformed(
            r#"declare %updating function local:f(){()};
        (function-lookup#2 instance of function(xs:QName,xs:integer) as %updating function(*)?,
         function-lookup#2 instance of function(xs:QName,xs:integer) as function(*)?,
         function-lookup(xs:QName("local:f"),0) instance of %updating("required") function(*))"#
        )
        .unwrap(),
        "true false true"
    );
}

#[test]
fn transform_with_scopes_focus_and_returns_fresh_copies() {
    let result = transformed(
        r#"
        let $original := /r/a[1]
        let $copy := $original transform with {
            replace value of node . with concat(position(), '/', last()),
            rename node . as 'copy'
        }
        return <result same="{$original is $copy}">{$copy, /r/a[1]}</result>
    "#,
    )
    .unwrap();
    assert_eq!(
        result,
        r#"<result same="false"><copy id="1">1/1</copy><a id="1">old</a></result>"#
    );
    assert_eq!(transformed("<r><a/></r> transform with { replace node a with (a transform with { rename node . as 'b' }) }").unwrap(),"<r><b/></r>");
}

#[test]
fn transform_with_checks_operand_body_and_precedence() {
    for (source, expected) in [
        ("() transform with {}", XUTY0013),
        ("/r/a transform with {}", XUTY0013),
        ("-<n>1</n> transform with {}", XUTY0013),
        ("<n/> transform with { 1 }", XUST0002),
        ("(delete node /r) transform with {}", XUST0001),
        (
            "let $x := /r return $x transform with { delete node $x/a }",
            XUDY0014,
        ),
        ("<n/> transform with {} transform with {}", XPST0003),
        ("<n/> transform with {} ! name()", XPST0003),
    ] {
        assert_eq!(transformed(source).unwrap_err().code, expected, "{source}");
    }
    assert_eq!(
        transformed("<n>3</n> transform with {} cast as xs:integer + 2").unwrap(),
        "5"
    );
    assert!(Query::xpath("a transform with {}").is_err());
}

#[test]
fn source_free_updates_rebuild_each_target_tree_once() {
    let query = q(r#"let $a := <a><x>old</x></a>, $b := <b/>
        return (insert node $a/x into $b, rename node $a/x as 'y',
                replace value of node $a/x with 'new', insert node <z/> into $b)"#);
    let roots = query
        .apply_constructed_updates(&DynamicContext::default())
        .unwrap();
    let xml: Vec<_> = roots
        .iter()
        .map(|root| {
            assert!(root.reference().is_none());
            let mut bytes = vec![];
            root.write_xml(&mut bytes).unwrap();
            String::from_utf8(bytes).unwrap()
        })
        .collect();
    assert_eq!(xml, ["<b><x>old</x><z/></b>", "<a><y>new</y></a>"]);
}

#[test]
fn source_free_updates_rollback_roots_and_conflicts() {
    let d = doc();
    let ctx = DynamicContext::default();
    let roots = q(r#"let $x := <x/> return try {
        delete node <abandoned/>, rename node $x as 'wrong', error()
    } catch * { rename node $x as 'right' }"#)
    .apply_constructed_updates(&ctx)
    .unwrap();
    assert_eq!(roots.len(), 1);
    let mut xml = vec![];
    roots[0].write_xml(&mut xml).unwrap();
    assert_eq!(xml, b"<right/>");
    for (source, expected) in [
        (
            "let $x := <x/> return (rename node $x as 'a', rename node $x as 'b')",
            XUDY0015,
        ),
        (
            "delete node <ok/>, insert node attribute id {2} into <a id='1'/>",
            XUDY0021,
        ),
        ("replace node <x/> with <y/>", XUDY0009),
        ("delete node 42", XUTY0007),
        ("42", XUST0002),
    ] {
        assert_eq!(
            code(q(source).apply_constructed_updates(&ctx).unwrap_err()),
            expected,
            "{source}"
        );
    }
    assert!(q("()").apply_constructed_updates(&ctx).unwrap().is_empty());
    assert!(
        q("delete node /r")
            .apply_constructed_updates(&DynamicContext::document(&d))
            .is_err()
    );
    assert!(q("delete node <x/>").plan_updates(&d, &ctx).is_err());
}

#[test]
fn update_conflicts_are_checked_at_their_merge_boundary() {
    for (first, second, code) in [
        ("rename node . as 'a'", "rename node . as 'b'", XUDY0015),
        (
            "replace node x with <b/>",
            "replace node x with <c/>",
            XUDY0016,
        ),
        (
            "replace value of node x with 1",
            "replace value of node x with 2",
            XUDY0017,
        ),
    ] {
        let protected = format!(
            "<r><x/></r> transform with {{try {{ {first}, {second} }} catch * {{ delete node x }} }}"
        );
        assert_eq!(transformed(&protected).unwrap(), "<r/>");
        let merged = format!(
            "<r><x/></r> transform with {{ {first}, try {{ {second} }} catch * {{ () }} }}"
        );
        assert_eq!(transformed(&merged).unwrap_err().code, code);
    }
    let nested = "<r/> transform with { try { rename node . as 'a', try { rename node . as 'b' } catch * { () } } catch err:XUDY0015 { rename node . as 'caught' } }";
    assert_eq!(transformed(nested).unwrap(), "<caught/>");
}

#[test]
fn modify_checks_ownership_only_for_surviving_updates() {
    let invalid =
        "let $x := <x/> return <a/> transform with { try { delete node $x } catch * { () } }";
    assert_eq!(transformed(invalid).unwrap_err().code, XUDY0014);
    let discarded = "let $x := <x/> return <a/> transform with { try { delete node $x, error() } catch err:FOER0000 { insert node <b/> into . } }";
    assert_eq!(transformed(discarded).unwrap(), "<a><b/></a>");
}

#[test]
fn new_namespace_bindings_reach_literal_descendants_and_stop_at_shadowing() {
    for update in [
        "rename node . as 'p:r'",
        "rename node @id as 'p:id'",
        "insert node attribute p:new {1} into .",
        "replace node @id with attribute p:new {1}",
    ] {
        for (mode, expected) in [("inherit", "new"), ("no-inherit", "absent")] {
            let query = format!(
                r#"declare copy-namespaces preserve, {mode};
                declare namespace p="new";
                let $r := <r id="1"><a><b/></a><c xmlns:p="local"><d/></c></r> transform with {{ {update} }}
                return string-join((namespace-uri-for-prefix('p',$r),
                    (namespace-uri-for-prefix('p',$r/a/b),'absent')[1],
                    namespace-uri-for-prefix('p',$r/c/d)), ',')"#
            );
            assert_eq!(
                transformed(&query).unwrap(),
                format!("new,{expected},local"),
                "{query}"
            );
        }
    }
}

#[test]
fn updating_return_stages_private_and_bound_targets_together() {
    let d = doc();
    let query = q("declare revalidation skip;
        copy $c := /r modify delete node $c/a[2]
        return (rename node $c/a as 'new', insert node <stored/> into /r,
                put($c,'urn:copy'), put(/r,'urn:db'))");
    assert_eq!(query.expression_class(), ExpressionClass::Updating);
    let ctx = DynamicContext::document(&d);
    let result = query.apply_updates_with_puts(&[&d], &ctx).unwrap();
    assert_eq!(result.constructed.len(), 1);
    assert_eq!(result.documents.len(), 1);
    assert_eq!(result.puts[0].bytes, br#"<r><new id="1">old</new></r>"#);
    assert_eq!(
        result.puts[1].bytes,
        br#"<r><a id="1">old</a><a/><stored/></r>"#
    );
    assert!(query.apply_updates_with_puts(&[], &ctx).is_err());
    assert_eq!(d.query("count(/r/stored)").unwrap(), ["0"]);
}

#[test]
fn revalidation_modes_are_checked_statically() {
    for (mode, expected) in [
        ("skip; declare revalidation skip", XUST0003),
        ("strict", XUST0026),
        ("lax", XUST0026),
        ("unknown", XPST0003),
    ] {
        let err = Query::xquery(&format!("declare revalidation {mode}; ()"))
            .err()
            .unwrap();
        assert_eq!(err.code, expected);
        assert_eq!(err.phase, ErrorPhase::Static);
    }
}

#[test]
fn recursive_updates_share_the_pending_list() {
    assert_eq!(
        transformed(
            "declare %updating function local:add($n, $i) {
        if ($i gt 0) then (insert node <x/> into $n, local:add($n, $i - 1)) else ()
    }; count((<a/> transform with {local:add(.,500)})/x)"
        )
        .unwrap(),
        "500"
    );
}
