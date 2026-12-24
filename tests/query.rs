use yax_db::{
    Document,
    query::{
        Atomic, ConstructedTree, DynamicContext, Item, Language, Node, QName, Query, StaticContext,
    },
};

#[test]
fn shared_subset_preserves_sequence_values() {
    let doc = Document::from_xml("<r><a id='1'>a<a id='2'>b</a>c</a><a id='3'/></r>").unwrap();
    for (source, expected) in [
        ("/", vec!["abc"]),
        ("/r", vec!["abc"]),
        ("//a", vec!["abc", "b", ""]),
        ("//a//a", vec!["b"]),
        ("//@id", vec!["1", "2", "3"]),
        ("//a//@id", vec!["1", "2", "3"]),
        ("count(//a)", vec!["3"]),
        ("string(/r)", vec!["abc"]),
        ("data(//a/@id)", vec!["1", "2", "3"]),
        ("boolean(//missing)", vec!["false"]),
        ("exists(//a)", vec!["true"]),
        ("empty(())", vec!["true"]),
        ("(1, (2, 3), (), 'a''b')", vec!["1", "2", "3", "a'b"]),
        (
            "let $n := //a return ($n, count($n))",
            vec!["abc", "b", "", "3"],
        ),
    ] {
        for query in [Query::xpath(source), Query::xquery(source)] {
            let result = query
                .unwrap()
                .evaluate(&DynamicContext::document(&doc))
                .unwrap();
            assert_eq!(
                result.iter().map(Item::string_value).collect::<Vec<_>>(),
                expected,
                "{source}"
            );
        }
    }
    assert_eq!(doc.query_typed("//a[1]").unwrap().len(), 2);
    assert_eq!(doc.query("//a[1]").unwrap(), ["abc", "b"]);
}

#[test]
fn identity_is_tree_local_and_atomization_is_typed() {
    let xml = "<a>1</a>";
    let doc = Document::from_xml(xml).unwrap();
    let other = Document::from_xml(xml).unwrap();
    let tree = ConstructedTree::new(other);
    let result = doc
        .query_typed("(/a, data(/a), string(/a), 1, 1.00, 1e0, true())")
        .unwrap();
    let Item::Node(first) = result[0].clone() else {
        panic!()
    };
    assert_eq!(first, Node::stored(&doc, 1).unwrap());
    assert_eq!(first.reference(), doc.node_ref(1));
    assert_eq!(result[1], Item::Atomic(Atomic::UntypedAtomic("1".into())));
    assert_eq!(result[2], Item::Atomic(Atomic::String("1".into())));
    assert!(matches!(result[3], Item::Atomic(Atomic::Integer(1))));
    assert!(matches!(result[4], Item::Atomic(Atomic::Decimal(_))));
    assert!(matches!(result[5], Item::Atomic(Atomic::Double(1.0))));
    assert!(matches!(result[6], Item::Atomic(Atomic::Boolean(true))));
    let mut ctx = DynamicContext::default();
    ctx.set_focus(Item::Node(tree.node(0).unwrap()), 1, 1)
        .unwrap();
    let Item::Node(copy) = Query::xpath("/a").unwrap().evaluate(&ctx).unwrap()[0].clone() else {
        panic!()
    };
    assert_ne!(first, copy);
    assert_eq!(copy, tree.node(1).unwrap());
    assert_eq!(copy.reference(), None);
}

#[test]
fn namespaces_external_variables_focus_and_shadowing() {
    let doc = Document::from_xml("<a xmlns='urn:a' id='7'/>").unwrap();
    let mut sc = StaticContext::default();
    sc.namespace("", "urn:a");
    sc.namespace("p", "urn:a");
    let q = sc
        .compile(
            Language::XQuery,
            r#"xquery version "3.1"; (: outer (: inner :) :)
      (/a/@id, /p:a, $p:x, (let $p:x:=2 return $p:x), $p:x, position(), last(), .)"#,
        )
        .unwrap();
    let mut ctx = DynamicContext::document(&doc);
    ctx.bind(
        QName {
            uri: "urn:a".into(),
            local: "x".into(),
        },
        vec![Item::Atomic(Atomic::Integer(9))],
    );
    assert!(
        ctx.set_focus(Item::Node(Node::stored(&doc, 1).unwrap()), 0, 3)
            .is_err()
    );
    ctx.set_focus(Item::Node(Node::stored(&doc, 1).unwrap()), 2, 3)
        .unwrap();
    let result = q.evaluate(&ctx).unwrap();
    assert_eq!(
        result.iter().map(Item::string_value).collect::<Vec<_>>(),
        ["7", "", "9", "2", "9", "2", "3", ""]
    );
    assert_eq!(result[1], result[7]);
}

#[test]
fn diagnostics_are_located_and_nesting_is_bounded() {
    let err = Query::xpath("('é',\n  'é', p:x)").unwrap_err();
    assert_eq!((err.line, err.column), (2, 8));
    for invalid in [
        "",
        "xquery version '3.1'; 1",
        "'oops",
        "(: unclosed",
        "(/r,)",
        "1e+",
        "/a/",
        "$",
        "1 2",
        "//",
        "let $x:=1",
        "1:2",
    ] {
        assert!(Query::xpath(invalid).is_err(), "{invalid}");
    }
    assert!(Query::xpath(&"(".repeat(5000)).is_err());
    for source in ["boolean((1,2))", "position()", "$absent", "string((1,2))"] {
        assert!(
            Query::xpath(source)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .is_err()
        );
    }
}

#[test]
fn string_references_depend_on_the_language() {
    let ctx = DynamicContext::default();
    assert_eq!(
        Query::xquery("'&amp;&#233;'")
            .unwrap()
            .evaluate(&ctx)
            .unwrap()[0]
            .string_value(),
        "&é"
    );
    assert_eq!(
        Query::xpath("'&amp;'").unwrap().evaluate(&ctx).unwrap()[0].string_value(),
        "&amp;"
    );
    assert!(Query::xquery("'&missing;'").is_err());
    assert!(Query::xpath("count()").is_err());
}

#[test]
fn compiled_paths_reuse_owned_and_mapped_snapshots() {
    let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("tree");
    let doc = Document::from_xml("<r><a>long external value é</a></r>").unwrap();
    doc.save_new(&path).unwrap();
    let query = Query::xpath("/r/a").unwrap();
    // SAFETY: this private file stays immutable for the mapping's lifetime.
    let mapped = unsafe { Document::open_mapped(&path) }.unwrap();
    let Item::Node(a) = query.evaluate(&DynamicContext::document(&doc)).unwrap()[0].clone() else {
        panic!()
    };
    let Item::Node(b) = query.evaluate(&DynamicContext::document(&mapped)).unwrap()[0].clone()
    else {
        panic!()
    };
    assert_ne!(a, b);
    assert_eq!(a.reference(), b.reference());
    assert_eq!(b.string_value(), "long external value é");
    drop(mapped);
    std::fs::remove_dir_all(dir).unwrap();
}
