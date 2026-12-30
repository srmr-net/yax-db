use yax_db::{
    Document, Node32,
    schema::{SchemaError, SchemaRegistry, Term, XSD},
};

fn schema(body: &str) -> String {
    format!(
        r#"<s:schema xmlns:s="{XSD}" xmlns:t="urn:test" targetNamespace="urn:test" elementFormDefault="qualified">{body}</s:schema>"#
    )
}

#[test]
fn forward_references_anonymous_types_and_snapshot_scope() {
    let mut registry = SchemaRegistry::default();
    registry.load_xsd(&schema(r#"
        <s:element name="root" type="t:Order"/>
        <s:complexType name="Order">
            <s:sequence><s:element ref="t:item" minOccurs="0" maxOccurs="unbounded"/></s:sequence>
            <s:attribute ref="t:code" use="required"/>
        </s:complexType>
        <s:attribute name="code" type="t:Code"/>
        <s:simpleType name="Code"><s:restriction base="s:positiveInteger"><s:maxInclusive value="19"/></s:restriction></s:simpleType>
        <s:element name="item"><s:complexType><s:attribute name="label" type="s:string"/></s:complexType></s:element>
    "#)).unwrap();
    let code = registry.type_id("urn:test", "Code").unwrap();
    assert!(registry.derives_from(code, registry.type_id(XSD, "decimal").unwrap()));
    assert!(!registry.derives_from(code, registry.type_id(XSD, "string").unwrap()));
    assert_eq!(
        registry.definition(code).unwrap().facets,
        [("maxInclusive".into(), "19".into())]
    );
    let order = registry
        .definition(registry.element("urn:test", "root").unwrap().type_id)
        .unwrap();
    assert!(order.attributes[0].required);
    let Term::Sequence(seq) = &order.content.as_ref().unwrap().term else {
        panic!()
    };
    assert_eq!((seq[0].min, seq[0].max), (0, None));
    let doc = Document::from_xml(
        "<a:root xmlns:a='urn:test' a:code='2'><a:item label='abc'/><item/></a:root>",
    )
    .unwrap();
    let path = std::env::temp_dir().join(format!("yax-schema-{}", uuid::Uuid::new_v4()));
    doc.save_new(&path).unwrap();
    let reopened = Document::open(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    let types = registry.annotate(&reopened);
    assert_eq!(types.type_id(2), Some(code));
    assert!(
        types
            .node_type(doc.node_ref(3).unwrap())
            .unwrap()
            .name
            .is_none()
    );
    assert_eq!(types.type_id(4), registry.type_id(XSD, "string"));
    assert_eq!(types.type_id(5), None);
    assert!(
        types
            .node_type(Document::from_xml("<r/>").unwrap().node_ref(1).unwrap())
            .is_none()
    );
    assert_eq!(std::mem::size_of::<Node32>(), 32);
}

#[test]
fn local_types_follow_parent_and_extension() {
    let mut r = SchemaRegistry::default();
    r.load_xsd(&schema(r#"
        <s:complexType name="Base"><s:attribute name="id" type="s:ID"/></s:complexType>
        <s:complexType name="Derived"><s:complexContent><s:extension base="t:Base">
            <s:choice><s:element name="value" type="s:int"/><s:element name="value" form="unqualified" type="s:boolean"/></s:choice>
        </s:extension></s:complexContent></s:complexType>
        <s:element name="root" type="t:Derived"/>
    "#)).unwrap();
    let d = Document::from_xml("<root xmlns='urn:test' id='x'><value/><value xmlns=''/></root>")
        .unwrap();
    let a = r.annotate(&d);
    for (pre, local) in [(2, "ID"), (3, "int"), (4, "boolean")] {
        assert_eq!(a.type_id(pre), r.type_id(XSD, local));
    }
}

#[test]
fn failed_load_does_not_publish_partial_components() {
    let mut r = SchemaRegistry::default();
    r.load_xsd(&schema("<s:element name='existing'/>")).unwrap();
    for bad in [
        "<s:element name='existing'/>",
        "<s:element name='b' type='bad:int'/>",
        "<s:element name='b' type='t:absent'/>",
        "<s:complexType name='B'><s:sequence><s:element ref='t:absent'/></s:sequence></s:complexType>",
        "<s:simpleType name='A'><s:restriction base='t:B'/></s:simpleType><s:simpleType name='B'><s:restriction base='t:A'/></s:simpleType>",
        "<s:complexType name='B'><s:sequence minOccurs='2' maxOccurs='1'/></s:complexType>",
        "<s:attribute name='a' type='s:anyType'/>",
    ] {
        assert!(
            matches!(
                r.load_xsd(&schema(&format!("<s:element name='pending'/>{bad}"))),
                Err(SchemaError::Invalid(_))
            ),
            "{bad}"
        );
        assert!(r.element("urn:test", "pending").is_none());
        assert!(r.type_id("urn:test", "B").is_none());
        assert!(r.element("urn:test", "existing").is_some());
    }
    assert!(matches!(
        r.load_xsd(&schema("<s:include schemaLocation='external.xsd'/>")),
        Err(SchemaError::Unsupported(_))
    ));
}

#[test]
fn recursive_element_is_not_a_derivation_cycle() {
    let mut r = SchemaRegistry::default();
    r.load_xsd(&schema("<s:element name='node'><s:complexType><s:sequence><s:element ref='t:node' minOccurs='0'/></s:sequence></s:complexType></s:element>")).unwrap();
    let doc = Document::from_xml("<node xmlns='urn:test'><node/></node>").unwrap();
    let a = r.annotate(&doc);
    assert!(a.type_id(1).is_some());
    assert_eq!(a.type_id(1), a.type_id(2));
}

#[test]
#[ignore = "requires the QT4 submodule"]
fn qt4_schema_fixtures() {
    let mut r = SchemaRegistry::default();
    for file in ["bib", "atomic", "userdefined"] {
        r.load_xsd(&std::fs::read_to_string(format!("tests/suites/qt4/docs/{file}.xsd")).unwrap())
            .unwrap();
    }
    let ns = "http://www.w3.org/XQueryTest/userDefinedTypes";
    assert!(r.notation(ns, "value1").is_some());
    let union = r
        .definition(r.type_id(ns, "integer-or-nothing").unwrap())
        .unwrap();
    assert_eq!(union.union_members.len(), 2);
    let doc = Document::from_xml("<bib><book year='2000'><price>3</price></book></bib>").unwrap();
    let a = r.annotate(&doc);
    assert_eq!(a.type_id(3), r.type_id(XSD, "integer"));
    assert_eq!(a.type_id(4), r.type_id(XSD, "decimal"));
    let doc = Document::from_xml("<root xmlns='http://www.w3.org/XQueryTest'><dateTime/></root>")
        .unwrap();
    assert_eq!(r.annotate(&doc).type_id(2), r.type_id(XSD, "dateTime"));
}

#[test]
fn list_and_union_dependencies_are_checked() {
    let mut r = SchemaRegistry::default();
    r.load_xsd(&schema(
        "<s:simpleType name='Numbers'><s:list itemType='s:int'/></s:simpleType>
        <s:simpleType name='Choice'><s:union memberTypes='t:Numbers s:string'/></s:simpleType>",
    ))
    .unwrap();
    let list = r.type_id("urn:test", "Numbers").unwrap();
    assert_eq!(r.definition(list).unwrap().list_item, r.type_id(XSD, "int"));
    let union = r.type_id("urn:test", "Choice").unwrap();
    assert_eq!(r.definition(union).unwrap().union_members[0], list);
    assert!(
        r.load_xsd(&schema(
            "<s:simpleType name='Loop'><s:union memberTypes='t:Loop'/></s:simpleType>"
        ))
        .is_err()
    );
}

#[test]
fn group_and_wildcard_errors_do_not_publish_partial_components() {
    let mut registry = SchemaRegistry::default();
    for body in [
        "<s:complexType name='T'><s:group ref='t:missing'/></s:complexType>",
        "<s:attributeGroup name='a'><s:attributeGroup ref='t:a'/></s:attributeGroup>
         <s:complexType name='T'><s:attributeGroup ref='t:a'/></s:complexType>",
        "<s:group name='g'><s:sequence><s:group ref='t:g'/></s:sequence></s:group>
         <s:complexType name='T'><s:group ref='t:g'/></s:complexType>",
        "<s:complexType name='T'><s:anyAttribute namespace='##other ##local'/></s:complexType>",
        "<s:complexType name='T'><s:sequence><s:any processContents='ignore'/></s:sequence></s:complexType>",
    ] {
        assert!(registry.load_xsd(&schema(body)).is_err(), "{body}");
        assert!(registry.type_id("urn:test", "T").is_none());
    }
}

#[test]
fn derivation_errors_are_rejected_before_publication() {
    for invalid in [
        "<s:simpleType name='A' final='restriction'><s:restriction base='s:string'/></s:simpleType><s:simpleType name='B'><s:restriction base='t:A'/></s:simpleType>",
        "<s:complexType name='A' final='#all'/><s:complexType name='B'><s:complexContent><s:extension base='t:A'/></s:complexContent></s:complexType>",
        "<s:simpleType name='A'><s:list itemType='s:IDREFS'/></s:simpleType>",
        "<s:simpleType name='A' final='union'><s:restriction base='s:int'/></s:simpleType><s:simpleType name='B'><s:union memberTypes='t:A s:boolean'/></s:simpleType>",
        "<s:simpleType name='A'><s:restriction base='s:int'><s:minInclusive value='10'/></s:restriction></s:simpleType><s:simpleType name='B'><s:restriction base='t:A'><s:minInclusive value='9'/></s:restriction></s:simpleType>",
        "<s:simpleType name='A'><s:restriction base='s:decimal'><s:totalDigits value='3'/><s:fractionDigits value='4'/></s:restriction></s:simpleType>",
        "<s:simpleType name='A'><s:restriction base='s:int'><s:length value='1'/></s:restriction></s:simpleType>",
        "<s:complexType name='A'><s:sequence><s:element name='x'/></s:sequence></s:complexType><s:complexType name='B'><s:simpleContent><s:extension base='t:A'/></s:simpleContent></s:complexType>",
        "<s:complexType name='A'/><s:complexType name='B'><s:complexContent><s:restriction base='t:A'><s:anyAttribute/></s:restriction></s:complexContent></s:complexType>",
        "<s:element name='a'><s:keyref name='link' refer='t:missing'><s:selector xpath='.'/><s:field xpath='@id'/></s:keyref></s:element>",
        "<s:element name='a'><s:unique name='u'><s:selector xpath='x[1]'/><s:field xpath='.'/></s:unique></s:element>",
    ] {
        let mut r = SchemaRegistry::default();
        assert!(r.load_xsd(&schema(invalid)).is_err(), "accepted {invalid}");
        assert!(r.type_id("urn:test", "A").is_none());
    }
}
#[test]
fn particle_and_attribute_restrictions_must_narrow_the_base() {
    for (child, attrs) in [
        ("<s:element name='x' type='s:string'/>", ""),
        ("<s:element name='x' type='s:int' minOccurs='0'/>", ""),
        ("<s:element name='x' type='s:int' maxOccurs='4'/>", ""),
        ("<s:element name='x' type='s:int' nillable='true'/>", ""),
        (
            "<s:element name='x' type='s:int'/>",
            "<s:attribute name='id' use='prohibited'/>",
        ),
        (
            "<s:element name='x' type='s:int'/>",
            "<s:attribute name='id' use='required' type='s:string' fixed='wrong'/>",
        ),
    ] {
        let body=format!("<s:complexType name='Base'><s:sequence><s:element name='x' type='s:integer' maxOccurs='3'/><s:element name='optional' minOccurs='0'/></s:sequence><s:attribute name='id' use='required' type='s:string' fixed='ok'/></s:complexType>
   <s:complexType name='Derived'><s:complexContent><s:restriction base='t:Base'><s:sequence>{child}</s:sequence>{attrs}</s:restriction></s:complexContent></s:complexType>");
        assert!(
            SchemaRegistry::default().load_xsd(&schema(&body)).is_err(),
            "{body}"
        );
    }
}

#[test]
fn attribution_checks_cover_extensions_repetition_and_substitution_groups() {
    for body in [
        "<s:complexType name='A'><s:choice><s:element name='x'/><s:any/></s:choice></s:complexType>",
        "<s:complexType name='A'><s:sequence><s:element name='x' minOccurs='0'/></s:sequence></s:complexType>
        <s:complexType name='B'><s:complexContent><s:extension base='t:A'><s:sequence><s:element name='x'/></s:sequence></s:extension></s:complexContent></s:complexType>",
        "<s:element name='head'/><s:element name='member' substitutionGroup='t:head'/>
        <s:complexType name='A'><s:choice><s:element ref='t:head'/><s:element ref='t:member'/></s:choice></s:complexType>",
        "<s:complexType name='A'><s:sequence><s:element name='x' maxOccurs='unbounded'/><s:element name='x'/></s:sequence></s:complexType>",
    ]{
        let error=SchemaRegistry::default().load_xsd(&schema(body)).unwrap_err();
        assert!(error.to_string().contains("ambiguous content model"),"{error}");
    }
    SchemaRegistry::default().load_xsd(&schema("<s:complexType name='A'><s:sequence><s:element name='x' minOccurs='2' maxOccurs='2'/><s:element name='x'/></s:sequence></s:complexType>")).unwrap();
}

#[test]
fn mixed_content_can_be_restricted_to_a_simple_value_only_if_emptiable() {
    let body = r#"<s:complexType name="Base" mixed="true"><s:sequence><s:element name="a" minOccurs="0"/></s:sequence>
    <s:attribute name="key" use="required" type="s:int"/></s:complexType>
    <s:complexType name="Number"><s:simpleContent><s:restriction base="t:Base">
      <s:simpleType><s:restriction base="s:int"><s:minInclusive value="1"/></s:restriction></s:simpleType>
    </s:restriction></s:simpleContent></s:complexType>
    <s:complexType name="Extended"><s:simpleContent><s:extension base="t:Number"><s:attribute name="unit"/></s:extension></s:simpleContent></s:complexType>
    <s:complexType name="Narrow"><s:simpleContent><s:restriction base="t:Extended">
      <s:maxInclusive value="10"/>
    </s:restriction></s:simpleContent></s:complexType>
    <s:element name="r" type="t:Narrow"/>"#;
    let mut registry = SchemaRegistry::default();
    registry.load_xsd(&schema(body)).unwrap();
    for (value, valid) in [
        ("3", true),
        ("0", false),
        ("11", false),
        ("NaN", false),
        ("<a/>", false),
    ] {
        let doc = Document::from_xml(&format!("<r xmlns='urn:test' key='4' unit='m'>{value}</r>"))
            .unwrap();
        assert_eq!(registry.validate(&doc).is_ok(), valid, "{value}");
    }
    for bad in [
        body.replace("maxInclusive value=\"10\"", "minInclusive value=\"0\""),
        body.replace("minOccurs=\"0\"", "minOccurs=\"1\""),
        body.replace("mixed=\"true\"", "mixed=\"false\""),
    ] {
        assert!(SchemaRegistry::default().load_xsd(&schema(&bad)).is_err());
    }
}
