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

#[test]
fn computed_nodes_mix_with_direct_xml_and_preserve_scope() {
    check(
        r#"let $title := "A &amp; B" return serialize(element book {
        attribute id { 1, 2 }, element title { $title },
        comment { "note" }, processing-instruction { "go" } { "  yes" }
    })"#,
        &[r#"<book id="1 2"><title>A &amp; B</title><!--note--><?go yes?></book>"#],
    );
    check(
        r#"let $make := function($tag) {element {$tag} {text {"ok"}}}
        return serialize(<r>{for $n in ("a","b") return $make($n)}</r>)"#,
        &["<r><a>ok</a><b>ok</b></r>"],
    );
    check(
        "empty(text {()}), count(text {''}), string(element x {1,2,text {'!'},3,4})",
        &["true", "1", "1 2!3 4"],
    );
    assert!(Query::xpath("element book {'title'}").is_err());
}

#[test]
fn computed_names_resolve_prefixes_and_uri_qualified_names() {
    check(
        r#"let $r := <r xmlns:p="urn:p" xmlns="urn:d">{element p:x {
        attribute {"p:id"} { 4 }, element book { }
    }}</r> return (namespace-uri($r/*), namespace-uri($r/*/@*), namespace-uri($r/*/*))"#,
        &["urn:p", "urn:p", "urn:d"],
    );
    check(
        r#"namespace-uri(element Q{z&#x20;z}x {}),namespace-uri(attribute {" Q{ a  b }x "} {}),
        name(element {QName("urn:n", "p:item")} {}),name(attribute {QName("http://www.w3.org/XML/1998/namespace","space")} {})"#,
        &["z z", "a b", "p:item", "xml:space"],
    );
}

#[test]
fn computed_document_and_attribute_have_distinct_root_behavior() {
    check(
        r#"let $a := attribute id {42}, $doc := document { element r { $a }, <b/> }
       return (empty($a/..),root($a) is $a, empty($a/ancestor::node()),
               count($doc/*),$doc/r/.. is $doc,root($doc/r/@id) is $doc,
               $doc/r/@id is $a, $doc/r/@id)"#,
        &["true", "true", "true", "2", "true", "true", "false", "42"],
    );
    check(
        "serialize(document {text {'a'},document {<e/>},'b'})",
        &["a<e/>b"],
    );
}

#[test]
fn computed_constructors_report_standard_errors() {
    for (s, code) in [
        ("element {42} {}", XPTY0004),
        ("element {('a','b')} {}", XPTY0004),
        ("element p:x {}", XPST0081),
        ("element {'p:x'} {}", XQDY0074),
        ("attribute xmlns {}", XQDY0044),
        ("comment {'bad--comment'}", XQDY0072),
        ("processing-instruction xml {}", XQDY0064),
        ("processing-instruction {'a:b'} {}", XQDY0041),
        ("processing-instruction go {'?>'}", XQDY0026),
        ("document {attribute x {}}", XPTY0004),
        ("element e {1,attribute x {}}", XQTY0024),
        ("element e {attribute a {},attribute a {}}", XQDY0025),
    ] {
        let err = Query::xquery(s)
            .and_then(|q| q.evaluate(&DynamicContext::default()))
            .unwrap_err();
        assert_eq!(err.code, code, "{s}: {err}");
    }
}

#[test]
fn namespace_nodes_have_identity_and_string_typed_values() {
    check(
        r#"let $n := namespace p {"urn:p"}, $d := namespace {()} {"urn:d"}
        return ($n instance of namespace-node(), $n instance of node(),
                $n is $n, $n is namespace p {"urn:p"}, root($n) is $n,
                empty($n/..), empty($n/node()), count($n/self::namespace-node()),
                name($n), local-name($n), namespace-uri($n), string($n), data($n) instance of xs:string,
                empty(node-name($d)), name($d), string($d),
                deep-equal($n,namespace p {"urn:p"}), deep-equal($n,namespace q {"urn:p"}))"#,
        &[
            "true", "true", "true", "false", "true", "true", "true", "1", "p", "p", "", "urn:p",
            "true", "true", "", "urn:d", "true", "false",
        ],
    );
    assert!(Query::xpath("namespace p {'urn:p'}").is_err());
}

#[test]
fn namespace_bindings_are_dynamic_and_survive_copy() {
    check(
        r#"declare namespace b = "urn:b";
        declare variable $prefix := <prefix>p</prefix>;
        declare variable $binding as namespace-node() := namespace {$prefix} {"urn:p"};
        let $e := element b:book { $binding, attribute id {7}, $binding, namespace {""} {"urn:d"}, <leaf/> }
        return let $copy := <outer>{$e}</outer>
        return (namespace-uri-for-prefix("p",$copy/*),namespace-uri-for-prefix("",$copy/*),
            namespace-uri($copy/*/*), name(element {resolve-QName("p:title",$e)} {}),count($e/@*))"#,
        &["urn:p", "urn:d", "", "p:title", "1"],
    );
    check(
        r#"serialize(<e>{namespace p {"urn:p"}, namespace p {"urn:p"}}</e>)"#,
        &[r#"<e xmlns:p="urn:p"/>"#],
    );
    check(
        r#"declare default element namespace "urn:books"; namespace-uri(element book {})"#,
        &["urn:books"],
    );
}

#[test]
fn explicit_namespace_bindings_preserve_expanded_names() {
    check(
        r#"let $e := element {QName("urn:old","p:book")} {
        attribute {QName("urn:old","p:id")} {7}, namespace p {"urn:new"} }
        return (namespace-uri($e),namespace-uri($e/@*),namespace-uri-for-prefix("p",$e),
            name($e) != "p:book", name($e/@*) != "p:id", exists(parse-xml(serialize($e))/*/@Q{urn:old}id))"#,
        &["urn:old", "urn:old", "urn:new", "true", "true", "true"],
    );
}

#[test]
fn namespace_errors_and_scope() {
    for (s, code) in [
        ("namespace {'x:y'} {'u'}", XQDY0074),
        ("namespace {1} {'u'}", XPTY0004),
        ("namespace {('a','b')} {'u'}", XPTY0004),
        ("namespace xmlns {'u'}", XQDY0101),
        ("namespace xml {'u'}", XQDY0101),
        ("namespace p {()}", XQDY0101),
        ("<e>{namespace p {'one'},namespace p {'two'}}</e>", XQDY0102),
        ("<e xmlns:p='one'>{namespace p {'two'}}</e>", XQDY0102),
        ("element e {namespace {''} {'u'}}", XQDY0102),
        ("<e>{1,namespace p {'u'}}</e>", XQTY0024),
        ("document {namespace p {'u'}}", XPTY0004),
        ("serialize(namespace p {'u'})", SENR0001),
        ("<e>{namespace p {'u'}, element p:child {}}</e>", XPST0081),
        (
            "declare namespace p='u'; declare namespace p='v'; <e/>",
            XQST0033,
        ),
        (
            "declare variable $p := 1; declare variable $p := 2; $p",
            XQST0049,
        ),
        (
            "declare variable $p as namespace-node() := 'u'; $p",
            XPTY0004,
        ),
    ] {
        let err = Query::xquery(s)
            .and_then(|q| q.evaluate(&DynamicContext::default()))
            .unwrap_err();
        assert_eq!(err.code, code, "{s}: {err}");
    }
}

#[test]
fn copy_namespace_modes_control_lookup_and_detached_serialization() {
    for (mode, source, parent) in [
        ("preserve, inherit", true, true),
        ("preserve, no-inherit", true, false),
        ("no-preserve, inherit", false, true),
        ("no-preserve, no-inherit", false, false),
    ] {
        let query = format!(
            r#"declare copy-namespaces {mode};
            let $old := <old xmlns:s="urn:source"><inner xmlns:i="urn:inner"/></old>,
                $new := <new xmlns:p="urn:parent">{{$old}}</new>,
                $child := $new/old/inner
            return (exists(namespace-uri-for-prefix('s',$child)),
                    exists(namespace-uri-for-prefix('i',$child)),
                    exists(namespace-uri-for-prefix('p',$child)),
                    exists(namespace-uri-for-prefix('s',$old/inner)),
                    $child/.. is $new/old, serialize($child))"#
        );
        let values = Query::xquery(&query)
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap();
        let xml = values[5].string_value();
        assert_eq!(
            values[..5]
                .iter()
                .map(Item::string_value)
                .collect::<Vec<_>>(),
            [source, source, parent, true, true].map(|b| b.to_string()),
            "{mode}"
        );
        for (prefix, expected) in [("s", source), ("i", source), ("p", parent)] {
            assert_eq!(
                xml.contains(&format!("xmlns:{prefix}=")),
                expected,
                "{mode}: {xml}"
            );
        }
    }
}

#[test]
fn namespace_copy_keeps_required_names_and_literal_declarations() {
    let doc=Document::from_xml(r#"<r xmlns:q="urn:elem" xmlns:a="urn:attr" xmlns:unused="urn:unused"><q:book a:id="7"><page/></q:book></r>"#).unwrap();
    let query=Query::xquery(r#"declare copy-namespaces no-preserve, no-inherit;
        let $tree := <outer xmlns="urn:parent" xmlns:x="urn:x">{/*/*}</outer>,
            $book := $tree/*
        return (namespace-uri-for-prefix('q',$book),namespace-uri-for-prefix('a',$book),
                empty(namespace-uri-for-prefix('unused',$book)),empty(namespace-uri-for-prefix('x',$book)),
                empty(namespace-uri-for-prefix('',$book)),serialize($tree))"#).unwrap();
    let items = query.evaluate(&DynamicContext::document(&doc)).unwrap();
    assert_eq!(
        items[..5]
            .iter()
            .map(Item::string_value)
            .collect::<Vec<_>>(),
        ["urn:elem", "urn:attr", "true", "true", "true"]
    );
    let xml = items[5].string_value();
    assert!(!xml.contains("urn:unused"));
    assert!(xml.contains(r#"xmlns="""#), "{xml}");
    let roundtrip = Document::from_xml(&xml).unwrap();
    assert_eq!(
        roundtrip
            .query_typed("/*/Q{urn:elem}book/@Q{urn:attr}id")
            .unwrap()[0]
            .string_value(),
        "7"
    );
    check(
        r#"declare copy-namespaces no-preserve, inherit;
        serialize(<doc><a>{<b xmlns:p="urn:p"/>}</a><a><b xmlns:p="urn:p"/></a></doc>)"#,
        &[r#"<doc><a><b/></a><a><b xmlns:p="urn:p"/></a></doc>"#],
    );
}

#[test]
fn copy_namespaces_respects_shadowing_and_static_context() {
    check(
        r#"declare namespace s="urn:static";
        declare copy-namespaces preserve, no-inherit;
        declare boundary-space strip;
        let $x := <s:root xmlns:p="urn:parent">{<child xmlns:p="urn:child"/>}</s:root>
        return (namespace-uri($x),namespace-uri-for-prefix("p",$x/*),empty(namespace-uri-for-prefix("s",$x/*)))"#,
        &["urn:static", "urn:child", "true"],
    );
    check(
        r#"declare copy-namespaces no-preserve, inherit;
        let $x := <root xmlns:p="urn:new">{<a xmlns:p="urn:old"/>}</root>
        return namespace-uri-for-prefix("p",$x/a)"#,
        &["urn:new"],
    );
    check(
        r#"let $x := <root xmlns:p="urn:new">{<a xmlns:s="urn:old"/>}</root>
        return (namespace-uri-for-prefix("p",$x/a),namespace-uri-for-prefix("s",$x/a))"#,
        &["urn:new", "urn:old"],
    );
}

#[test]
fn copy_namespace_prolog_errors_are_static() {
    for mode in [
        "inherit, preserve",
        "preserve no-inherit",
        "preserve, other",
        "no-preserve,",
    ] {
        let source = format!("declare copy-namespaces {mode}; <e/>");
        assert_eq!(Query::xquery(&source).unwrap_err().code, XPST0003);
    }
    assert_eq!(Query::xquery("declare copy-namespaces preserve, inherit; declare namespace p='u'; declare copy-namespaces no-preserve, inherit; 1").unwrap_err().code,XQST0055);
    assert!(Query::xpath("declare copy-namespaces preserve, inherit; 1").is_err());
}

#[test]
fn base_uri_depends_on_node_parentage_and_the_creating_context() {
    check(
        r#"declare base-uri "https://example.org/a/query.xq";
        let $e := <r xml:base="../b/"><s xml:base="c/" a="v">text<!--c--><?p v?></s></r>
        return (empty((attribute a {"v"}, text {"t"}, <!--c-->, <?p v?>, namespace p {"urn:p"})/base-uri()),
                base-uri($e), ($e/s/@a, $e/s/node())/base-uri(), static-base-uri())"#,
        &[
            "true",
            "https://example.org/b/",
            "https://example.org/b/c/",
            "https://example.org/b/c/",
            "https://example.org/b/c/",
            "https://example.org/b/c/",
            "https://example.org/a/query.xq",
        ],
    );
    check(
        r#"let $e := <e xml:base="bad uri"><f xml:base="https://example.org/ok"/></e>
           return (empty(base-uri($e)),base-uri($e/f))"#,
        &["true", "https://example.org/ok"],
    );
    let mut sc = StaticContext::default();
    sc.set_base_uri("https://example.org/app/main.xq").unwrap();
    let q = sc
        .compile(
            Language::XQuery,
            "declare base-uri '../lib/'; base-uri(<e/>)",
        )
        .unwrap();
    assert_eq!(
        q.evaluate(&DynamicContext::default()).unwrap()[0].string_value(),
        "https://example.org/lib/"
    );
    assert_eq!(
        Query::xquery("declare base-uri 'bad uri'; 1")
            .unwrap_err()
            .code,
        XQST0046
    );
    assert_eq!(
        Query::xquery("declare base-uri 'relative'; 1")
            .unwrap_err()
            .code,
        XPST0001
    );
}

#[test]
fn direct_children_inherit_declarations_and_resolve_their_own_names() {
    check(
        r#"declare namespace a='urn:a'; declare namespace b='urn:b';
        let $r := <a:r xmlns:q="urn:q" b:id="1"><a:x/><x/><q:x/></a:r>
        return (namespace-uri-for-prefix('b',$r), empty(namespace-uri-for-prefix('b',$r/a:x)),
                empty(namespace-uri-for-prefix('a',$r/x)),namespace-uri-for-prefix('q',$r/x),
                namespace-uri-from-QName(resolve-QName("q:name",$r/x)),
                count($r/Q{urn:a}*),count($r/Q{}*),count($r/*:x),
                $r/attribute(b:id,xs:untypedAtomic), count($r/child::attribute()))"#,
        &[
            "urn:b", "true", "true", "urn:q", "urn:q", "1", "1", "3", "1", "0",
        ],
    );
    check(
        "declare namespace xs=''; <r/>/<a xmlns:xs='urn:local' xs:id='1'/>/attribute()",
        &["1"],
    );
    for (source, code) in [
        ("declare namespace xs=''; xs:integer(1)", XPST0081),
        (
            "declare namespace p=''; declare namespace p='x'; 1",
            XQST0033,
        ),
        (
            "declare namespace xml='http://www.w3.org/XML/1998/namespace'; 1",
            XQST0070,
        ),
        ("declare namespace xmlns=''; 1", XQST0070),
        ("<r xmlns:p=''/>", XQST0085),
        ("<r/>/element(*,xs:unknown)", XPST0008),
        ("<r/>/attribute(*,missing:type)", XPST0081),
    ] {
        assert_eq!(Query::xquery(source).unwrap_err().code, code, "{source}");
    }
}

#[test]
fn copies_keep_explicit_bindings_distinct_from_name_fixup() {
    check(
        r#"declare namespace a='urn:a';
        let $source := <a:r xmlns:q='urn:q'><x/></a:r>
        let $copy := <wrapper>{$source}</wrapper>/a:r
        return (namespace-uri-for-prefix('a',$copy),
                empty(namespace-uri-for-prefix('a',$copy/x)),
                namespace-uri-for-prefix('q',$copy/x))"#,
        &["urn:a", "true", "urn:q"],
    );
    check(
        r#"declare copy-namespaces no-preserve, inherit;
        let $source := parse-xml('<a xmlns:n="urn:n"><n:b><c/></n:b></a>')/*
        let $w := <w xmlns:q="urn:q">{$source}</w>
        return (namespace-uri-for-prefix('n',$w//*:b),
                empty(namespace-uri-for-prefix('n',$w//c)),
                namespace-uri-for-prefix('q',$w//c))"#,
        &["urn:n", "true", "urn:q"],
    );
    for (source, code) in [
        ("declare namespace p := 'urn:p'; 1", XPST0003),
        (
            "declare variable $v := 1; declare namespace p = 'urn:p'; $v",
            XPST0003,
        ),
        ("<e/>/namespace-node()", XQST0134),
        ("<e/>/processing-instruction('p:n')", XPTY0004),
    ] {
        assert_eq!(Query::xquery(source).unwrap_err().code, code, "{source}");
    }
}

#[test]
fn processing_instruction_takes_precedence_over_comparison_and_lookup() {
    // QT4 Constr-pi-content-9 and -10. The first ?> closes the constructor,
    // leaving a single > in the second expression.
    let ambiguous = "map{'a':<z>4</z>, 'b':<z>6</z>} ! (?a <?b and ?a treat as node()?>>?a)";
    assert_eq!(Query::xquery(ambiguous).unwrap_err().code, XPST0003);
    check(
        "map{'a':<z>a</z>, 'b':<z>b</z>} ! (<?b treat as node()?>>?a)",
        &["true"],
    );
    check(&ambiguous.replace("<?b", "< ?b"), &["false"]);
    check(&ambiguous.replace("?>>", "? >>"), &["false"]);
    check("map{'a':4,'b':6} ! (?a <?b)", &["true"]);
    check(
        "map{'a':4,'b':6} ! (?a <?('b') and ?a treat as xs:integer?>0)",
        &["true"],
    );
    check("string(<?π?>), string(<?π\tcontent?>)", &["", "content"]);
    // XPath has no direct constructors, even when the same bytes match one.
    let expression = "map{'a':4,'b':6} ! (?a <?b and ?a treat as xs:integer?>0)";
    assert_eq!(Query::xquery(expression).unwrap_err().code, XPST0003);
    assert_eq!(
        Query::xpath(expression)
            .unwrap()
            .evaluate_xml(&DynamicContext::default())
            .unwrap(),
        "true"
    );
}
