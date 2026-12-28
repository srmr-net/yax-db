use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use yax_db::Document;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("yax-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
const XML: &str = "<p:r xmlns:p='urn:r' id='7'>long external café</p:r>";

fn sign(data: &mut [u8]) {
    let (body, trailer) = data.split_at_mut(data.len() - 32);
    trailer.copy_from_slice(&Sha256::digest(body));
}

fn reject(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    assert_eq!(
        Document::open(path).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    // SAFETY: this private fixture stays unchanged for the entire call.
    let err = unsafe { Document::open_mapped(path) }.unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn persistent_scoped_identity() -> io::Result<()> {
    let dir = Fixture::new();
    let path = dir.0.join("snapshot.yax");
    let other = dir.0.join("other");
    let doc = Document::from_xml(XML).unwrap();
    let reference = doc.node_ref(1).unwrap();
    assert_eq!(doc.pre_by_id(3), Some(3));
    let first = doc.metadata();
    doc.save_new(&path)?;
    assert_eq!(
        doc.save_new(&path).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(first.generation, 1);
    assert_eq!(first.next_id, 4);
    Document::from_xml(XML).unwrap().save(&other)?;
    let bytes = fs::read(&path)?;
    assert_eq!(&bytes[28..44], first.database_uuid.as_bytes());
    assert_eq!(&bytes[..8], b"YAXDB\0\x02\0");
    assert_eq!(
        &bytes[bytes.len() - 32..],
        &Sha256::digest(&bytes[..bytes.len() - 32])[..]
    );
    let opened = Document::open(&path)?;
    assert_eq!(opened.metadata(), first);
    assert_eq!(opened.resolve(reference), Some(1));
    let foreign = Document::open(&other)?;
    for pre in 0..4 {
        let reference = opened.node_ref(pre).unwrap();
        assert_eq!(reference.node_id, pre as u64);
        assert_eq!(opened.resolve(reference), Some(pre));
        assert_eq!(foreign.resolve(reference), None);
        assert_eq!(doc.resolve(reference), Some(pre));
    }
    assert_eq!(opened.node_ref(4), None);
    assert_eq!(opened.pre_by_id(u64::MAX), None);
    Ok(())
}

#[test]
fn sparse_ids_survive_owned_and_mapped_round_trips() -> io::Result<()> {
    let dir = Fixture::new();
    let path = dir.0.join("snapshot.yax");
    let copy = dir.0.join("copy");
    Document::from_xml(XML).unwrap().save(&path)?;
    let mut bytes = fs::read(&path)?;
    bytes[44..52].copy_from_slice(&9u64.to_le_bytes());
    bytes[52..60].copy_from_slice(&u64::MAX.to_le_bytes());
    for (pre, id) in [(1, 42), (2, u64::MAX - 1), (3, 9)] {
        let offset = 64 + 32 * pre + 8;
        bytes[offset..offset + 8].copy_from_slice(&id.to_le_bytes());
    }
    sign(&mut bytes);
    fs::write(&path, &bytes)?;
    // SAFETY: the source remains untouched until both readers drop.
    let mapped = unsafe { Document::open_mapped(&path)? };
    let owned = Document::open(&path)?;
    for doc in [&owned, &mapped] {
        assert_eq!(doc.metadata().generation, 9);
        assert_eq!(doc.pre_by_id(1), None);
        assert_eq!(doc.pre_by_id(42), Some(1));
        assert_eq!(doc.pre_by_id(u64::MAX - 1), Some(2));
        assert_eq!(doc.resolve(owned.node_ref(3).unwrap()), Some(3));
        assert_eq!(doc.name(1).unwrap().prefix, "p");
        assert_eq!(doc.query("//@id").unwrap(), ["7"]);
        assert_eq!(doc.value(3), Some("long external café"));
        doc.save(&copy)?;
        assert_eq!(fs::read(&copy)?, bytes);
    }
    Ok(())
}

#[test]
fn reject_bad_digests_and_resigned_invalid_structures() -> io::Result<()> {
    let dir = Fixture::new();
    let path = dir.0.join("snapshot.yax");
    Document::from_xml(XML).unwrap().save(&path)?;
    let bytes = fs::read(&path)?;
    for i in [
        6,
        28,
        44,
        64,
        64 + 32 + 8,
        bytes.len() - 33,
        bytes.len() - 1,
    ] {
        let mut bad = bytes.clone();
        bad[i] ^= 1;
        reject(&path, &bad);
    }
    for len in [8, 63, 64, 95, bytes.len() - 1] {
        reject(&path, &bytes[..len]);
    }
    for (offset, field) in [
        (28, vec![0; 16]),
        (44, vec![0; 8]),
        (52, vec![0; 8]),
        (60, vec![2]), // Only one element has namespace declarations.
        (72, vec![1]),
        (104, vec![0]),
        (104, vec![2]),
        (104, vec![4]),
        (64 + 3 * 32 + 17, vec![1]),
        (64 + 32 + 16, vec![7]),
        (bytes.len() - 33, vec![255]),
    ] {
        let mut bad = bytes.clone();
        bad[offset..offset + field.len()].copy_from_slice(&field);
        sign(&mut bad);
        reject(&path, &bad);
    }
    let mut bad = bytes;
    bad.push(0);
    sign(&mut bad);
    reject(&path, &bad);
    Ok(())
}

#[test]
fn public_batch_is_atomic_and_rejects_stale_writers() {
    use yax_db::{CommitError, Edit, EditError, Name, NewNode};
    let dir = Fixture::new();
    let path = dir.0.join("edits.yax");
    let base = Document::from_xml("<r><a>old</a></r>").unwrap();
    base.save_new(&path).unwrap();
    let element = base.node_ref(2).unwrap();
    let text = base.node_ref(3).unwrap();
    let update = Edit::Value(text, "new");
    let original = fs::read(&path).unwrap();
    assert!(matches!(
        base.commit(&path, &[update, Edit::Delete(element)]),
        Err(CommitError::Invalid(EditError::Conflict))
    ));
    assert_eq!(fs::read(&path).unwrap(), original);
    let next = base
        .commit(
            &path,
            &[
                update,
                Edit::Rename(element, Name::unqualified("item")),
                Edit::Insert {
                    parent: element,
                    before: None,
                    node: NewNode::Attribute(Name::unqualified("key"), "7"),
                },
            ],
        )
        .unwrap();
    assert_eq!(next.resolve(text), Some(4));
    assert_eq!(next.metadata().generation, 2);
    assert_eq!(base.query("/r/a").unwrap(), ["old"]);
    assert!(matches!(
        base.commit(&path, &[update]),
        Err(CommitError::Conflict)
    ));
    let live = Document::open(&path).unwrap();
    assert_eq!(live.metadata(), next.metadata());
    assert_eq!(live.query("/r/item[@key='7']").unwrap(), ["new"]);
}

#[test]
fn declarations_survive_rebuild_and_mapped_reopen() {
    use yax_db::Edit;
    let dir = Fixture::new();
    let path = dir.0.join("namespaces.yax");
    let original = Document::from_xml(
        "<r xmlns='urn:r' xmlns:p='urn:unused' xmlns:z='urn:spare'><p:a xmlns=''><x>old</x></p:a></r>",
    )
    .unwrap();
    let value = original.node_ref(4).unwrap();
    original.save_new(&path).unwrap();
    let updated = original
        .commit(&path, &[Edit::Value(value, "new")])
        .unwrap();
    // SAFETY: this fixture is private, and no subsequent writes occur.
    let mapped = unsafe { Document::open_mapped(&path) }.unwrap();
    for doc in [&updated, &mapped, &Document::open(&path).unwrap()] {
        assert_eq!(doc.resolve(value), Some(4));
        let mut out = Vec::new();
        doc.write_xml(&mut out).unwrap();
        let xml = String::from_utf8(out).unwrap();
        assert!(xml.contains("xmlns:p=\"urn:unused\""));
        assert!(xml.contains("xmlns:z=\"urn:spare\""));
        assert!(xml.contains("xmlns=\"\""));
        assert_eq!(Document::from_xml(&xml).unwrap().name(3).unwrap().uri, "");
    }
}

#[test]
fn update_lists_cannot_cross_generations_even_for_surviving_ids() {
    use yax_db::{
        Edit, Name,
        query::update::{Action, PendingUpdate, PendingUpdateList, UpdateError},
    };
    let dir = Fixture::new();
    let path = dir.0.join("updates.yax");
    Document::from_xml("<r/>").unwrap().save_new(&path).unwrap();
    let original = Document::open(&path).unwrap();
    let target = original.node_ref(1).unwrap();
    let mut planned = PendingUpdateList::new(&original);
    planned
        .push(PendingUpdate {
            target,
            action: Action::Delete,
        })
        .unwrap();
    let current = original
        .commit(&path, &[Edit::Rename(target, Name::unqualified("changed"))])
        .unwrap();
    assert_eq!(current.node_ref(1), Some(target));
    assert_ne!(current.metadata().generation, planned.snapshot().generation);
    let mut latest = PendingUpdateList::new(&current);
    assert!(matches!(
        latest.merge(planned),
        Err(UpdateError::SnapshotMismatch)
    ));
    assert!(latest.entries().is_empty());
}

#[test]
fn mapped_update_candidate_round_trips_without_mutating_the_base() {
    use yax_db::query::{DynamicContext, Query};
    let dir = Fixture::new();
    let path = dir.0.join("base.yax");
    let candidate = dir.0.join("result.yax");
    Document::from_xml("<r xmlns:p='urn:p'><p:a id='1'>long external content</p:a></r>")
        .unwrap()
        .save_new(&path)
        .unwrap();
    let bytes = fs::read(&path).unwrap();
    // SAFETY: the input is private and only the separate result path is written.
    let base = unsafe { Document::open_mapped(&path).unwrap() };
    let result =
        Query::xquery("insert node /r/* before /r/*, replace value of node /r/*/@id with 2")
            .unwrap()
            .plan_updates(&base, &DynamicContext::default())
            .unwrap()
            .apply()
            .unwrap();
    result.save_new(&candidate).unwrap();
    let reopened = Document::open(&candidate).unwrap();
    assert_eq!(reopened.metadata(), result.metadata());
    assert_eq!(reopened.resolve(base.node_ref(2).unwrap()), Some(5));
    assert_eq!(
        reopened.node_ref(2).unwrap().node_id,
        base.metadata().next_id
    );
    assert_eq!(reopened.query("/r/Q{urn:p}a/@id").unwrap(), ["1", "2"]);
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn publish_bound_query_and_preserve_namespace_scope() {
    use yax_db::{
        CommitError, Edit,
        query::{DynamicContext, Query},
    };
    let dir = Fixture::new();
    let path = dir.0.join("db.yax");
    let base = Document::from_xml("<r xmlns:p='urn:p'><x>old</x></r>").unwrap();
    base.save_new(&path).unwrap();
    let plan = |s: &str| {
        Query::xquery(s)
            .unwrap()
            .plan_updates(&base, &DynamicContext::default())
            .unwrap()
    };
    let empty = plan("delete nodes /r/missing");
    assert_eq!(empty.commit(&path).unwrap().metadata(), base.metadata());
    let before = fs::read(&path).unwrap();
    assert!(matches!(
        plan("delete node /r").commit(&path),
        Err(CommitError::Update(_))
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
    let insert =
        plan("declare copy-namespaces no-preserve, no-inherit; insert node <a><b/></a> into /r");
    let other = dir.0.join("other.yax");
    Document::from_xml("<r/>")
        .unwrap()
        .save_new(&other)
        .unwrap();
    assert!(matches!(insert.commit(&other), Err(CommitError::Conflict)));
    let published = insert.commit(&path).unwrap();
    assert_eq!(published.metadata().generation, 2);
    for stale in [empty, insert] {
        assert!(matches!(stale.commit(&path), Err(CommitError::Conflict)));
    }
    let reopened = Document::open(&path).unwrap();
    // SAFETY: this private file is only replaced via managed commits.
    #[allow(unsafe_code)]
    let pinned = unsafe { Document::open_mapped(&path) }.unwrap();
    let edited = reopened
        .commit(&path, &[Edit::Value(base.node_ref(3).unwrap(), "new")])
        .unwrap();
    for doc in [&published, &reopened, &pinned, &edited] {
        assert_eq!(doc.resolve(published.node_ref(4).unwrap()), Some(4));
        assert_eq!(doc.query("count(/r/a/b)").unwrap(), ["1"]);
        assert!(
            doc.query("namespace-uri-for-prefix('p',/r/a)")
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn invalid_namespace_scope_flags_are_rejected_even_with_valid_digest() {
    use yax_db::query::{DynamicContext, Query};
    let dir = Fixture::new();
    let path = dir.0.join("flags.yax");
    let base = Document::from_xml("<r/>").unwrap();
    base.save_new(&path).unwrap();
    Query::xquery("declare copy-namespaces preserve, no-inherit; insert node <a/> into /r")
        .unwrap()
        .plan_updates(&base, &DynamicContext::default())
        .unwrap()
        .commit(&path)
        .unwrap();
    let mut bytes = fs::read(&path).unwrap();
    // The only namespace group has no declarations and the blob store is empty.
    let flag = bytes.len() - 32 - 4 - 1;
    assert_eq!(bytes[flag], 1);
    for invalid in [0, 4, 255] {
        bytes[flag] = invalid;
        sign(&mut bytes);
        fs::write(&path, &bytes).unwrap();
        assert_eq!(
            Document::open(&path).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
    }
}

#[test]
fn schema_revalidation_precedes_publication_and_preserves_ids() {
    use yax_db::{
        query::{DynamicContext, Item, Language, Node, StaticContext},
        schema::SchemaRegistry,
    };
    let dir = Fixture::new();
    let path = dir.0.join("typed.yax");
    let base = Document::from_xml("<r><n>1</n></r>").unwrap();
    base.save_new(&path).unwrap();
    let before = fs::read(&path).unwrap();
    let mut registry = SchemaRegistry::default();
    registry.load_xsd(r#"<s:schema xmlns:s="http://www.w3.org/2001/XMLSchema">
      <s:element name="r"><s:complexType><s:sequence><s:element name="n" type="s:int"/></s:sequence>
      <s:attribute name="version" type="s:int" default="5"/></s:complexType></s:element></s:schema>"#).unwrap();
    let mut sc = StaticContext::default();
    sc.set_schema_registry(registry);
    let plan = |mode: &str, v: &str| {
        sc.compile(
            Language::XQuery,
            &format!("declare revalidation {mode}; replace value of node /r/n with '{v}'"),
        )
        .unwrap()
        .plan_updates(&base, &DynamicContext::default())
        .unwrap()
    };
    for mode in ["strict", "lax"] {
        let error = plan(mode, "bad").commit(&path).unwrap_err();
        assert!(error.to_string().contains("XQDY0027"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    let result = plan("strict", "2").commit(&path).unwrap();
    assert_eq!(result.metadata().generation, base.metadata().generation + 1);
    assert_eq!(result.resolve(base.node_ref(2).unwrap()), Some(3));
    assert_eq!(result.value(2), Some("5"));
    let mut ctx = DynamicContext::default();
    ctx.set_focus(Item::Node(Node::stored(&result, 0).unwrap()), 1, 1)
        .unwrap();
    assert_eq!(
        sc.compile(
            Language::XQuery,
            "data(/r/n) instance of xs:int and data(/r/@version) instance of xs:int"
        )
        .unwrap()
        .evaluate_xml(&ctx)
        .unwrap(),
        "true"
    );
    let reopened = Document::open(&path).unwrap();
    assert_eq!(reopened.metadata(), result.metadata());
    assert_eq!(reopened.value(2), Some("5"));
}

#[test]
fn typed_snapshots_round_trip_without_a_registry() {
    use yax_db::{
        query::{DynamicContext, Item, Node, Query},
        schema::SchemaRegistry,
    };
    let dir = Fixture::new();
    let path = dir.0.join("typed.yax");
    let mut r = SchemaRegistry::default();
    r.load_xsd(r#"<s:schema xmlns:s="http://www.w3.org/2001/XMLSchema">
        <s:simpleType name="Qty"><s:restriction base="s:int"><s:minInclusive value="0"/></s:restriction></s:simpleType>
        <s:element name="r"><s:complexType><s:sequence>
        <s:element name="n" type="Qty"/><s:element name="absent" type="s:date" nillable="true"/>
        <s:element name="nums"><s:simpleType><s:list itemType="s:integer"/></s:simpleType></s:element>
        <s:element name="q" type="s:QName"/>
        </s:sequence><s:attribute name="enabled" type="s:boolean" default="true"/></s:complexType></s:element>
    </s:schema>"#).unwrap();
    let doc=Document::from_xml("<r xmlns:p='urn:test' xmlns:i='http://www.w3.org/2001/XMLSchema-instance'><n>00042</n><absent i:nil='true'/><nums>12 34</nums><q>p:part</q></r>").unwrap();
    let typed = r.validated_document(&doc).unwrap();
    typed.save_new(&path).unwrap();
    drop(r);
    let bytes = fs::read(&path).unwrap();
    let query=Query::xquery("(data(/r/n) instance of xs:int, data(/r/n), nilled(/r/absent),empty(data(/r/absent)),sum(/r/nums),string(data(/r/q)),namespace-uri-from-QName(data(/r/q)),data(/r/@enabled) instance of xs:boolean)").unwrap();
    for d in [Document::open(&path).unwrap(), unsafe {
        Document::open_mapped(&path).unwrap()
    }] {
        let mut ctx = DynamicContext::default();
        ctx.set_focus(Item::Node(Node::stored(&d, 0).unwrap()), 1, 1)
            .unwrap();
        assert_eq!(
            query.evaluate_xml(&ctx).unwrap(),
            "true 42 true true 46 p:part urn:test true"
        );
        assert_eq!(d.metadata(), typed.metadata());
        let copy = dir.0.join(uuid::Uuid::new_v4().to_string());
        d.save_new(&copy).unwrap();
        assert_eq!(fs::read(copy).unwrap(), bytes);
    }
    let mut corrupt = bytes;
    let len = corrupt.len() - 32;
    let at = corrupt.windows(4).position(|s| s == b"Q{}Q").unwrap();
    corrupt[at - 4..at].copy_from_slice(&u32::MAX.to_le_bytes());
    let hash = Sha256::digest(&corrupt[..len]);
    corrupt[len..].copy_from_slice(&hash);
    fs::write(&path, corrupt).unwrap();
    assert!(Document::open(&path).is_err());
    assert!(unsafe { Document::open_mapped(&path) }.is_err());
}

#[test]
fn keyrefs_are_checked_before_publication_and_survive_replanning() {
    use yax_db::{
        Edit,
        query::{DynamicContext, Language, Query, StaticContext},
        schema::SchemaRegistry,
    };
    let dir = Fixture::new();
    let path = dir.0.join("links.yax");
    let mut registry = SchemaRegistry::default();
    registry
        .load_xsd(
            r#"<s:schema xmlns:s="http://www.w3.org/2001/XMLSchema">
        <s:element name="r"><s:complexType><s:sequence>
        <s:element name="n" type="s:integer"/><s:element name="link" type="s:int"/>
        </s:sequence></s:complexType>
        <s:key name="id"><s:selector xpath="n"/><s:field xpath="."/></s:key>
        <s:keyref name="ref" refer="id"><s:selector xpath="link"/><s:field xpath="."/></s:keyref>
        </s:element>
    </s:schema>"#,
        )
        .unwrap();
    let typed = registry
        .validated_document(&Document::from_xml("<r><n>1</n><link>1</link></r>").unwrap())
        .unwrap();
    typed.save_new(&path).unwrap();
    let base = Document::open(&path).unwrap();
    let before = fs::read(&path).unwrap();
    let mut sc = StaticContext::default();
    sc.set_schema_registry(registry);
    let plan = |body: &str| {
        sc.compile(
            Language::XQuery,
            &format!("declare revalidation strict; {body}"),
        )
        .unwrap()
        .plan_updates(&base, &DynamicContext::default())
        .unwrap()
    };
    let update = "replace value of node /r/n with 2";
    let error = plan(update).commit(&path).unwrap_err();
    assert!(error.to_string().contains("XQDY0027"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), before);
    plan(&format!("{update},replace value of node /r/link with 2"))
        .commit(&path)
        .unwrap();
    let reopened = Document::open(&path).unwrap();
    assert_eq!(
        Query::xpath("data(/r/n) + data(/r/link)")
            .unwrap()
            .evaluate_xml(&DynamicContext::document(&reopened))
            .unwrap(),
        "4"
    );
    let text = reopened.node_ref(3).unwrap();
    reopened.commit(&path, &[Edit::Value(text, "bad")]).unwrap();
    let raw = Document::open(&path).unwrap();
    assert_eq!(
        Query::xpath(
            "data(/r/n) instance of xs:untypedAtomic and data(/r/link) instance of xs:int"
        )
        .unwrap()
        .evaluate_xml(&DynamicContext::document(&raw))
        .unwrap(),
        "true"
    );
}

#[test]
fn persisted_anonymous_types_do_not_depend_on_registry_allocation_order() {
    use yax_db::{
        query::{DynamicContext, Language, StaticContext},
        schema::SchemaRegistry,
    };
    let dir = Fixture::new();
    let path = dir.0.join("anonymous.yax");
    let source = r#"<s:schema xmlns:s="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:store">
        <s:element name="label"><s:simpleType><s:restriction base="s:token"><s:minLength value="2"/></s:restriction></s:simpleType></s:element>
    </s:schema>"#;
    let mut first = SchemaRegistry::default();
    first.load_xsd(source).unwrap();
    let input = Document::from_xml("<label xmlns='urn:store'> an   item </label>").unwrap();
    first
        .validated_document(&input)
        .unwrap()
        .save_new(&path)
        .unwrap();
    drop(first);
    let mut second = SchemaRegistry::default();
    second
        .load_xsd(
            r#"<s:schema xmlns:s="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:other">
        <s:simpleType name="Other"><s:restriction base="s:string"/></s:simpleType>
    </s:schema>"#,
        )
        .unwrap();
    second.load_xsd(source).unwrap();
    let mut sc = StaticContext::default();
    sc.set_schema_registry(second);
    let query=sc.compile(Language::XQuery,"import schema namespace t='urn:store'; (/* instance of schema-element(t:label), data(/*))").unwrap();
    let doc = Document::open(&path).unwrap();
    assert_eq!(
        query.evaluate_xml(&DynamicContext::document(&doc)).unwrap(),
        "true an item"
    );
}

#[test]
fn skip_updates_persist_only_surviving_type_information() {
    use yax_db::{
        Edit, NewNode,
        query::{DynamicContext, Query},
        schema::SchemaRegistry,
    };
    let dir = Fixture::new();
    let path = dir.0.join("update-types.yax");
    let mut registry = SchemaRegistry::default();
    registry.load_xsd(r#"<s:schema xmlns:s="http://www.w3.org/2001/XMLSchema">
      <s:element name="r"><s:complexType><s:sequence>
        <s:element name="n" type="s:int"/><s:element name="values"><s:simpleType><s:list itemType="s:int"/></s:simpleType></s:element>
        <s:element name="empty" type="s:int" nillable="true"/>
      </s:sequence><s:attribute name="flag" type="s:boolean"/></s:complexType></s:element>
    </s:schema>"#).unwrap();
    let base=registry.validated_document(&Document::from_xml("<r xmlns:i='http://www.w3.org/2001/XMLSchema-instance' flag='true'><n>2</n><values>3 4</values><empty i:nil='true'/></r>").unwrap()).unwrap();
    base.save_new(&path).unwrap();
    let n = base.node_ref(3).unwrap();
    let values = base.node_ref(5).unwrap();
    base.commit(
        &path,
        &[Edit::Insert {
            parent: n,
            before: None,
            node: NewNode::Comment("note"),
        }],
    )
    .unwrap();
    let after = Document::open(&path).unwrap();
    assert_eq!(
        Query::xpath("data(/r/n) instance of xs:int")
            .unwrap()
            .evaluate_xml(&DynamicContext::document(&after))
            .unwrap(),
        "true"
    );
    let q = Query::xquery(
        "declare revalidation skip;
      (replace value of node /r/n with 'not-an-int', rename node /r/@flag as 'renamed',
       insert node /r/values as first into /r)",
    )
    .unwrap();
    q.plan_updates(&after, &DynamicContext::default())
        .unwrap()
        .commit(&path)
        .unwrap();
    let check=Query::xpath("(data(/r/n) instance of xs:untypedAtomic, data(/r/@renamed) instance of xs:untypedAtomic, sum(/r/values[1]),sum(/r/values[2]),nilled(/r/empty),empty(data(/r/empty)),/r instance of element(*,xs:untyped))").unwrap();
    for doc in [Document::open(&path).unwrap(), unsafe {
        Document::open_mapped(&path).unwrap()
    }] {
        assert_eq!(doc.metadata().generation, base.metadata().generation + 2);
        assert_eq!(doc.resolve(n), Some(5));
        assert_eq!(doc.resolve(values), Some(7));
        assert_eq!(
            check.evaluate_xml(&DynamicContext::document(&doc)).unwrap(),
            "true true 7 7 true true false"
        );
    }
}
