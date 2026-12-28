use yax_db::{
    Document,
    query::{DynamicContext, ErrorCode, Language, StaticContext},
    schema::{SchemaRegistry, XSD},
};

const ROOT: &str = "https://example.org/schema/root.xsd";
fn schema(ns: &str, body: &str) -> String {
    format!(
        r#"<s:schema xmlns:s="{XSD}" xmlns:a="urn:a" xmlns:b="urn:b" targetNamespace="{ns}">{body}</s:schema>"#
    )
}

#[test]
fn cyclic_imports_link_forward_types_once_and_retain_group_scope() {
    let a = schema(
        "urn:a",
        r#"
      <s:import namespace="urn:b" schemaLocation="parts/b.xsd"/>
      <s:element name="root"><s:complexType><s:group ref="b:g"/></s:complexType></s:element>
      <s:simpleType name="Count"><s:restriction base="s:positiveInteger"/></s:simpleType>"#,
    );
    let b = schema(
        "urn:b",
        r#"
      <s:import namespace="urn:a" schemaLocation="../root.xsd"/>
      <s:group name="g"><s:sequence><s:element name="n"><s:simpleType>
        <s:restriction base="a:Count"/></s:simpleType></s:element></s:sequence></s:group>"#,
    )
    .replace("<s:schema ", "<s:schema elementFormDefault='qualified' ");
    let mut registry = SchemaRegistry::default();
    let mut calls = 0;
    registry
        .load_xsd_with_resolver(ROOT, &a, |uri| {
            calls += 1;
            assert_eq!(uri, "https://example.org/schema/parts/b.xsd");
            Some(b.clone())
        })
        .unwrap();
    assert_eq!(calls, 1);
    registry
        .load_xsd_with_resolver(ROOT, &a, |_| panic!())
        .unwrap();
    registry.load_xsd(&schema("urn:c",r#"<s:import namespace="urn:b"/><s:element name="root"><s:complexType><s:group ref="b:g"/></s:complexType></s:element>"#)).unwrap();
    for ns in ["urn:a", "urn:c"] {
        for (child, valid) in [
            ("<b:n>1</b:n>", true),
            ("<n>1</n>", false),
            ("<b:n>0</b:n>", false),
        ] {
            let doc = Document::from_xml(&format!(
                "<r:root xmlns:r='{ns}' xmlns:b='urn:b'>{child}</r:root>"
            ))
            .unwrap();
            assert_eq!(registry.validate(&doc).is_ok(), valid, "{ns} {child}");
        }
    }
}

#[test]
fn chameleon_includes_share_bytes_but_adopt_each_namespace() {
    let shared = format!(
        r#"<s:schema xmlns:s="{XSD}"><s:element name="n" type="Count"/>
      <s:simpleType name="Count"><s:restriction base="s:int"/></s:simpleType></s:schema>"#
    );
    let mut registry = SchemaRegistry::default();
    let roots = ["urn:a", "urn:b"]
        .into_iter()
        .map(|ns| {
            let text = schema(
                ns,
                r#"<s:include xml:base="../common/" schemaLocation="c.xsd"/>
          <s:include schemaLocation="../common/c.xsd"/>"#,
            )
            .replace("<s:schema ", "<s:schema xml:base='parts/' ");
            (format!("{ROOT}/{ns}"), text.into(), None)
        })
        .collect();
    let mut calls = 0;
    registry
        .load_xsd_sources(roots, |uri| {
            calls += 1;
            assert_eq!(uri, "https://example.org/schema/root.xsd/common/c.xsd");
            Some(shared.clone())
        })
        .unwrap();
    assert_eq!(calls, 1);
    for ns in ["urn:a", "urn:b"] {
        assert_eq!(
            registry.element(ns, "n").unwrap().type_id,
            registry.type_id(ns, "Count").unwrap()
        );
    }
    assert_ne!(
        registry.type_id("urn:a", "Count"),
        registry.type_id("urn:b", "Count")
    );
}

#[test]
fn failed_graph_loads_leave_no_components_or_location_cache() {
    let mut registry = SchemaRegistry::default();
    for directive in [
        "<s:include/>",
        "<s:import namespace='urn:a'/>",
        "<s:import namespace='urn:b'/>",
        "<s:include schemaLocation='b'/>",
        "<s:import namespace='urn:c' schemaLocation='b'/>",
        "<s:import namespace='urn:b' schemaLocation='b'/><s:element name='root'/>",
        "<s:element name='late'/><s:include schemaLocation='b'/>",
    ] {
        let root = schema("urn:a", &format!("{directive}<s:element name='root'/>"));
        assert!(
            registry
                .load_xsd_with_resolver(ROOT, &root, |_| Some(schema(
                    "urn:b",
                    "<s:element name='other'/>"
                )))
                .is_err(),
            "{directive}"
        );
        assert!(registry.element("urn:a", "root").is_none());
        assert!(registry.element("urn:b", "other").is_none());
    }
    registry
        .load_xsd_with_resolver(ROOT, &schema("urn:a", "<s:element name='root'/>"), |_| None)
        .unwrap();
}

#[test]
fn xquery_registration_resolves_namespace_only_import_and_nested_include() {
    let mut sc = StaticContext::default();
    sc.register_schema(
        ROOT,
        &schema(
            "urn:a",
            r#"<s:import namespace="urn:b"/>
        <s:simpleType name="Quantity"><s:restriction base="b:Count"/></s:simpleType>"#,
        ),
    )
    .unwrap();
    sc.register_schema(
        "https://example.org/lib/b.xsd",
        &schema("urn:b", "<s:include schemaLocation='count.xsd'/>"),
    )
    .unwrap();
    let query = "import schema namespace a='urn:a'; a:Quantity('003')";
    assert_eq!(
        sc.compile(Language::XQuery, query).err().unwrap().code,
        ErrorCode::XQST0059
    );
    sc.set_schema_resolver(|uri| {
        assert_eq!(uri, "https://example.org/lib/count.xsd");
        Ok(schema(
            "urn:b",
            "<s:simpleType name='Count'><s:restriction base='s:int'/></s:simpleType>",
        ))
    });
    assert_eq!(
        sc.compile(Language::XQuery, query)
            .unwrap()
            .evaluate_xml(&DynamicContext::default())
            .unwrap(),
        "3"
    );
}

fn redefine(body: &str) -> String {
    schema(
        "urn:a",
        &format!("<s:redefine schemaLocation='base.xsd'>{body}</s:redefine>"),
    )
}

#[test]
fn redefined_components_apply_to_original_declarations_and_later_loads() {
    let base = schema(
        "urn:a",
        r#"
        <s:simpleType name="Count"><s:restriction base="s:positiveInteger"/></s:simpleType>
        <s:group name="Fields"><s:sequence><s:element name="n" type="a:Count"/></s:sequence></s:group>
        <s:attributeGroup name="Meta"><s:attribute name="id" use="required"><s:simpleType><s:restriction base="s:int"/></s:simpleType></s:attribute></s:attributeGroup>
        <s:complexType name="Row"><s:group ref="a:Fields"/><s:attributeGroup ref="a:Meta"/></s:complexType>
        <s:element name="row" type="a:Row"/>"#,
    );
    let root = redefine(
        r#"
        <s:simpleType name="Count"><s:restriction base="a:Count"><s:maxInclusive value="4"/></s:restriction></s:simpleType>
        <s:group name="Fields"><s:sequence><s:group ref="a:Fields"/><s:element name="label"/></s:sequence></s:group>
        <s:attributeGroup name="Meta"><s:attributeGroup ref="a:Meta"/><s:attribute name="code" use="required"/></s:attributeGroup>
        <s:complexType name="Row"><s:complexContent><s:extension base="a:Row"><s:sequence><s:element name="tail"/></s:sequence></s:extension></s:complexContent></s:complexType>"#,
    );
    let mut registry = SchemaRegistry::default();
    registry
        .load_xsd_with_resolver(ROOT, &root, |_| Some(base.clone()))
        .unwrap();
    let row = registry.type_id("urn:a", "Row").unwrap();
    assert_eq!(registry.element("urn:a", "row").unwrap().type_id, row);
    assert_ne!(registry.definition(row).unwrap().base, Some(row));
    let valid = "<a:row xmlns:a='urn:a' id='1' code='ok'><n>3</n><label/><tail/></a:row>";
    registry
        .validate(&Document::from_xml(valid).unwrap())
        .unwrap();
    for bad in [
        valid.replace('3', "0"),
        valid.replace('3', "5"),
        valid.replace("<tail/>", ""),
        valid.replace("<label/>", ""),
        valid.replace(" id='1'", ""),
        valid.replace(" code='ok'", ""),
    ] {
        assert!(
            registry
                .validate(&Document::from_xml(&bad).unwrap())
                .is_err(),
            "{bad}"
        );
    }
    registry.load_xsd(&schema("urn:b","<s:import namespace='urn:a'/><s:complexType name='Extra'><s:attributeGroup ref='a:Meta'/></s:complexType>")).unwrap();
}

#[test]
fn chained_redefinitions_follow_chameleon_includes_and_xquery_resolver() {
    let mut sc = StaticContext::default();
    sc.register_schema(ROOT,&redefine("<s:simpleType name='N'><s:restriction base='a:N'><s:maxInclusive value='5'/></s:restriction></s:simpleType>")).unwrap();
    sc.set_schema_resolver(|uri| {
        let body=match uri {
            "https://example.org/schema/base.xsd"=>"<s:redefine schemaLocation='lib.xsd'><s:simpleType name='N'><s:restriction base='N'><s:minInclusive value='2'/></s:restriction></s:simpleType></s:redefine>",
            "https://example.org/schema/lib.xsd"=>"<s:include schemaLocation='types.xsd'/>",
            "https://example.org/schema/types.xsd"=>"<s:simpleType name='N'><s:restriction base='s:int'/></s:simpleType>",
            _=>return Err(ErrorCode::XQST0059),
        };
        Ok(format!("<s:schema xmlns:s='{XSD}'>{body}</s:schema>"))
    });
    let q = sc
        .compile(
            Language::XQuery,
            "import schema namespace a='urn:a'; (1,2,5,6)[. castable as a:N]",
        )
        .unwrap();
    assert_eq!(q.evaluate_xml(&DynamicContext::default()).unwrap(), "2 5");
}

#[test]
fn group_restrictions_and_invalid_redefinitions_are_checked_before_publication() {
    let base = schema(
        "urn:a",
        r#"
        <s:simpleType name="N"><s:restriction base="s:int"/></s:simpleType>
        <s:group name="G"><s:sequence><s:element name="n"/><s:element name="opt" minOccurs="0"/></s:sequence></s:group>
        <s:attributeGroup name="A"><s:attribute name="id" use="required"/><s:attribute name="opt"/></s:attributeGroup>"#,
    );
    let mut registry = SchemaRegistry::default();
    for body in [
        "<s:element name='n'/>",
        "<s:simpleType name='N'><s:restriction base='s:int'/></s:simpleType>",
        "<s:simpleType name='Missing'><s:restriction base='a:Missing'/></s:simpleType>",
        "<s:complexType name='N'><s:complexContent><s:extension base='a:N'/></s:complexContent></s:complexType>",
        "<s:group name='G'><s:sequence><s:group ref='a:G' minOccurs='0'/></s:sequence></s:group>",
        "<s:group name='G'><s:sequence><s:element name='other'/></s:sequence></s:group>",
        "<s:attributeGroup name='A'><s:attributeGroup ref='a:A'/><s:attributeGroup ref='a:A'/></s:attributeGroup>",
        "<s:attributeGroup name='A'/>",
    ] {
        assert!(
            registry
                .load_xsd_with_resolver(ROOT, &redefine(body), |_| Some(base.clone()))
                .is_err(),
            "{body}"
        );
        assert!(registry.type_id("urn:a", "N").is_none());
    }
    registry.load_xsd_with_resolver(ROOT,&redefine("<s:group name='G'><s:sequence><s:element name='n'/></s:sequence></s:group><s:attributeGroup name='A'><s:attribute name='id' use='required'/></s:attributeGroup>"),|_|Some(base.clone())).unwrap();
}

#[test]
fn cyclic_redefinitions_and_unrelated_originals_are_rejected() {
    let root = redefine("<s:attributeGroup name='A'/>");
    let cycle = root.replace("base.xsd", "root.xsd");
    let mut registry = SchemaRegistry::default();
    assert!(
        registry
            .load_xsd_with_resolver(ROOT, &root, |_| Some(cycle.clone()))
            .is_err()
    );
    let unrelated = schema("urn:a", "<s:attributeGroup name='A'/>");
    let roots = vec![
        (ROOT.into(), root.into(), None),
        (
            "https://example.org/unrelated.xsd".into(),
            unrelated.into(),
            None,
        ),
    ];
    assert!(
        registry
            .load_xsd_sources(roots, |_| Some(schema("urn:a", "")))
            .is_err()
    );
}
