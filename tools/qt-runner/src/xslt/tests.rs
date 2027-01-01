use super::*;

fn verify(assertion: &str, response: Value) -> Check<()> {
    let case = catalog::parse(&format!(
        "<test-case><result>{assertion}</result></test-case>"
    ))
    .unwrap();
    let set = execute::Set {
        catalog: &case,
        set: &case,
        root: Path::new("."),
        dir: Path::new("."),
        filename: "test.xml",
        lang: Language::XPath,
        scan: false,
        updates: false,
    };
    results::verify(&set, &case, case.child("result").unwrap(), &response)
}

#[test]
fn principal_and_secondary_results() {
    let expected = r#"<all-of>
      <assert>/out = 'ok' and $result/out = 'ok'</assert>
      <assert-xml><![CDATA[<out>ok</out>]]></assert-xml>
      <assert-result-document uri="extra.xml"><assert>/extra</assert></assert-result-document>
      <assert-message><assert>contains(., 'hello')</assert></assert-message>
    </all-of>"#;
    let mut value = json!({"xml":"<out>ok</out>", "documents":{"extra.xml":{"xml":"<extra/>"}},
        "messages":[{"string":"hello"}]});
    verify(expected, value.clone()).unwrap();
    value["documents"] = json!({});
    assert_eq!(verify(expected, value).unwrap_err().0, "FAIL");
}

#[test]
fn distinguish_errors_and_invalid_responses() {
    let assertion =
        r#"<any-of><error code="XTTE0510"/><assert-serialization-error code="SERE0023"/></any-of>"#;
    verify(assertion, json!({"error":"XTTE0510"})).unwrap();
    verify(assertion, json!({"serialization_error":"SERE0023"})).unwrap();
    for bad in [
        json!({}),
        json!({"error":"XTTE0511"}),
        json!({"error":"XTTE0510","empty":true}),
        json!({"error":"XTTE0510","messages":[{}]}),
    ] {
        assert_eq!(verify(assertion, bad).unwrap_err().0, "FAIL");
    }
    assert_eq!(
        verify(assertion, json!({"unsupported":"packages"}))
            .unwrap_err()
            .0,
        "UNSUPPORTED"
    );
}

#[test]
fn inherited_features_and_spec_exclusions() {
    let set =
        catalog::parse(r#"<test-set><dependencies><feature value="a"/></dependencies></test-set>"#)
            .unwrap();
    let case = catalog::parse(r#"<test-case><dependencies><feature value="b" satisfied="false"/></dependencies></test-case>"#).unwrap();
    let excluded = catalog::parse(
        r#"<test-case><dependencies><spec value="XSLT40+"/></dependencies></test-case>"#,
    )
    .unwrap();
    let mut opt = Options::default();
    assert_eq!(eligible(&set, &excluded, &opt).unwrap_err().0, "NA");
    assert_eq!(eligible(&set, &case, &opt).unwrap_err().0, "SKIP");
    opt.features.insert("a".into());
    eligible(&set, &case, &opt).unwrap();
    opt.features.insert("b".into());
    assert_eq!(eligible(&set, &case, &opt).unwrap_err().0, "SKIP");
}

fn transform(style: &str, source: &str, entry: &str, expected: &str) -> Check<()> {
    let tree=catalog::parse(&format!(r#"<test-set name="fixture" xmlns:m="urn:mode">
      <environment name="env">{source}</environment>
      <test-case name="native"><environment ref="env"/>
        <test><stylesheet><content><![CDATA[<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform" xmlns:t="urn:mode">{style}</xsl:stylesheet>]]></content></stylesheet>
        {entry}</test><result>{expected}</result>
      </test-case></test-set>"#)).unwrap();
    let set = execute::Set {
        catalog: &tree,
        set: &tree,
        root: Path::new("."),
        dir: Path::new("."),
        filename: "test.xml",
        lang: Language::XPath,
        scan: true,
        updates: false,
    };
    run(
        &set,
        tree.child("test-case").unwrap(),
        &Options {
            native: true,
            ..Default::default()
        },
        &mut BTreeMap::new(),
    )
}

#[test]
fn native_mode_selection_and_document_fragments() {
    transform(r#"<xsl:output omit-xml-declaration="yes"/><xsl:template match="a" mode="t:items"><b/><c/></xsl:template>"#,
        r#"<source role="."><content><![CDATA[<r><a/></r>]]></content></source>"#,
        r#"<initial-mode name="m:items" select="/r/a"/>"#,
        r#"<all-of><assert>count($result/*) = 2</assert><assert-serialization>&lt;b xmlns:t="urn:mode"/&gt;&lt;c xmlns:t="urn:mode"/&gt;</assert-serialization></all-of>"#).unwrap();
}
#[test]
fn native_absent_focus_and_named_entry() {
    transform(
        r#"<xsl:template name="xsl:initial-template">hello</xsl:template>"#,
        "",
        "",
        "<assert>string(.) = 'hello'</assert>",
    )
    .unwrap();
    transform(
        r#"<xsl:template name="t:read"><xsl:value-of select="."/></xsl:template>"#,
        "",
        r#"<initial-template name="m:read"/>"#,
        r#"<error code="XPDY0002"/>"#,
    )
    .unwrap();
}
#[test]
fn native_accumulator_uses_initial_match_selection() {
    transform(
        r##"<xsl:mode use-accumulators="#all"/>
            <xsl:accumulator name="count" initial-value="0">
              <xsl:accumulator-rule match="*" select="$value + 1"/>
            </xsl:accumulator>
            <xsl:template match="/" name="xsl:initial-template">
              <out><xsl:value-of select="accumulator-after('count')"/></out>
            </xsl:template>"##,
        r#"<source role="."><content>&lt;r&gt;&lt;a/&gt;&lt;/r&gt;</content></source>"#,
        "",
        "<assert-xml>&lt;out&gt;2&lt;/out&gt;</assert-xml>",
    )
    .unwrap();
}

#[test]
fn native_only_expected_processor_errors_pass() {
    let expected = r#"<error code="*"/>"#;
    transform(
        r#"<xsl:template match="a/"/>"#,
        "",
        "",
        r#"<error code="XTSE0340"/>"#,
    )
    .unwrap();
    transform(
        "<xsl:import href='other.xsl'/>",
        "",
        "",
        r#"<error code="XTSE0165"/>"#,
    )
    .unwrap();
    assert_eq!(
        transform(
            "<xsl:template match='/' as='item()*'/>",
            "",
            "",
            expected,
        )
        .unwrap_err()
        .0,
        "UNSUPPORTED"
    );
    assert_eq!(
        transform(
            "",
            r#"<source role="."><content>bad XML</content></source>"#,
            "",
            expected
        )
        .unwrap_err()
        .0,
        "SKIP"
    );
    assert_eq!(
        transform(
            "",
            "",
            r#"<initial-template name="missing"/>"#,
            r#"<error code="XTDE0045"/>"#
        )
        .unwrap_err()
        .0,
        "FAIL"
    );
}

#[test]
fn native_global_and_initial_parameters_are_distinct() {
    transform(r#"<xsl:param name="t:label" required="yes"/>
        <xsl:template name="main">
          <xsl:param name="n" as="xs:integer"/><xsl:param name="prefix" tunnel="yes"/>
          <out><xsl:value-of select="($prefix,$t:label,$n)"/></out>
        </xsl:template>"#,
        r#"<param name="m:label" select="'supplied'"/>"#,
        r#"<initial-template name="main"><param name="n" select="6 * 7"/><param tunnel="yes" name="prefix" select="'initial'"/></initial-template>"#,
        "<assert>/out = 'initial supplied 42'</assert>").unwrap();
}

#[test]
fn static_catalog_parameter_is_bound_before_compilation() {
    transform(r#"<xsl:param name="token" static="yes" required="yes"/>
        <xsl:variable name="copy" static="yes" select="$token * 2"/>
        <xsl:template name="xsl:initial-template"><out><xsl:value-of select="$copy"/></out></xsl:template>"#,
        r#"<param name="token" select="21" static="yes"/>"#,"","<assert>/out = 42</assert>").unwrap();
}

#[test]
fn xslt_string_value_uses_catalog_whitespace_default() {
    let value = json!({"string":"  a\n b  "});
    verify(
        "<assert-string-value>a b</assert-string-value>",
        value.clone(),
    )
    .unwrap();
    assert_eq!(
        verify(
            r#"<assert-string-value normalize-space="false">a b</assert-string-value>"#,
            value
        )
        .unwrap_err()
        .0,
        "FAIL"
    );
}

#[test]
fn native_message_assertions_inspect_xml_even_after_termination() {
    let style = r#"<xsl:template name="xsl:initial-template">
        <xsl:message>before</xsl:message>
        <xsl:message terminate="yes" error-code="t:halt"><reason>stop</reason></xsl:message>
    </xsl:template>"#;
    transform(
        style,
        "",
        "",
        r#"<all-of xmlns:m="urn:mode">
        <error code="m:halt"/>
        <assert-message><assert-string-value>before</assert-string-value></assert-message>
        <assert-message><assert>/reason='stop'</assert></assert-message>
    </all-of>"#,
    )
    .unwrap();
    assert_eq!(
        transform(
            style,
            "",
            "",
            r#"<assert-message><assert>exists(/missing)</assert></assert-message>"#
        )
        .unwrap_err()
        .0,
        "FAIL"
    );
}
