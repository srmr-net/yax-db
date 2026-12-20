use yax_db::{
    Document,
    query::{DynamicContext, ErrorCode::*, ErrorPhase, Item, Query},
};

fn check(source: &str, expected: &[&str]) {
    for query in [Query::xpath(source), Query::xquery(source)] {
        let values = query.unwrap().evaluate(&DynamicContext::default()).unwrap();
        assert_eq!(
            values.iter().map(Item::string_value).collect::<Vec<_>>(),
            expected,
            "{source}"
        );
    }
}

#[test]
fn effective_boolean_and_lazy_branches() {
    check(
        "if (()) then error() else 'empty',
           if (0) then . else 2,
           if (xs:double('NaN')) then 1 div 0 else 'nan',
           if ('false') then 'nonempty' else error(),
           if (true()) then () else xs:int('invalid')",
        &["empty", "2", "nan", "nonempty"],
    );
    for source in [
        "if (1, 2) then 1 else 2",
        "if (xs:date('2020-01-01')) then 1 else 2",
    ] {
        let err = Query::xpath(source)
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_err();
        assert_eq!((err.code, err.phase), (FORG0006, ErrorPhase::Dynamic));
    }
    let err = Query::xpath("if (false()) then 10 else\n  1 div 0")
        .unwrap()
        .evaluate(&DynamicContext::default())
        .unwrap_err();
    assert_eq!((err.code, err.line, err.column), (FOAR0001, 2, 5));
}

#[test]
fn nesting_precedence_and_sequence_boundaries() {
    check(
        "if (true()) then if (false()) then 0 else (1,2) else 3,4",
        &["1", "2", "4"],
    );
    check(
        "if (if (0) then 1 else 0) then 1 else if (true()) then 2+3*4 else 7",
        &["14"],
    );
    check(
        "let $x := 7 return concat(if ($x gt 4) then $x else 1, '!', (if (1) then 2 else 3) + 1)",
        &["7!3"],
    );
    check(
        "if (some $i in 1 to 3 satisfies $i eq 3) then (4,5)[2] else ()",
        &["5"],
    );
}

#[test]
fn predicates_preserve_focus_and_node_identity() {
    let doc = Document::from_xml("<r><if>one</if><then>two</then><else>three</else></r>").unwrap();
    let source = "(if (/r/if, 0) then /r/then else /r/else) is /r/then,
        /r/*[if (position() = last()) then true() else 1],
        /r/* ! (if (position() eq 2) then . else ())";
    let q = Query::xpath(source).unwrap();
    let mut ctx = DynamicContext::document(&doc);
    let values = q.evaluate(&ctx).unwrap();
    ctx.use_indexes(false);
    assert_eq!(values, q.evaluate(&ctx).unwrap());
    assert_eq!(
        values.iter().map(Item::string_value).collect::<Vec<_>>(),
        ["true", "one", "three", "two"]
    );
    assert_eq!(
        doc.query("if (/r/if) then /r/then else /r/else").unwrap(),
        ["two"]
    );
}

#[test]
fn both_branches_are_parsed_and_arity_checked() {
    for source in [
        "if () then 1 else 2",
        "if //item then 1 else 2",
        "if (1 then 2 else 3",
        "if (!true()) then 2 else 3",
        "if (true()) 1 else 2",
        "if (1) then 2",
        "if (1) then 2 else",
        "1 + if (1) then 1 else 2",
    ] {
        assert_eq!(Query::xpath(source).unwrap_err().code, XPST0003, "{source}");
    }
    let err = Query::xquery("if (true()) then 1 else count()").unwrap_err();
    assert_eq!((err.code, err.phase), (XPST0017, ErrorPhase::Static));
    let deep = format!("{}1", "if(0) then 1 else ".repeat(70));
    assert_eq!(Query::xpath(&deep).unwrap_err().code, Unsupported);
}
