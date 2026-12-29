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
