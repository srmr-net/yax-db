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
