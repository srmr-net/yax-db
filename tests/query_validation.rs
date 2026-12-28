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
            ("count(/*/schema-attribute(t:flag))", "1"),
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

#[test]
fn restriction_constructors_and_casts_share_facets() {
    assert_eq!(
        run(
            r#"let $make := t:Quantity#1, $lookup := function-lookup(xs:QName("t:Quantity"), 1)
        return (t:Quantity("007") instance of t:Quantity, $make(2) + $lookup(3),
                0 castable as t:Quantity, "4" cast as t:Quantity instance of xs:int,
                empty(t:Quantity(())), empty(() cast as t:Quantity?))"#
        ),
        "true 5 false true true true"
    );
    for expr in [
        "t:Quantity('0')",
        "0 cast as t:Quantity",
        "t:Quantity#1('invalid')",
    ] {
        assert_eq!(
            compile(expr)
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            FORG0001
        );
    }
    assert_eq!(
        run("function($n as t:Quantity) as xs:int {$n}(xs:untypedAtomic('8'))"),
        "8"
    );
}

#[test]
fn lists_and_unions_preserve_member_types() {
    let mut sc = StaticContext::default();
    sc.register_schema("urn:lists",r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:types" targetNamespace="urn:types">
        <xs:simpleType name="number"><xs:union memberTypes="xs:integer xs:float"/></xs:simpleType>
        <xs:simpleType name="numbers"><xs:list itemType="t:number"/></xs:simpleType>
        <xs:element name="numbers" type="t:numbers"/>
    </xs:schema>"#).unwrap();
    let q=sc.compile(Language::XQuery,r#"import schema namespace t="urn:types";
        let $n:=validate { <t:numbers>12 2.5</t:numbers> }
        return (12 instance of t:number, "12" instance of t:number, t:number("2.5") instance of xs:float,
                t:numbers("3 4") instance of xs:integer+, function($v as t:number+) {count($v)}($n),
                function($v as t:number) {$v instance of xs:integer}(xs:untypedAtomic("12")))"#).unwrap();
    assert_eq!(
        q.evaluate_xml(&DynamicContext::default()).unwrap(),
        "true false true true 2 true"
    );
}

#[test]
fn construction_preserves_or_strips_full_subtrees() {
    for (mode, expected) in [
        ("preserve", "true true true 3"),
        ("strip", "false false false 1"),
    ] {
        let expr = format!(
            r#"declare construction {mode};
            let $n:=validate {{ {ORDER} }},
                $copy:=<a><b>{{ $n/@*, $n/* }}</b></a>/b,
                $computed:=element r {{$copy/*}}
            return ($copy/@t:flag instance of attribute(*,xs:boolean),
                $copy/t:qty instance of schema-element(t:qty),
                data($computed/t:qty) instance of t:Quantity,count(data($copy/t:tags)))"#
        );
        assert_eq!(run(&expr), expected);
    }
    assert_eq!(
        run("deep-equal(validate {<t:qty>02</t:qty>}, validate {<t:qty>2</t:qty>})"),
        "true"
    );
    assert_eq!(
        run(
            "deep-equal(validate type xs:integer {<e>2012</e>},validate type xs:gYear {<e>2012</e>})"
        ),
        "false"
    );
}

#[test]
fn function_result_schema_is_local_and_validation_is_optional() {
    let q = Query::xquery(
        r#"import schema namespace f="http://www.w3.org/2005/xpath-functions";
        let $r:=analyze-string("a","(a)"), $json:='[1,true]'
        return ($r instance of schema-element(f:analyze-string-result),
                $r//@nr instance of attribute(nr,xs:positiveInteger),
                json-to-xml($json)/* instance of schema-element(f:array),
                json-to-xml($json,map{"validate":true()})/* instance of schema-element(f:array))"#,
    )
    .unwrap();
    assert_eq!(
        q.evaluate_xml(&DynamicContext::default()).unwrap(),
        "true true false true"
    );
}

#[test]
fn substitution_members_match_declarations_and_content_models() {
    let mut sc = StaticContext::default();
    sc.register_schema("urn:people",r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:p="urn:people" targetNamespace="urn:people">
      <xs:element name="alias" substitutionGroup="p:name"/>
      <xs:element name="name" type="xs:token"/>
      <xs:element name="person"><xs:complexType><xs:sequence><xs:element ref="p:name"/></xs:sequence></xs:complexType></xs:element>
    </xs:schema>"#).unwrap();
    let q=sc.compile(Language::XQuery,r#"import schema namespace p="urn:people";
        let $v := validate { <p:person><p:alias> A  B </p:alias></p:person> }
        return ($v/* instance of schema-element(p:name), $v/* instance of element(p:name), data($v/*))"#).unwrap();
    assert_eq!(
        q.evaluate_xml(&DynamicContext::default()).unwrap(),
        "true false A B"
    );
    let mut r = SchemaRegistry::default();
    assert!(
        r.load_xsd(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
        <xs:element name="a" substitutionGroup="b"/><xs:element name="b" substitutionGroup="a"/>
    </xs:schema>"#
        )
        .is_err()
    );
    assert!(r.element("", "a").is_none());
}

#[test]
fn materialization_keeps_mixed_content_and_original_snapshot() {
    let mut r = SchemaRegistry::default();
    r.load_xsd(r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:element name="root"><xs:complexType><xs:sequence>
        <xs:element name="part"><xs:complexType mixed="true"><xs:sequence><xs:element name="br"/></xs:sequence></xs:complexType></xs:element>
      </xs:sequence><xs:attribute name="flag" type="xs:boolean" default="true"/></xs:complexType></xs:element>
    </xs:schema>"#).unwrap();
    let source = Document::from_xml("<root>  <part> a <br/> b </part>  </root>").unwrap();
    let copy = r
        .validate(&source)
        .unwrap()
        .materialized_document()
        .unwrap()
        .unwrap();
    let ctx = DynamicContext::validated_document(&copy, &r).unwrap();
    let q = Query::xpath(
        "(count(/*/text()), string-length(string(/*)), data(/*/@flag) instance of xs:boolean)",
    )
    .unwrap();
    assert_eq!(q.evaluate_xml(&ctx).unwrap(), "0 6 true");
    assert_eq!(source.query("count(/*/text())").unwrap(), ["2"]);
    assert!(
        r.validate(&copy)
            .unwrap()
            .materialized_document()
            .unwrap()
            .is_none()
    );
}

#[test]
fn namespace_sensitive_copies_and_typed_function_tests() {
    assert_eq!(
        run("t:Quantity#1 instance of function(xs:anyAtomicType?) as xs:integer?"),
        "true"
    );
    assert_eq!(
        run("map{t:Quantity(2): 3} instance of map(t:Quantity, xs:integer)"),
        "true"
    );
    let expr = r#"declare copy-namespaces no-preserve, inherit;
        let $n := validate type xs:QName { <v xmlns:p="urn:p">p:item</v> }
        return <copy>{$n}</copy>"#;
    assert_eq!(
        compile(expr)
            .evaluate(&DynamicContext::default())
            .unwrap_err()
            .code,
        XQTY0086
    );
    assert!(run(&expr.replace("let $n", "declare construction strip; let $n")).contains("p:item"));
}

#[test]
fn schema_location_hints_use_only_the_host_resolver() {
    let mut sc = StaticContext::default();
    sc.set_base_uri("https://example.org/main.xq").unwrap();
    sc.set_schema_resolver(|location| match location {
        "https://example.org/shop.xsd" => Ok(XSD.into()),
        _ => Err(XQST0059),
    });
    for hints in ["'missing','shop.xsd'", "'shop.xsd','missing'"] {
        let q = sc
            .compile(
                Language::XQuery,
                &format!("import schema namespace t='urn:shop' at {hints}; t:Quantity(1)"),
            )
            .unwrap();
        assert_eq!(q.evaluate_xml(&DynamicContext::default()).unwrap(), "1");
    }
    for source in [
        "import schema 'urn:shop' at 'missing'; 1",
        "import schema 'urn:wrong' at 'shop.xsd'; 1",
    ] {
        assert_eq!(
            sc.compile(Language::XQuery, source).err().unwrap().code,
            XQST0059
        );
    }
    assert_eq!(
        Query::xquery("validate lax {<e/>} ! string()")
            .err()
            .unwrap()
            .code,
        XPST0003
    );
    assert!(Query::xquery("(validate lax {<e/>}) ! string()").is_ok());
}

#[test]
fn skip_invalidates_changed_values_but_preserves_sibling_annotations() {
    let mut registry = SchemaRegistry::default();
    registry.load_xsd(XSD).unwrap();
    let base = Document::from_xml(ORDER).unwrap();
    let mut ctx = DynamicContext::default();
    ctx.set_focus(
        Item::Node(registry.validate(&base).unwrap().validated_node(0).unwrap()),
        1,
        1,
    )
    .unwrap();
    let result = compile("declare revalidation skip; replace value of node //t:qty with 'bad'")
        .plan_updates(&base, &ctx)
        .unwrap()
        .apply()
        .unwrap();
    let mut after = DynamicContext::default();
    after
        .set_focus(
            Item::Node(yax_db::query::Node::stored(&result, 0).unwrap()),
            1,
            1,
        )
        .unwrap();
    assert_eq!(compile("(data(//t:qty) instance of xs:untypedAtomic, sum(//t:tags),data(/*/@t:flag) instance of xs:boolean)").evaluate_xml(&after).unwrap(),"true 12 true");
}

#[test]
fn revalidate_transform_against_registered_declarations() {
    assert_eq!(
        run(
            "declare revalidation lax; copy $x := <wrapper/> modify insert node <t:qty>3</t:qty> into $x return data($x/t:qty) instance of t:Quantity"
        ),
        "true"
    );
    for mode in ["strict", "lax"] {
        let q = compile(&format!(
            "declare revalidation {mode}; copy $x := <t:qty>1</t:qty> modify replace value of node $x with 0 return $x"
        ));
        assert_eq!(
            q.evaluate_xml(&DynamicContext::default()).unwrap_err().code,
            XQDY0027
        );
    }
}

#[test]
fn put_observes_revalidated_roots_and_rejects_invalid_batches() {
    let mut sc = StaticContext::default();
    sc.register_schema("urn:status",r#"<s:schema xmlns:s="http://www.w3.org/2001/XMLSchema">
        <s:element name="r"><s:complexType><s:sequence><s:element name="n" type="s:int"/></s:sequence>
        <s:attribute name="status" default="ok"/></s:complexType></s:element>
    </s:schema>"#).unwrap();
    let query = |value: &str| {
        sc.compile(Language::XQuery,&format!("declare revalidation strict;
        import schema '' at 'urn:status';
        let $x := <r><n>0</n></r> return (put($x,'urn:out'), replace value of node $x/n with '{value}')")).unwrap()
    };
    let ctx = DynamicContext::default();
    let result = query("3").apply_updates_with_puts(&[], &ctx).unwrap();
    assert_eq!(result.puts[0].bytes, br#"<r status="ok"><n>3</n></r>"#);
    assert!(matches!(query("bad").apply_updates_with_puts(&[],&ctx),
        Err(yax_db::query::update::UpdateError::Query(e)) if e.code==XQDY0027));
}

#[test]
fn union_map_keys_and_nilled_element_only_content() {
    let mut sc = StaticContext::default();
    sc.register_schema("urn:keys",r#"<s:schema xmlns:s="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:keys" targetNamespace="urn:keys">
        <s:simpleType name="key"><s:union memberTypes="s:date s:integer"/></s:simpleType>
        <s:simpleType name="list"><s:list itemType="s:integer"/></s:simpleType>
        <s:simpleType name="impure"><s:union memberTypes="s:date t:list"/></s:simpleType>
        <s:element name="r" nillable="true"><s:complexType><s:sequence><s:element name="required"/></s:sequence></s:complexType></s:element>
    </s:schema>"#).unwrap();
    let query = |expr: &str| {
        sc.compile(
            Language::XQuery,
            &format!("import schema namespace t='urn:keys'; {expr}"),
        )
    };
    let ctx = DynamicContext::default();
    assert_eq!(
        query("map{1:'a', current-date():'b'} instance of map(t:key,xs:string)")
            .unwrap()
            .evaluate_xml(&ctx)
            .unwrap(),
        "true"
    );
    assert_eq!(
        query("map{} instance of map(t:impure,item()*)")
            .unwrap_err()
            .code,
        XPST0051
    );
    assert_eq!(
        query("data(validate {<t:r xsi:nil='true'/>})")
            .unwrap()
            .evaluate_xml(&ctx)
            .unwrap_err()
            .code,
        FOTY0012
    );
}

#[test]
fn skip_preserves_inserted_and_replaced_types_only_in_typed_parents() {
    let mut r = SchemaRegistry::default();
    r.load_xsd(XSD).unwrap();
    let plain = Document::from_xml(ORDER).unwrap();
    let typed = r.validated_document(&plain).unwrap();
    for (base, construction, expected) in [
        (&typed, "preserve", "true true"),
        (&typed, "strip", "false false"),
        (&plain, "preserve", "false false"),
    ] {
        let q=compile(&format!("declare construction {construction};
        let $source := validate {{ {ORDER} }}
        return (replace node /*/t:qty with $source/t:qty, insert node $source/t:tags as first into /*)"));
        let result = q
            .plan_updates(base, &DynamicContext::default())
            .unwrap()
            .apply()
            .unwrap();
        assert_eq!(
            compile(
                "(data(/*/t:qty) instance of t:Quantity, data(/*/t:tags[1]) instance of xs:int+)"
            )
            .evaluate_xml(&DynamicContext::document(&result))
            .unwrap(),
            expected
        );
    }
}

#[test]
fn unchanged_validated_focus_and_comment_only_updates_keep_annotations() {
    let mut r = SchemaRegistry::default();
    r.load_xsd(XSD).unwrap();
    let base = Document::from_xml(ORDER).unwrap();
    let mut ctx = DynamicContext::default();
    ctx.set_focus(
        Item::Node(r.validate(&base).unwrap().validated_node(0).unwrap()),
        1,
        1,
    )
    .unwrap();
    for body in [
        "delete nodes /missing",
        "insert node comment {'note'} into /*/t:qty",
        "insert node processing-instruction p {'v'} into /*",
    ] {
        // No schema in the query context. Revalidating this tree would fail.
        let q = Query::xquery(&format!(
            "declare revalidation strict; declare namespace t='urn:shop'; {body}"
        ))
        .unwrap();
        let result = q.plan_updates(&base, &ctx).unwrap().apply().unwrap();
        assert_eq!(
            compile(
                "(/* instance of schema-element(t:order),data(/*/t:qty) instance of t:Quantity)"
            )
            .evaluate_xml(&DynamicContext::document(&result))
            .unwrap(),
            "true true"
        );
    }
    assert_eq!(
        run(
            "declare revalidation strict; copy $x := <unknown/> modify insert node comment {'ok'} into $x return string($x/comment())"
        ),
        "ok"
    );
}

#[test]
fn constructed_put_uses_surviving_descendant_after_revalidation() {
    let mut sc = StaticContext::default();
    sc.register_schema("urn:put",r#"<s:schema xmlns:s="http://www.w3.org/2001/XMLSchema">
        <s:element name="r"><s:complexType><s:sequence>
        <s:element name="n" maxOccurs="unbounded"><s:complexType><s:simpleContent><s:extension base="s:int">
        <s:attribute name="status" default="ok"/></s:extension></s:simpleContent></s:complexType></s:element>
        </s:sequence><s:attribute name="version" default="1"/></s:complexType></s:element>
    </s:schema>"#).unwrap();
    let query=sc.compile(Language::XQuery,"declare revalidation strict; import schema '' at 'urn:put';
        let $x := <r><n>2</n><n>3</n></r> return
        (put($x/n[2],'urn:second'),insert node <n>1</n> as first into $x, replace value of node $x/n[2] with 4)").unwrap();
    let result = query
        .apply_updates_with_puts(&[], &DynamicContext::default())
        .unwrap();
    assert_eq!(result.puts[0].bytes, br#"<n status="ok">4</n>"#);
}

#[test]
fn namespace_sensitive_attribute_updates_obey_construction_mode() {
    let mut sc = StaticContext::default();
    sc.register_schema("urn:q",r#"<s:schema xmlns:s="http://www.w3.org/2001/XMLSchema">
        <s:element name="r"><s:complexType><s:attribute name="a" type="s:QName"/></s:complexType></s:element>
    </s:schema>"#).unwrap();
    for action in ["insert node $a into $x", "replace node $x/@old with $a"] {
        for mode in ["preserve", "strip"] {
            let q=sc.compile(Language::XQuery,&format!("declare construction {mode}; import schema '' at 'urn:q';
              let $a := (validate {{ <r xmlns:p='urn:p' a='p:local'/> }})/@a, $x := <x old='v'/> return {action}")).unwrap();
            let result = q.apply_constructed_updates(&DynamicContext::default());
            if mode == "preserve" {
                assert!(
                    matches!(result,Err(yax_db::query::update::UpdateError::Query(e)) if e.code==XQTY0086)
                );
            } else {
                assert!(result.is_ok());
            }
        }
    }
}
