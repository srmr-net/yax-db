use super::*;
use crate::{NameKind, Value};
use std::fs;

fn xml(doc: &Document) -> String {
    let mut buf = Vec::new();
    doc.write_xml(&mut buf).unwrap();
    String::from_utf8(buf).unwrap()
}

fn prepare(doc: &Document, edits: &[Edit<'_>]) -> Document {
    rebuild(doc, doc.metadata(), edits).unwrap()
}

fn append(parent: NodeRef, node: New<'_>) -> Edit<'_> {
    Edit::Insert {
        parent,
        before: None,
        node,
    }
}

#[test]
fn move_rename_insert_and_reopen_keep_live_references() {
    let dir = std::env::temp_dir().join(format!("yax-batch-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("base.yax");
    let candidate = dir.join("candidate.yax");
    let original = "<r><a id=\"7\">long external old text</a><b/><c/></r>";
    Document::from_xml(original)
        .unwrap()
        .save_new(&path)
        .unwrap();
    // SAFETY: the private base file stays unchanged until the mapping is dropped.
    #[allow(unsafe_code)]
    let base = unsafe { Document::open_mapped(&path) }.unwrap();
    let r = |p| base.node_ref(p).unwrap();
    let mut old_queries = base.queries();
    assert_eq!(
        old_queries.query("//a[@id='7']").unwrap(),
        ["long external old text"]
    );
    let extra = Document::from_xml("<x key='v'>copied</x>").unwrap();
    let next = prepare(
        &base,
        &[
            Edit::Insert {
                parent: r(1),
                before: Some(r(5)),
                node: New::Subtree(&extra, extra.node_ref(1).unwrap()),
            },
            Edit::Move {
                target: r(2),
                parent: r(5),
                before: None,
            },
            Edit::Rename(
                r(2),
                Name {
                    uri: "urn:n",
                    prefix: "p",
                    local: "item",
                },
            ),
            Edit::Value(r(3), "long external attribute"),
            Edit::Value(r(4), "é"),
            Edit::Delete(r(6)),
        ],
    );
    let expected = "<r><x key=\"v\">copied</x><b><p:item xmlns:p=\"urn:n\" id=\"long external attribute\">é</p:item></b></r>";
    assert_eq!(xml(&next), expected);
    next.save_new(&candidate).unwrap();
    let reopened = Document::open(&candidate).unwrap();
    for doc in [&next, &reopened] {
        assert_eq!(doc.metadata().generation, 2);
        assert_eq!(doc.metadata().next_id, 10);
        assert_eq!(doc.resolve(r(6)), None);
        for (id, pre) in [
            (0, 0),
            (1, 1),
            (5, 5),
            (2, 6),
            (3, 7),
            (4, 8),
            (7, 2),
            (8, 3),
            (9, 4),
        ] {
            assert_eq!(doc.pre_by_id(id), Some(pre));
        }
        assert_eq!(doc.table().parent(6), Some(5));
        assert_eq!(doc.table().records()[5].subtree_size(), 4);
        assert!(matches!(
            doc.table().records()[7].value(),
            Some(Value::External { offset: 0, .. })
        ));
        assert_eq!(doc.table().records()[8].value(), Some(Value::Inline("é")));
        assert!(
            doc.name_index()
                .lookup_attribute_value("", "id", "long external attribute")
                .eq([7])
        );
        assert!(doc.scan_name(NameKind::Element, "urn:n", "item").eq([6]));
        assert_eq!(
            doc.queries()
                .query_with_namespaces("//n:item[@id='long external attribute']", &[("n", "urn:n")])
                .unwrap(),
            ["é"]
        );
        assert_eq!(xml(&Document::from_xml(&xml(doc)).unwrap()), expected);
    }
    assert_eq!(
        old_queries.query("//a[@id='7']").unwrap(),
        ["long external old text"]
    );
    assert_eq!(xml(&base), original);
    assert_eq!(xml(&Document::open(&path).unwrap()), original);
    drop(old_queries);
    drop(base);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn copy_replace_and_text_merge_retire_ids() {
    let base = Document::from_xml("<r>left<x/>right<a id='1'/></r>").unwrap();
    let r = |p| base.node_ref(p).unwrap();
    let doc = prepare(
        &base,
        &[
            Edit::Delete(r(3)),
            Edit::Replace(r(5), New::Subtree(&base, r(5))),
            append(r(1), New::Comment("tail")),
            append(r(1), New::Instruction("style", "data")),
            append(r(1), New::Text("end")),
            append(r(1), New::Text("!")),
        ],
    );
    assert_eq!(
        xml(&doc),
        "<r>leftright<a id=\"1\"/><!--tail--><?style data?>end!</r>"
    );
    assert_eq!(doc.resolve(r(2)), Some(2));
    for id in 3..7 {
        assert_eq!(doc.resolve(r(id)), None);
    }
    assert_eq!(doc.pre_by_id(7), Some(3));
    assert_eq!(doc.pre_by_id(8), Some(4));
    assert_eq!(doc.metadata().next_id, 13);
    let deleted = prepare(&doc, &[Edit::Delete(doc.node_ref(7).unwrap())]);
    let new = prepare(
        &deleted,
        &[append(r(1), New::Attribute(Name::unqualified("id"), "2"))],
    );
    assert_eq!(new.pre_by_id(13), Some(2));
    assert_eq!(new.pre_by_id(11), None);
    assert_eq!(new.metadata().generation, 4);
}

#[test]
fn reject_invalid_batches_without_mutating_base() {
    let base = Document::from_xml("<r><a x='1'><b/></a><c/></r>").unwrap();
    let r = |p| base.node_ref(p).unwrap();
    let original = xml(&base);
    let other = Document::from_xml("<r/>").unwrap();
    let missing = NodeRef {
        node_id: 99,
        ..r(1)
    };
    let move_to = |target, parent| Edit::Move {
        target: r(target),
        parent: r(parent),
        before: None,
    };
    let bad = vec![
        vec![],
        vec![Edit::Delete(other.node_ref(1).unwrap())],
        vec![Edit::Value(r(3), "changed"), Edit::Delete(missing)],
        vec![Edit::Delete(r(0))],
        vec![Edit::Delete(r(1))],
        vec![Edit::Delete(r(2)), Edit::Delete(r(4))],
        vec![Edit::Value(r(3), "changed"), Edit::Delete(r(2))],
        vec![Edit::Delete(r(2)), append(r(4), New::Text("x"))],
        vec![move_to(2, 4)],
        vec![move_to(2, 5), move_to(5, 2)],
        vec![move_to(2, 1), move_to(2, 5)],
        vec![Edit::Insert {
            parent: r(1),
            before: Some(r(4)),
            node: New::Text("wrong parent"),
        }],
        vec![append(r(0), New::Subtree(&base, r(1)))],
        vec![append(
            r(2),
            New::Attribute(Name::unqualified("x"), "duplicate"),
        )],
        vec![append(r(1), New::Comment("--"))],
        vec![append(r(1), New::Instruction("xml", ""))],
        vec![append(r(1), New::Instruction("style", "?>"))],
        vec![Edit::Value(r(3), "\0")],
        vec![Edit::Value(r(2), "bad")],
        vec![Edit::Rename(r(2), Name::unqualified("bad:name"))],
        vec![Edit::Rename(
            r(2),
            Name {
                uri: "urn:bad",
                prefix: "xml",
                local: "a",
            },
        )],
        vec![
            Edit::Rename(
                r(2),
                Name {
                    uri: "u",
                    prefix: "p",
                    local: "a",
                },
            ),
            Edit::Rename(
                r(3),
                Name {
                    uri: "v",
                    prefix: "p",
                    local: "x",
                },
            ),
        ],
        vec![
            Edit::Rename(r(2), Name::unqualified("b")),
            Edit::Rename(r(2), Name::unqualified("c")),
        ],
    ];
    for (i, batch) in bad.iter().enumerate() {
        assert!(rebuild(&base, base.metadata(), batch).is_err(), "case {i}");
        assert_eq!(xml(&base), original);
    }
    assert_eq!(
        rebuild(&base, other.metadata(), &[Edit::Delete(r(2))]).unwrap_err(),
        Error::Stale
    );
}

#[test]
fn checked_limits() {
    let mut doc = Document::from_xml("<r/>").unwrap();
    let root = doc.node_ref(1).unwrap();
    let edit = append(root, New::Text("value"));
    doc.identity.metadata.next_id = u64::MAX;
    assert_eq!(
        rebuild(&doc, doc.metadata(), &[edit]).unwrap_err(),
        Error::Exhausted
    );
    doc.identity.metadata.generation = u64::MAX;
    assert_eq!(
        rebuild(
            &doc,
            doc.metadata(),
            &[Edit::Rename(root, Name::unqualified("s"))]
        )
        .unwrap_err(),
        Error::Exhausted
    );
    let deep = Document::from_xml(&format!(
        "{}{}",
        "<a>".repeat(MAX_DEPTH),
        "</a>".repeat(MAX_DEPTH)
    ))
    .unwrap();
    let extra = Document::from_xml("<x/>").unwrap();
    let edit = append(
        deep.node_ref(MAX_DEPTH).unwrap(),
        New::Subtree(&extra, extra.node_ref(1).unwrap()),
    );
    assert_eq!(
        rebuild(&deep, deep.metadata(), &[edit]).unwrap_err(),
        Error::Depth
    );
}

#[test]
fn mixed_sequence_matches_reference_after_each_reopen() {
    for seed in [89, 0xdeadbeef, 2026] {
        run_sequence(seed);
    }
}

fn run_sequence(mut seed: u32) {
    let path = std::env::temp_dir().join(format!("yax-model-{}.yax", uuid::Uuid::new_v4()));
    let mut doc = Document::from_xml(r#"<r><a k="x"/><b k="y"/></r>"#).unwrap();
    let root = doc.node_ref(1).unwrap();
    doc.save_new(&path).unwrap();
    // Each child owns one attribute allocated immediately after its element.
    let mut model = vec![(2u64, "a", "x"), (4, "b", "y")];
    let mut next = 6;
    let mut retired = Vec::new();
    let values = ["x", "y", "long external value é"];
    for generation in 2..=101 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let pos = seed as usize % model.len();
        let reference = |node_id| NodeRef { node_id, ..root };
        let target = reference(model[pos].0);
        let value = values[(seed >> 8) as usize % values.len()];
        let name = if seed & 0x80000000 == 0 { "a" } else { "b" };
        let leaf;
        let edit = match (seed >> 16) % 6 {
            0 if model.len() > 1 => {
                let id = model.remove(pos).0;
                retired.extend([id, id + 1]);
                Edit::Delete(target)
            }
            1 => {
                let child = model.remove(pos);
                model.push(child);
                Edit::Move {
                    target,
                    parent: root,
                    before: None,
                }
            }
            2 => {
                model[pos].1 = name;
                Edit::Rename(
                    target,
                    Name {
                        uri: "",
                        prefix: "",
                        local: name,
                    },
                )
            }
            3 => {
                model[pos].2 = value;
                Edit::Value(reference(model[pos].0 + 1), value)
            }
            op => {
                leaf = Document::from_xml(&format!(r#"<{name} k="{value}"/>"#)).unwrap();
                let node = New::Subtree(&leaf, leaf.node_ref(1).unwrap());
                let child = (next, name, value);
                next += 2;
                if op == 4 {
                    retired.extend([target.node_id, target.node_id + 1]);
                    model[pos] = child;
                    Edit::Replace(target, node)
                } else {
                    model.insert(pos, child);
                    Edit::Insert {
                        parent: root,
                        before: Some(target),
                        node,
                    }
                }
            }
        };
        doc.commit(&path, &[edit]).unwrap();
        doc = Document::open(&path).unwrap();
        // SAFETY: this test exclusively owns the path and only replaces files.
        #[allow(unsafe_code)]
        let mapped = unsafe { Document::open_mapped(&path) }.unwrap();
        let mut expected = String::from("<r>");
        for (_, name, value) in &model {
            expected.push_str(&format!(r#"<{name} k="{value}"/>"#));
        }
        expected.push_str("</r>");
        for live in [&doc, &mapped] {
            assert_eq!(live.metadata().next_id, next);
            assert_eq!(live.metadata().generation, generation);
            assert_eq!(live.resolve(root), Some(1));
            assert!(
                retired
                    .iter()
                    .all(|&id| live.resolve(reference(id)).is_none())
            );
            for (i, &(id, _, _)) in model.iter().enumerate() {
                for offset in 0..2 {
                    assert_eq!(
                        live.resolve(reference(id + offset)),
                        Some(2 + i * 2 + offset as usize)
                    );
                }
            }
            let index = live.name_index();
            for name in ["a", "b"] {
                assert!(index.lookup(NameKind::Element, "", name).eq(live.scan_name(
                    NameKind::Element,
                    "",
                    name
                )));
            }
            for value in values {
                let scan = live
                    .scan_name(NameKind::Attribute, "", "k")
                    .filter(|&p| live.value(p) == Some(value));
                assert!(index.lookup_attribute_value("", "k", value).eq(scan));
            }
            let exported = xml(live);
            assert_eq!(exported, expected);
            assert_eq!(xml(&Document::from_xml(&exported).unwrap()), expected);
        }
    }
    fs::remove_file(&path).unwrap();
    fs::remove_file(path.with_extension("yax.lock")).unwrap();
}

#[test]
fn update_candidate_checks_exhaustion_and_depth() {
    use crate::query::{DynamicContext, Query, update::UpdateError};
    let apply = |doc: &Document, source: &str| {
        Query::xquery(source)
            .unwrap()
            .plan_updates(doc, &DynamicContext::default())
            .unwrap()
            .apply()
    };
    let mut d = Document::from_xml("<r/>").unwrap();
    d.identity.metadata.next_id = u64::MAX;
    assert!(matches!(
        apply(&d, "insert node <x/> into /r"),
        Err(UpdateError::Storage(Error::Exhausted))
    ));
    assert_eq!(
        apply(&d, "rename node /r as 'new'").unwrap().node_ref(1),
        d.node_ref(1)
    );
    d.identity.metadata.generation = u64::MAX;
    assert!(matches!(
        apply(&d, "rename node /r as 'new'"),
        Err(UpdateError::Storage(Error::Exhausted))
    ));
    let deep = Document::from_xml(&format!(
        "{}{}",
        "<a>".repeat(MAX_DEPTH),
        "</a>".repeat(MAX_DEPTH)
    ))
    .unwrap();
    assert!(matches!(
        apply(&deep, "insert node <extra/> into (//a)[last()]"),
        Err(UpdateError::Storage(Error::Depth))
    ));
}
