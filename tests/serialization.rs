use yax_db::query::{DynamicContext, ErrorCode::*, Language, Query, StaticContext};

fn output(source: &str) -> String {
    Query::xquery(source)
        .unwrap()
        .evaluate_serialized(&DynamicContext::default())
        .unwrap()
}

#[test]
fn adaptive_sequences_preserve_type_names_and_nested_boundaries() {
    let expression = r#"(xs:float('INF'), 1e0, xs:QName('xs:int'), attribute test {'a&amp;b'}, [(),(1,2),map{'s':'a"b'},true(),fn:count#1,function(){()}])"#;
    let actual = output(&format!(
        "declare option output:method 'adaptive';declare option output:item-separator '|';{expression}"
    ));
    assert_eq!(
        actual,
        r#"xs:float("INF")|1.0e0|Q{http://www.w3.org/2001/XMLSchema}int|test="a&amp;b"|[(),(1,2),map{"s":"a""b"},true(),fn:count#1,(anonymous-function)#0]"#
    );
    assert_eq!(
        actual,
        output(&format!(
            "declare option output:method 'text';serialize({expression},map{{'method':'adaptive','item-separator':'|'}})"
        ))
    );
}

#[test]
fn output_names_are_expanded_and_errors_stay_in_their_phase() {
    let alias = "declare namespace o='http://www.w3.org/2010/xslt-xquery-serialization';";
    assert_eq!(
        Query::xquery(&format!(
            "{alias} declare option o:indent 'yes'; declare option output:indent 'no'; 1"
        ))
        .unwrap_err()
        .code,
        XQST0110
    );
    assert_eq!(
        Query::xquery("declare option output:unknown 'yes'; 1")
            .unwrap_err()
            .code,
        XQST0109
    );
    for (options, code) in [
        ("declare option output:indent 'maybe';", SEPM0016),
        ("declare option output:standalone 'yes';", SEPM0004),
        ("declare option output:method 'json';", SERE0023),
    ] {
        let q = Query::xquery(&format!("{options} (1,2)")).unwrap();
        let ctx = DynamicContext::default();
        let values = q.evaluate(&ctx).unwrap();
        assert_eq!(values.len(), 2);
        assert_eq!(q.serialize_result(&values, &ctx).unwrap_err().code, code);
    }
}

#[test]
fn parameter_document_resolves_relative_to_module_and_allows_overrides() {
    let mut sc = StaticContext::default();
    sc.set_base_uri("https://example.org/q/main.xq").unwrap();
    let q=sc.compile(Language::XQuery,"declare option output:parameter-document 'params.xml';declare option output:item-separator ' / ';(1,2)").unwrap();
    let mut ctx = DynamicContext::default();
    assert_eq!(q.evaluate_serialized(&ctx).unwrap_err().code, XQST0119);
    ctx.bind_text("https://example.org/q/params.xml",r#"<serialization-parameters xmlns="http://www.w3.org/2010/xslt-xquery-serialization"><method value="text"/><item-separator value="!"/></serialization-parameters>"#);
    assert_eq!(q.evaluate_serialized(&ctx).unwrap(), "1 / 2");
}

#[test]
fn html_and_xhtml_apply_version_and_namespace_rules() {
    let html = output(
        r#"declare option output:method 'html';declare option output:html-version '5.0';
    <html><head><meta charset="old"/></head><body><input checked="checked"/><script>1 &lt; 2 &amp;&amp; 2</script><br/></body></html>"#,
    );
    assert_eq!(
        html,
        "<!DOCTYPE html>\n<html><head><meta http-equiv=\"Content-Type\" content=\"text/html; charset=UTF-8\"></head><body><input checked><script>1 < 2 && 2</script><br></body></html>"
    );
    assert_eq!(
        output(
            r#"declare option output:method 'xhtml';declare option output:html-version '4';
    <r><br/><br xmlns="http://www.w3.org/1999/xhtml"/></r>"#
        ),
        r#"<r><br></br><br xmlns="http://www.w3.org/1999/xhtml" /></r>"#
    );
}

#[test]
fn html_rejects_unrepresentable_content_and_emits_one_doctype() {
    for (source, code) in [
        ("<p>&#127;</p>", SERE0014),
        ("processing-instruction test {'a>b'}", SERE0015),
    ] {
        let q = Query::xquery(&format!("declare option output:method 'html';{source}")).unwrap();
        assert_eq!(
            q.evaluate_serialized(&DynamicContext::default())
                .unwrap_err()
                .code,
            code
        );
    }
    let result = output(
        "declare option output:method 'html';declare option output:version '5.0';(<html/>,<html/>)",
    );
    assert_eq!(result.matches("<!DOCTYPE").count(), 1);
}
