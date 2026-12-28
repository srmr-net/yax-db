use yax_db::{
    Document,
    schema::{SchemaRegistry, XSD},
};

fn registry(body: &str) -> SchemaRegistry {
    let mut r = SchemaRegistry::default();
    r.load_xsd(&format!(
        r#"<s:schema xmlns:s="{XSD}" xmlns:q="urn:q">{body}</s:schema>"#
    ))
    .unwrap();
    r
}
fn check(r: &SchemaRegistry, good: &[&str], bad: &[&str]) {
    for xml in good {
        let doc = Document::from_xml(xml).unwrap();
        r.validate(&doc).unwrap_or_else(|e| panic!("{xml}: {e}"));
    }
    for xml in bad {
        let doc = Document::from_xml(xml).unwrap();
        assert!(r.validate(&doc).is_err(), "accepted {xml}");
    }
}

#[test]
fn builtins_and_typed_annotations() {
    let r = registry(
        "<s:element name='n' type='s:unsignedByte'/><s:element name='d' type='s:date'/><s:element name='b' type='s:boolean'/>",
    );
    check(
        &r,
        &["<n> +255 </n>", "<d>2024-02-29</d>", "<b>0</b>"],
        &[
            "<n>-1</n>",
            "<n>256</n>",
            "<n>2.5</n>",
            "<n>1<a/></n>",
            "<b>True</b>",
            "<d>2023-02-29</d>",
            "<other/>",
        ],
    );
    let doc = Document::from_xml("<!--before--><n>10</n>").unwrap();
    let a = r.validate(&doc).unwrap();
    assert_eq!(a.type_id(2), r.type_id(XSD, "unsignedByte"));
    let invalid = Document::from_xml("<n>999</n>").unwrap();
    assert!(r.annotate(&invalid).type_id(1).is_some());
    assert_eq!(r.validate(&invalid).unwrap_err().pre, 1);
}

#[test]
fn numeric_and_temporal_facets() {
    let r=registry("<s:simpleType name='Amount'><s:restriction base='s:decimal'><s:minInclusive value='0'/><s:maxExclusive value='1000'/><s:totalDigits value='4'/><s:fractionDigits value='2'/></s:restriction></s:simpleType>
        <s:element name='n' type='Amount'/>
        <s:element name='d'><s:simpleType><s:restriction base='s:date'><s:minExclusive value='2020-01-01'/><s:maxInclusive value='2021-12-31'/></s:restriction></s:simpleType></s:element>");
    check(
        &r,
        &["<n>0.00</n>", "<n>00012.340</n>", "<d>2021-12-31</d>"],
        &[
            "<n>1000</n>",
            "<n>-0.1</n>",
            "<n>0.001</n>",
            "<n>123.45</n>",
            "<d>2020-01-01</d>",
            "<d>2022-01-01</d>",
        ],
    );
}

#[test]
fn restrictions_use_normalized_lexical_and_typed_values() {
    let r = registry(
        r#"<s:simpleType name="Token"><s:restriction base="s:string"><s:whiteSpace value="collapse"/><s:pattern value="[A-Z]+"/><s:pattern value="[0-9]+"/></s:restriction></s:simpleType>
        <s:element name="t"><s:simpleType><s:restriction base="Token"><s:minLength value="2"/><s:maxLength value="3"/><s:pattern value="A.*|1.*"/></s:restriction></s:simpleType></s:element>
        <s:element name="n"><s:simpleType><s:restriction base="s:integer"><s:enumeration value="2"/><s:enumeration value="3"/></s:restriction></s:simpleType></s:element>
        <s:element name="q"><s:simpleType><s:restriction base="s:QName"><s:enumeration value="q:yes"/></s:restriction></s:simpleType></s:element>
        <s:element name="u"><s:simpleType><s:restriction base="s:string"><s:length value="2"/></s:restriction></s:simpleType></s:element>"#,
    );
    check(
        &r,
        &[
            "<t> AB </t>",
            "<t>123</t>",
            "<n>+003</n>",
            "<q xmlns:a='urn:q'>a:yes</q>",
            "<u>é🙂</u>",
        ],
        &[
            "<t>A</t>",
            "<t>ABCD</t>",
            "<t>Ax</t>",
            "<t>BC</t>",
            "<t>1x</t>",
            "<n>4</n>",
            "<q xmlns:q='wrong'>q:yes</q>",
            "<u>é</u>",
        ],
    );
}

#[test]
fn lists_unions_and_binary_lengths() {
    let r=registry("<s:simpleType name='Ints'><s:list itemType='s:positiveInteger'/></s:simpleType>
    <s:element name='l'><s:simpleType><s:restriction base='Ints'><s:length value='2'/></s:restriction></s:simpleType></s:element>
    <s:element name='u'><s:simpleType><s:union memberTypes='s:date s:int'/></s:simpleType></s:element>
    <s:element name='b'><s:simpleType><s:restriction base='s:base64Binary'><s:length value='2'/></s:restriction></s:simpleType></s:element>");
    check(
        &r,
        &[
            "<l>1  2</l>",
            "<u>2</u>",
            "<u>2024-01-01</u>",
            "<b>YWI=</b>",
        ],
        &["<l>1</l>", "<l>1 0</l>", "<u>abc</u>", "<b>YQ==</b>"],
    );
}

#[test]
fn group_occurrences_and_empty_groups() {
    let r=registry("<s:element name='r'><s:complexType><s:sequence>
        <s:sequence minOccurs='0' maxOccurs='unbounded'><s:element name='start' minOccurs='0'/></s:sequence>
        <s:choice minOccurs='1' maxOccurs='2'><s:element name='a' type='s:int'/><s:sequence><s:element name='b'/><s:element name='c'/></s:sequence></s:choice>
        <s:element name='end'/></s:sequence></s:complexType></s:element>
        <s:element name='all'><s:complexType><s:all><s:element name='x'/><s:element name='y' minOccurs='0'/></s:all></s:complexType></s:element>");
    check(
        &r,
        &[
            "<r><a>2</a><end/></r>",
            "<r><start/><b/><c/><a>3</a><end/></r>",
            "<all><y/><x/></all>",
            "<all><x/></all>",
        ],
        &[
            "<r><end/></r>",
            "<r><b/><end/></r>",
            "<r><a>1</a><a>2</a><a>3</a><end/></r>",
            "<r><a>x</a><end/></r>",
            "<all><y/></all>",
            "<all><x/><x/></all>",
        ],
    );
}

#[test]
fn inherited_attributes_and_content() {
    let r=registry("<s:complexType name='Base'><s:sequence><s:element name='a'/></s:sequence><s:attribute name='id' type='s:ID' use='required'/></s:complexType>
        <s:complexType name='Derived'><s:complexContent><s:extension base='Base'><s:sequence><s:element name='b'/></s:sequence><s:attribute name='level' type='s:int' fixed='2'/></s:extension></s:complexContent></s:complexType>
        <s:element name='r' type='Derived'/>
        <s:element name='v'><s:complexType><s:simpleContent><s:extension base='s:int'><s:attribute name='flag' type='s:boolean' use='required'/></s:extension></s:simpleContent></s:complexType></s:element>");
    check(
        &r,
        &[
            "<r id='abc' level='02'><a/> <b/></r>",
            "<v flag='true'>1<!--ok-->2</v>",
        ],
        &[
            "<r><a/><b/></r>",
            "<r id='1'><a/><b/></r>",
            "<r id='ok' level='3'><a/><b/></r>",
            "<r id='ok'><b/><a/></r>",
            "<r id='ok'>text<a/><b/></r>",
            "<v flag='true'>x</v>",
            "<v flag='false' bad='1'>1</v>",
            "<v>1</v>",
        ],
    );
    let d = Document::from_xml("<v flag='bad'>42</v>").unwrap();
    assert_eq!(r.validate(&d).unwrap_err().pre, 2);
}

#[test]
fn nil_defaults_and_type_overrides() {
    let r = registry(
        "<s:element name='n' type='s:integer' nillable='true' default='1'/><s:element name='m' type='s:int' fixed='3'/>",
    );
    check(
        &r,
        &[
            "<n/>",
            "<m>03</m>",
            "<n xmlns:i='http://www.w3.org/2001/XMLSchema-instance' i:nil='1'/>",
            "<n xmlns:i='http://www.w3.org/2001/XMLSchema-instance' xmlns:s='http://www.w3.org/2001/XMLSchema' i:type='s:byte'>4</n>",
        ],
        &[
            "<m>2</m>",
            "<n xmlns:i='http://www.w3.org/2001/XMLSchema-instance' i:nil='1'>1</n>",
            "<n xmlns:i='http://www.w3.org/2001/XMLSchema-instance' xmlns:s='http://www.w3.org/2001/XMLSchema' i:type='s:byte'>400</n>",
        ],
    );
}

#[test]
#[ignore = "requires the QT4 submodule"]
fn qt4_instances() {
    for file in ["bib", "atomic"] {
        let mut r = SchemaRegistry::default();
        let read =
            |ext| std::fs::read_to_string(format!("tests/suites/qt4/docs/{file}.{ext}")).unwrap();
        r.load_xsd(&read("xsd")).unwrap();
        let xml = read("xml");
        r.validate(&Document::from_xml(&xml).unwrap()).unwrap();
        let bad = xml
            .replace("1994", "oops")
            .replace("P1Y2M3DT10H30M", "oops");
        assert!(r.validate(&Document::from_xml(&bad).unwrap()).is_err());
    }
}

#[test]
fn identity_checks_cover_forward_references_and_derived_ids() {
    let r=registry("<s:simpleType name='Key'><s:restriction base='s:ID'/></s:simpleType>
        <s:element name='r'><s:complexType><s:sequence><s:element name='id' type='Key' maxOccurs='unbounded'/></s:sequence>
        <s:attribute name='refs' type='s:IDREFS'/></s:complexType></s:element>");
    check(
        &r,
        &["<r refs='one two'><id>one</id><id>two</id></r>"],
        &[
            "<r refs='one two'><id>one</id></r>",
            "<r><id>one</id><id> one </id></r>",
        ],
    );
}

#[test]
fn qualified_local_attributes_mixed_content_and_invalid_facets() {
    let mut r = SchemaRegistry::default();
    r.load_xsd(&format!("<s:schema xmlns:s='{XSD}' targetNamespace='urn:q' attributeFormDefault='qualified'><s:element name='r'><s:complexType mixed='true'><s:sequence><s:element name='a' type='s:token'/></s:sequence><s:attribute name='count' type='s:integer' use='required'/></s:complexType></s:element></s:schema>")).unwrap();
    check(
        &r,
        &["<q:r xmlns:q='urn:q' q:count='2'>abc<a/>def</q:r>"],
        &[
            "<q:r xmlns:q='urn:q' count='2'><a/></q:r>",
            "<q:r xmlns:q='urn:q' q:count='2'><q:a/></q:r>",
        ],
    );
    for facet in [
        "length value='-1'",
        "pattern value='['",
        "totalDigits value='0'",
        "whiteSpace value='strip'",
    ] {
        assert!(r.load_xsd(&format!("<s:schema xmlns:s='{XSD}'><s:simpleType name='Bad'><s:restriction base='s:string'><s:{facet}/></s:restriction></s:simpleType></s:schema>")).is_err());
    }
}

#[test]
fn lax_foreign_attributes_validate_known_names_without_fetching_imports() {
    let mut r = SchemaRegistry::default();
    r.load_xsd_for_namespace(&format!("<s:schema xmlns:s='{XSD}' targetNamespace='urn:other'><s:attribute name='count' type='s:int'/></s:schema>"),"urn:other").unwrap();
    r.load_xsd_for_namespace(&format!("<s:schema xmlns:s='{XSD}' targetNamespace='urn:root'>
        <s:import namespace='http://www.w3.org/XML/1998/namespace' schemaLocation='https://example.invalid/xml.xsd'/>
        <s:element name='r'><s:complexType><s:anyAttribute namespace='##other' processContents='lax'/></s:complexType></s:element>
        </s:schema>"),"urn:root").unwrap();
    check(
        &r,
        &["<r xmlns='urn:root' xmlns:o='urn:other' o:count='1' o:unknown='ok' xml:id='abc'/>"],
        &[
            "<r xmlns='urn:root' xmlns:o='urn:other' o:count='no'/>",
            "<r xmlns='urn:root' a='1'/>",
            "<r:r xmlns:r='urn:root' r:a='1'/>",
        ],
    );
    let xml = format!("<s:schema xmlns:s='{XSD}'><s:element name='x'/></s:schema>");
    assert!(r.load_xsd_for_namespace(&xml, "urn:wrong").is_err());
    assert!(r.element("", "x").is_none());
}

#[test]
fn restricted_groups_and_wildcard_processing() {
    let r = registry(
        r###"
    <s:complexType name="base"><s:sequence><s:any maxOccurs="unbounded" processContents="skip"/></s:sequence>
        <s:attribute name="required" use="required"/><s:anyAttribute processContents="skip"/></s:complexType>
    <s:complexType name="derived"><s:complexContent><s:restriction base="base">
        <s:group ref="items" maxOccurs="2"/><s:attributeGroup ref="attributes"/>
    </s:restriction></s:complexContent></s:complexType>
    <s:group name="items"><s:sequence><s:any namespace="##local"/></s:sequence></s:group>
    <s:attributeGroup name="attributes"><s:attributeGroup ref="extras"/></s:attributeGroup>
    <s:attributeGroup name="extras"><s:anyAttribute namespace="##local" processContents="lax"/></s:attributeGroup>
    <s:attribute name="n" type="s:int"/><s:element name="i" type="s:int"/>
    <s:element name="r" type="derived"/><s:element name="b" type="base"/>
    <s:element name="lax"><s:complexType><s:sequence><s:any processContents="lax"/></s:sequence>
    <s:anyAttribute/></s:complexType></s:element>"###,
    );
    check(
        &r,
        &[
            "<r required='' n='2' other=''><i>3</i><i>4</i></r>",
            "<b required=''><i>bad</i></b>",
            "<lax n='3'><unknown/></lax>",
        ],
        &[
            "<r><i>1</i></r>",
            "<r required=''><unknown/></r>",
            "<r required='' n='bad'><i>1</i></r>",
            "<r required=''><i>1</i><i>2</i><i>3</i></r>",
            "<lax><i>bad</i></lax>",
            "<lax unknown=''><i>1</i></lax>",
        ],
    );
}

#[test]
fn simple_content_restrictions_apply_facets_and_inherit_attributes() {
    let r=registry("<s:complexType name='label'><s:simpleContent><s:extension base='s:string'>
        <s:attribute name='lang' use='required'/></s:extension></s:simpleContent></s:complexType>
        <s:element name='t'><s:complexType><s:simpleContent><s:restriction base='label'>
        <s:minLength value='2'/><s:maxLength value='4'/></s:restriction></s:simpleContent></s:complexType></s:element>");
    check(
        &r,
        &["<t lang='de'>Buch</t>"],
        &[
            "<t lang='de'>B</t>",
            "<t lang='en'>books</t>",
            "<t>book</t>",
        ],
    );
}

#[test]
fn composite_keys_unique_and_forward_keyrefs_use_typed_values_and_defaults() {
    let r = registry(
        r#"
 <s:complexType name="row">
   <s:attribute name="tenant" type="s:token" default="main"/>
   <s:attribute name="code" type="s:int"/>
   <s:attribute name="alias" type="s:token"/>
 </s:complexType>
 <s:element name="r"><s:complexType><s:choice maxOccurs="unbounded">
   <s:element name="item" type="row"/><s:element name="ref" type="row"/>
 </s:choice></s:complexType>
 <s:keyref name="link" refer="id"><s:selector xpath=".//ref"/><s:field xpath="@tenant"/><s:field xpath="@code"/></s:keyref>
 <s:key name="id"><s:selector xpath="item"/><s:field xpath="@tenant"/><s:field xpath="@code"/></s:key>
 <s:unique name="alias"><s:selector xpath="item | ref"/><s:field xpath="@alias"/></s:unique>
 </s:element>"#,
    );
    check(
        &r,
        &[
            "<r><ref code='2'/><item code='02'/><item tenant='other' code='2'/></r>",
            "<r><ref/><item code='1'/></r>",
        ],
        &[
            "<r><item code='2'/><item code='02' tenant='main'/></r>",
            "<r><item/></r>",
            "<r><ref code='2'/><item code='3'/></r>",
            "<r><item code='2' alias='same'/><ref code='2' alias=' same '/></r>",
        ],
    );
}

#[test]
fn local_identity_constraints_are_scoped_and_namespaced() {
    let r = registry(
        r#"<s:element name="r"><s:complexType><s:sequence>
 <s:element name="group" maxOccurs="unbounded"><s:complexType><s:sequence>
 <s:element name="n" type="s:int" maxOccurs="unbounded"/></s:sequence></s:complexType>
 <s:key name="numbers"><s:selector xpath="./n"/><s:field xpath="."/></s:key>
 </s:element></s:sequence></s:complexType></s:element>"#,
    );
    check(
        &r,
        &["<r><group><n>1</n></group><group><n>1</n></group></r>"],
        &["<r><group><n>1</n><n>01</n></group></r>"],
    );
}

#[test]
fn block_abstract_and_prohibited_attributes_are_enforced() {
    let r=registry("<s:complexType name='Base' abstract='true'><s:attribute name='a' type='s:string'/></s:complexType>
 <s:complexType name='Ext'><s:complexContent><s:extension base='Base'/></s:complexContent></s:complexType>
 <s:complexType name='Sub'><s:complexContent><s:restriction base='Base'><s:attribute name='a' use='prohibited'/></s:restriction></s:complexContent></s:complexType>
 <s:element name='r' type='Base' block='extension'/><s:element name='abs' type='Ext' abstract='true'/>");
    check(
        &r,
        &["<r xmlns:i='http://www.w3.org/2001/XMLSchema-instance' i:type='Sub'/>"],
        &[
            "<r/>",
            "<abs/>",
            "<r xmlns:i='http://www.w3.org/2001/XMLSchema-instance' i:type='Ext'/>",
            "<r xmlns:i='http://www.w3.org/2001/XMLSchema-instance' i:type='Sub' a='x'/>",
        ],
    );
}

#[test]
fn inline_simple_content_and_fixed_facets_follow_the_base_chain() {
    let r=registry("<s:complexType name='Base'><s:simpleContent><s:extension base='s:integer'/></s:simpleContent></s:complexType>
        <s:complexType name='Small'><s:simpleContent><s:restriction base='Base'>
        <s:simpleType><s:restriction base='s:positiveInteger'><s:maxInclusive value='5'/></s:restriction></s:simpleType>
        <s:minInclusive value='2'/></s:restriction></s:simpleContent></s:complexType>
        <s:element name='n' type='Small'/>");
    check(&r, &["<n>2</n>", "<n>5</n>"], &["<n>1</n>", "<n>6</n>"]);
    let mut registry = SchemaRegistry::default();
    assert!(registry.load_xsd(&format!("<s:schema xmlns:s='{XSD}'>
        <s:simpleType name='A'><s:restriction base='s:string'><s:maxLength value='4' fixed='true'/></s:restriction></s:simpleType>
        <s:simpleType name='B'><s:restriction base='A'><s:maxLength value='2'/></s:restriction></s:simpleType>
        </s:schema>")).is_err());
}
