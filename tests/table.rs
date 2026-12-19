use yax_db::{BuildError::*, Node32, NodeKind, TableBuilder, Value::Inline, ValueKind::*};

#[test]
fn books_preorder() {
    let mut b = TableBuilder::default();
    b.start_element(1, 0).unwrap();
    b.start_element(2, 0x1234).unwrap();
    b.push_value(Attribute(3), Inline("7")).unwrap();
    b.push_value(Text, Inline("Rust")).unwrap();
    b.end_element().unwrap();
    b.end_element().unwrap();
    let t = b.finish().unwrap();
    let nodes = t.records();
    assert_eq!(nodes[0].kind(), NodeKind::Document);
    assert_eq!(nodes[2].kind(), NodeKind::Element(2));
    assert_eq!(nodes[2].namespace_id(), Some(0x1234));
    assert_eq!(nodes[2].value(), None);
    assert_eq!(nodes[4].value(), Some(Inline("Rust")));
    assert!(nodes.iter().map(Node32::subtree_size).eq([5, 4, 3, 1, 1]));
    assert!(
        nodes
            .iter()
            .map(Node32::parent_distance)
            .eq([0, 1, 1, 1, 2])
    );
    assert_eq!(t.parent(0), None);
    assert_eq!(t.parent(4), Some(2));
    assert_eq!(t.attributes(2), Some(3..4));
    assert_eq!(t.first_child(2), Some(4));
    assert_eq!(t.next_sibling(3), None);
    assert!(t.descendants(0).unwrap().eq([1, 2, 4]));
    assert_eq!(t.parent(usize::MAX), None);
    assert_eq!(t.first_child(5), None);
    assert_eq!(t.next_sibling(5), None);
    assert!(t.descendants(5).is_none());
}

#[test]
fn skip_nested_subtrees_and_stop_at_parent_boundary() {
    let mut b = TableBuilder::default();
    b.push_value(ProcessingInstruction(7), Inline("data"))
        .unwrap();
    b.start_element(1, 0).unwrap();
    b.start_element(2, 0).unwrap();
    b.push_value(Comment, Inline("inside")).unwrap();
    b.end_element().unwrap();
    b.start_element(3, 0).unwrap();
    b.end_element().unwrap();
    b.end_element().unwrap();
    b.push_value(Comment, Inline("after")).unwrap();
    let t = b.finish().unwrap();
    assert_eq!(
        t.records()[1].kind(),
        NodeKind::Value(ProcessingInstruction(7))
    );
    assert_eq!(t.records()[1].value(), Some(Inline("data")));
    assert_eq!(t.first_child(0), Some(1));
    assert_eq!(t.next_sibling(1), Some(2));
    assert_eq!(t.next_sibling(2), Some(6));
    assert_eq!(t.next_sibling(3), Some(5));
    assert_eq!(t.next_sibling(4), None);
    assert_eq!(t.first_child(5), None);
    assert_eq!(t.next_sibling(5), None);
    assert!(t.descendants(2).unwrap().eq([3, 4, 5]));
}

#[test]
fn reject_invalid_structure() {
    let mut b = TableBuilder::default();
    assert_eq!(b.end_element(), Err(UnexpectedEnd));
    assert_eq!(b.push_value(Text, Inline("x")), Err(TopLevelText));
    assert_eq!(
        b.push_value(Attribute(1), Inline("")),
        Err(MisplacedAttribute)
    );
    assert_eq!(b.finish().unwrap_err(), MissingRoot);
    let mut b = TableBuilder::default();
    b.start_element(1, 0).unwrap();
    b.push_value(Text, Inline("x")).unwrap();
    assert_eq!(
        b.push_value(Attribute(1), Inline("")),
        Err(MisplacedAttribute)
    );
    assert_eq!(b.finish().unwrap_err(), UnclosedElement);
}

#[test]
fn attribute_count_does_not_wrap() {
    let mut b = TableBuilder::default();
    b.start_element(1, 0).unwrap();
    for id in 0..u16::MAX {
        b.push_value(Attribute(id.into()), Inline("")).unwrap();
    }
    assert_eq!(
        b.push_value(Attribute(65535), Inline("")),
        Err(TooManyAttributes)
    );
    b.end_element().unwrap();
    assert_eq!(b.start_element(2, 0), Err(MultipleRoots));
    let t = b.finish().unwrap();
    assert_eq!(t.first_child(1), None);
    assert_eq!(t.records()[1].attribute_count(), u16::MAX);
}
