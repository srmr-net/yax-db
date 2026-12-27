use yax_db::{
    Document,
    query::{DynamicContext, ErrorCode::*, Item, Language, Query, StaticContext},
    schema::SchemaRegistry,
};

const XSD: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:shop" targetNamespace="urn:shop" elementFormDefault="qualified">
<xs:simpleType name="Quantity"><xs:restriction base="xs:int"><xs:minInclusive value="1"/></xs:restriction></xs:simpleType>
<xs:element name="qty" type="t:Quantity" nillable="true"/>
<xs:attribute name="flag" type="xs:boolean"/>
<xs:element name="order"><xs:complexType><xs:sequence>
<xs:element ref="t:qty"/><xs:element name="tags"><xs:simpleType><xs:list itemType="xs:int"/></xs:simpleType></xs:element>
</xs:sequence><xs:attribute ref="t:flag" use="required"/></xs:complexType></xs:element>
</xs:schema>"#;
const ORDER: &str =
    "<t:order xmlns:t='urn:shop' t:flag='1'><t:qty>02</t:qty><t:tags>3 4 5</t:tags></t:order>";
fn context() -> StaticContext {
    let mut s = StaticContext::default();
    s.set_base_uri("https://example.org/main.xq").unwrap();
    s.register_schema("https://example.org/shop.xsd", XSD)
        .unwrap();
    s
}
fn compile(src: &str) -> Query {
    context()
        .compile(
            Language::XQuery,
            &format!("import schema namespace t='urn:shop' at 'shop.xsd'; {src}"),
        )
        .unwrap()
}
fn run(src: &str) -> String {
    compile(src)
        .evaluate_xml(&DynamicContext::default())
        .unwrap()
}
#[test]
fn stored_xpath_keeps_types_and_identity() {
    let mut r = SchemaRegistry::default();
    r.load_xsd(XSD).unwrap();
    let doc = Document::from_xml(ORDER).unwrap();
    assert!(r.annotate(&doc).validated_node(0).is_none());
    let root = r.validate(&doc).unwrap().validated_node(0).unwrap();
    assert_eq!(root.reference(), doc.node_ref(0));
    let mut ctx = DynamicContext::default();
    ctx.set_focus(Item::Node(root), 1, 1).unwrap();
    let mut sc = StaticContext::default();
    sc.set_schema_registry(r.clone());
    sc.namespace("t", "urn:shop");
    for scan in [false, true] {
        ctx.use_indexes(!scan);
        for (expr, want) in [
            ("data(//t:qty) instance of t:Quantity", "true"),
            ("data(//t:qty) instance of xs:integer", "true"),
            ("//t:qty + 1", "3"),
            ("sum(//t:tags)", "12"),
            ("count(data(//t:tags))", "3"),
            ("//t:tags = 4", "true"),
            ("data(/*/@t:flag) instance of xs:boolean", "true"),
            ("/* instance of schema-element(t:order)", "true"),
            ("/*/@t:flag instance of schema-attribute(t:flag)", "true"),
            ("count(//element(t:qty,xs:int))", "1"),
            ("string(//t:qty)", "02"),
        ] {
            assert_eq!(
                sc.compile(Language::XPath, expr)
                    .unwrap()
                    .evaluate_xml(&ctx)
                    .unwrap(),
                want,
                "{expr}"
            );
        }
    }
}
#[test]
fn validated_copies_and_list_atomization() {
    assert_eq!(
        run(&format!(
            "let $n := {ORDER}, $v := validate strict {{$n}} return ($n is $v, empty($v/..),data($v/t:tags), data($v/@t:flag), $v/t:qty instance of element(*,t:Quantity))"
        )),
        "false true 3 4 5 true true"
    );
    assert_eq!(
        run(&format!(
            "let $v := validate {{document {{{ORDER}}}}} return ($v instance of document-node(schema-element(t:order)), sum($v//t:tags))"
        )),
        "true 12"
    );
    assert_eq!(
        compile(&format!("data(validate {{{ORDER}}})"))
            .evaluate(&DynamicContext::default())
            .unwrap_err()
            .code,
        FOTY0012
    );
}
#[test]
fn modes_and_errors() {
    assert_eq!(
        run("data(validate type t:Quantity {<other>+02</other>}) instance of t:Quantity"),
        "true"
    );
    assert_eq!(
        run("data(validate lax {<unknown>2</unknown>}) instance of xs:untypedAtomic"),
        "true"
    );
    assert_eq!(
        run(
            "let $v := validate {<t:qty xsi:nil='true'/>} return (nilled($v), empty(data($v)), $v instance of element(t:qty,t:Quantity?), $v instance of element(t:qty,t:Quantity))"
        ),
        "true true true false"
    );
    for (src, code) in [
        ("validate { 42 }", XQTY0030),
        ("validate { (<a/>, <b/>) }", XQTY0030),
        ("validate { document {<a/>,<b/>} }", XQDY0061),
        ("validate { <unknown/> }", XQDY0084),
        ("validate lax {<t:qty>0</t:qty>}", XQDY0027),
        ("validate type xs:integer {<x>invalid</x>}", XQDY0027),
    ] {
        assert_eq!(
            compile(src)
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            code,
            "{src}"
        );
    }
}
#[test]
fn imports_are_local_to_compilation() {
    let s = context();
    let q=s.compile(Language::XQuery,"import schema default element namespace 'urn:shop'; data(validate {<qty>7</qty>}) instance of Quantity").unwrap();
    assert_eq!(q.evaluate_xml(&DynamicContext::default()).unwrap(), "true");
    for (source, code) in [
        ("import schema 'wrong' at 'shop.xsd'; 1", XQST0059),
        (
            "import schema 'urn:shop'; import schema 'urn:shop'; 1",
            XQST0058,
        ),
        ("import schema 'urn:shop' at 'file:///missing'; 1", XQST0059),
        ("validate type Q{urn:shop}Quantity {<q/>}", XQST0104),
    ] {
        assert_eq!(s.compile(Language::XQuery, source).unwrap_err().code, code);
    }
}

#[test]
fn lax_assessment_checks_nested_types_and_id_references() {
    let src = r#"let $doc := validate lax {document {
        <r xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <parent xml:id="p"><key xsi:type="xs:ID">k</key></parent>
          <other><link xsi:type="xs:IDREFS">k p</link></other>
        </r>}}
        return ($doc/id('k')/name(),$doc/element-with-id('k')/name(),$doc/idref(('k','p'))/name(),$doc/id('p')/name())"#;
    assert_eq!(
        Query::xquery(src)
            .unwrap()
            .evaluate_xml(&DynamicContext::default())
            .unwrap(),
        "key parent link parent"
    );
}

#[test]
fn implicit_and_explicit_atomization_agree() {
    let mut r = SchemaRegistry::default();
    r.load_xsd(XSD).unwrap();
    let d = Document::from_xml(ORDER).unwrap();
    let ctx = DynamicContext::validated_document(&d, &r).unwrap();
    let seq = Query::xpath("/*/*[2]").unwrap().evaluate(&ctx).unwrap();
    assert_eq!(seq[0].atomized_values().unwrap().len(), 3);
    assert_eq!(seq[0].atomize().unwrap_err(), XPTY0004);
    assert_eq!(
        Query::xpath("string-join(/*/*[2],'-')")
            .unwrap()
            .evaluate_xml(&ctx)
            .unwrap(),
        "3-4-5"
    );
    assert_eq!(
        run("data(validate type xs:untypedAtomic {<x>3</x>}) instance of xs:untypedAtomic"),
        "true"
    );
    assert_eq!(
        compile("validate type xs:untypedAtomic {<x><c/></x>}")
            .evaluate(&ctx)
            .unwrap_err()
            .code,
        XPTY0004
    );
}

#[test]
fn validate_supplies_defaults_only_on_the_copy() {
    let mut sc = StaticContext::default();
    sc.register_schema("urn:defaults",r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
        <xs:element name="r"><xs:complexType><xs:sequence><xs:element name="n" type="xs:integer" default="12"/></xs:sequence>
        <xs:attribute name="status" type="xs:boolean" default="true"/></xs:complexType></xs:element>
        </xs:schema>"#).unwrap();
    let q=sc.compile(Language::XQuery,"import schema '' at 'urn:defaults'; let $a:=<r><n/></r>, $b:=validate {$a} return (empty($a/@status),data($b/@status) instance of xs:boolean,string($b/n),data($b/n)+1)").unwrap();
    assert_eq!(
        q.evaluate_xml(&DynamicContext::default()).unwrap(),
        "true true 12 13"
    );
}

#[test]
fn library_imports_use_the_library_base_and_host_sources() {
    let mut sc = context();
    sc.register_module(
        "urn:lib",
        "https://example.org/modules/lib.xqm",
        r#"
        module namespace m="urn:lib";
        import schema namespace localshop="urn:shop" at "../shop.xsd";
        declare function m:quantity() as xs:integer {
          data(validate {<localshop:qty>20</localshop:qty>})
        };
    "#,
    )
    .unwrap();
    let q = sc
        .compile(
            Language::XQuery,
            "import module namespace m='urn:lib'; m:quantity() + 1",
        )
        .unwrap();
    assert_eq!(q.evaluate_xml(&DynamicContext::default()).unwrap(), "21");
    assert_eq!(
        sc.compile(
            Language::XQuery,
            "import module namespace m='urn:lib'; localshop:qty"
        )
        .unwrap_err()
        .code,
        XPST0081
    );
}
