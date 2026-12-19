use yax_db::{
    BlobStore, BuildError, DocumentBuilder, Name, NameDictionary, NodeKind, Value, ValueKind,
};

#[test]
fn expanded_names_and_prefixes() {
    let mut names = NameDictionary::default();
    assert_eq!(names.resolve(0), None);
    assert_eq!(names.intern("", "item"), Ok((1, 0)));
    assert_eq!(names.intern("urn:a", "item"), Ok((2, 1)));
    assert_eq!(names.intern("urn:a", "other"), Ok((3, 1)));
    assert_eq!(names.intern("urn:b", "item"), Ok((4, 2)));
    assert_eq!(names.intern("urn:a", "item"), Ok((2, 1)));
    assert_eq!(names.resolve(2), Some(("urn:a", "item")));
    assert_eq!(names.lookup("urn:b", "other"), None);

    let mut b = DocumentBuilder::default();
    let a = Name {
        uri: "urn:a",
        local: "item",
        prefix: "a",
    };
    let alias = Name { prefix: "alt", ..a };
    let root = b.start_element(a).unwrap();
    let attr = b.attribute(alias, "x").unwrap();
    let child = b.start_element(Name { prefix: "", ..a }).unwrap();
    b.end_element().unwrap();
    b.end_element().unwrap();
    let doc = b.finish().unwrap();
    let id = doc.names().lookup("urn:a", "item").unwrap();
    let records = doc.table().records();
    assert_eq!(records[root].kind(), NodeKind::Element(id));
    assert_eq!(records[child].kind(), NodeKind::Element(id));
    assert_eq!(records[root].namespace_id(), Some(1));
    assert_eq!(
        records[attr].kind(),
        NodeKind::Value(ValueKind::Attribute(id))
    );
    assert_eq!(doc.name(root), Some(a));
    assert_eq!(doc.name(attr), Some(alias));
    assert_eq!(doc.name(child).unwrap().prefix, "");
    assert_eq!(doc.name(0), None);
}

#[test]
fn byte_ranges_are_checked() {
    let mut blobs = BlobStore::default();
    assert_eq!(blobs.append("é"), Ok((0, 2)));
    assert_eq!(blobs.append("abc"), Ok((2, 3)));
    assert_eq!(blobs.get(2, 3), Some("abc"));
    assert_eq!(blobs.get(5, 0), Some(""));
    for (offset, len) in [(0, 1), (1, 1), (4, 2), (6, 0), (u64::MAX, 2)] {
        assert_eq!(blobs.get(offset, len), None);
    }
}

#[test]
fn automatic_value_storage_and_rollback() {
    let mut b = DocumentBuilder::default();
    let short = "1234567890123é";
    let long = "12345678901234é";
    assert_eq!(b.text(long), Err(BuildError::TopLevelText));
    b.start_element(Name::unqualified("root")).unwrap();
    let attr = b.attribute(Name::unqualified("id"), long).unwrap();
    let text = b.text(short).unwrap();
    assert_eq!(
        b.attribute(Name::unqualified("late"), long),
        Err(BuildError::MisplacedAttribute)
    );
    let comment = b.comment("a longer comment").unwrap();
    let pi = b.processing_instruction("style", long).unwrap();
    let last = b.text(long).unwrap();
    b.end_element().unwrap();
    let doc = b.finish().unwrap();
    let records = doc.table().records();
    assert_eq!(records[text].value(), Some(Value::Inline(short)));
    for (pre, offset) in [(attr, 0), (comment, 16), (pi, 32), (last, 48)] {
        assert_eq!(
            records[pre].value(),
            Some(Value::External {
                offset,
                byte_len: 16
            })
        );
    }
    assert_eq!(doc.value(text), Some(short));
    assert_eq!(doc.value(attr), Some(long));
    assert_eq!(doc.value(comment), Some("a longer comment"));
    assert_eq!(doc.name(pi), Some(Name::unqualified("style")));
    assert_eq!(doc.value(pi), Some(long));
    assert_eq!(doc.value(last), Some(long));
    assert_eq!(doc.value(1), None);
    assert_eq!(doc.value(usize::MAX), None);
}
