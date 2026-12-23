use yax_db::{
    Document,
    query::{DynamicContext, ErrorCode::*, Item, Language, Query, StaticContext},
};

fn check(source: &str, expected: &[&str]) {
    let q = Query::xquery(source).unwrap_or_else(|e| panic!("{source}: {e}"));
    let ctx = DynamicContext::default();
    let result = q.evaluate(&ctx).unwrap_or_else(|e| panic!("{source}: {e}"));
    assert_eq!(
        result.iter().map(Item::string_value).collect::<Vec<_>>(),
        expected,
        "{source}"
    );
}

#[test]
fn direct_elements_support_templates_and_escaping() {
    check(
        r#"xquery version "3.1"; let $id := 7, $title := 'A &amp; B &lt;x&gt;'
        return serialize(<book id="b-{$id}" tags='{("a","b")}'>{{{$title}}}</book>)"#,
        &[r#"<book id="b-7" tags="a b">{A &amp; B &lt;x&gt;}</book>"#],
    );
    check(
        r#"let $e:=<e a="a""b&#xA;{{}}"> {1,2}{3,4}<![CDATA[<a>&]]>&#32;</e>
        return ($e/@a,string($e),count($e/text()))"#,
        &["a\"b\n{}", "1 23 4<a>& ", "1"],
    );
    check(
        "serialize(<outer>  <a/>  <b>{()}</b>  </outer>)",
        &["<outer><a/><b/></outer>"],
    );
}

#[test]
fn lexical_modes_nest_without_confusing_operators() {
    check(
        r#"serialize(<x>{for $i in 1 to 3 return if ($i < 3) then <v n="{$i}">{map{'x':$i}?x}</v> else ()}</x>)"#,
        &[r#"<x><v n="1">1</v><v n="2">2</v></x>"#],
    );
    check(
        r#"string(<x a="{'}'}">{(: } :) function($x){<v>{$x}</v>}('{')}</x>)"#,
        &["{"],
    );
    check(
        "1<2, 2>1, <n>1</n> < 2, <a/> instance of element(a)",
        &["true", "true", "true", "true"],
    );
    assert!(Query::xpath("<a/>").is_err());
    assert!(Query::xpath("1 < 2").is_ok());
}

#[test]
fn local_namespaces_apply_to_the_entire_start_tag_and_body() {
    check(
        r#"let $r:=<p:r p:a="{namespace-uri-from-QName(xs:QName('p:x'))}" xmlns:p="urn:p" xmlns="urn:d">
        <c a="v"/>{<p:n/>}<p:n xmlns:p="urn:q"/><n xmlns=""/></p:r>
        return (namespace-uri($r),string($r/@Q{urn:p}a),namespace-uri($r/*[1]),namespace-uri($r/*[1]/@a),
        namespace-uri($r/*[2]),namespace-uri($r/*[3]),namespace-uri($r/*[4]))"#,
        &["urn:p", "urn:p", "urn:d", "", "urn:p", "urn:q", ""],
    );
    assert_eq!(
        Query::xquery("(<p:x xmlns:p='urn:p'/>, <p:y/>)")
            .unwrap_err()
            .code,
        XPST0081
    );
    let mut sc = StaticContext::default();
    sc.namespace("b", "urn:b");
    let q = sc
        .compile(Language::XQuery, "namespace-uri(<b:item/>)")
        .unwrap();
    assert_eq!(
        q.evaluate(&DynamicContext::default()).unwrap()[0].string_value(),
        "urn:b"
    );
}

#[test]
fn constructed_nodes_are_detached_and_copies_have_fresh_identity() {
    check(
        "let $n := <root><a>1</a></root> return
        (empty($n/..), root($n/a) is $n, $n/a/.. is $n, $n is <root/>, count($n/ancestor::node()))",
        &["true", "true", "true", "false", "0"],
    );
    let doc = Document::from_xml("<r xmlns:p='urn:p' id='42'><p:v>text</p:v></r>").unwrap();
    let q=Query::xquery("let $n := <out>{/r/@id, /r/*}</out> return ($n,$n/* is /r/*,$n/@id is /r/@id, <copy>{.}</copy>/r/@id)").unwrap();
    let items = q.evaluate(&DynamicContext::document(&doc)).unwrap();
    let Item::Node(n) = &items[0] else { panic!() };
    assert!(n.reference().is_none());
    let mut xml = vec![];
    n.write_xml(&mut xml).unwrap();
    let copied = Document::from_xml(std::str::from_utf8(&xml).unwrap()).unwrap();
    assert_eq!(
        copied.query_typed("namespace-uri(/out/*)").unwrap()[0].string_value(),
        "urn:p"
    );
    assert_eq!(
        items[1..]
            .iter()
            .map(Item::string_value)
            .collect::<Vec<_>>(),
        ["false", "false", "42"]
    );
}

#[test]
fn comments_instructions_and_lazy_expressions() {
    check(
        "let $n := <a><!--note--><?run ok?>{[1,2],3}</a> return ($n/comment(),$n/processing-instruction(),string($n))",
        &["note", "ok", "1 2 3"],
    );
    check(
        "serialize(<!--note-->),serialize(<?run ok?>)",
        &["<!--note-->", "<?run ok?>"],
    );
    check(
        "let $f := function($i){<n>{$i}</n>} return head(for $i in 1 to 100000000 return $f($i))",
        &["1"],
    );
}

#[test]
fn errors_are_located_and_phase_specific() {
    for (s, code) in [
        ("<a></b>", XQST0118),
        ("<a p:x='1'/>", XPST0081),
        ("<a a='1' a='2'/>", XQST0040),
        ("<a xmlns:x='u' xmlns:y='u' x:z='' y:z=''/>", XQST0040),
        ("<a xmlns:p='u' xmlns:p='v'/>", XQST0071),
        ("<a xmlns:p='{1}'/>", XQST0022),
        ("<a xmlns:xml='wrong'/>", XQST0070),
        ("<a>bad}</a>", XPST0003),
        ("<a>{1</a>", XPST0003),
        ("<a>", XPST0003),
        ("<a><!--bad--text--></a>", XPST0003),
        ("<a>{map{}}</a>", XQTY0105),
        ("<a>{1,<b x='1'/>/@x}</a>", XQTY0024),
        ("<a x='2'>{<b x='1'/>/@x}</a>", XQDY0025),
        ("<a>{$missing}</a>", XPST0008),
    ] {
        let e = Query::xquery(s)
            .and_then(|q| q.evaluate(&DynamicContext::default()))
            .unwrap_err();
        assert_eq!(e.code, code, "{s}: {e}");
    }
    let e = Query::xquery("<x>\n{1 idiv 0}</x>")
        .unwrap()
        .evaluate(&DynamicContext::default())
        .unwrap_err();
    assert_eq!((e.code, e.line), (FOAR0001, 2));
}

#[test]
fn boundary_space_respects_prolog_and_literal_content() {
    check("string(<e> <![CDATA[]]> </e>)", &["  "]);
    check("string(<e> <![CDATA[ ]]> {'abc'}</e>)", &["   abc"]);
    check(
        "declare boundary-space preserve; string(<e> {<b>  </b>} </e>)",
        &["    "],
    );
    check(
        "declare boundary-space strip; string(<e> <b/> &#32; <c/> </e>)",
        &["   "],
    );
    for (source, code) in [
        ("<elem>&#x0;</elem>", XQST0090),
        (
            "declare boundary-space strip; declare boundary-space preserve; <e/>",
            XQST0068,
        ),
    ] {
        assert_eq!(Query::xquery(source).unwrap_err().code, code);
    }
}
