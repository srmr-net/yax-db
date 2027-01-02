mod common;
use yax_db::{
    Document,
    query::{Node, QName},
    xslt::{Compiler, Executable, Options},
};

fn sheet(body: &str) -> String {
    format!(
        r#"<x:stylesheet xmlns:x="http://www.w3.org/1999/XSL/Transform" version="3.0" xmlns:p="urn:input" exclude-result-prefixes="p">{body}</x:stylesheet>"#
    )
}
fn run(exe: &Executable, doc: &Document, opts: Options) -> String {
    let result = exe.transform(Node::stored(doc, 0).unwrap(), opts).unwrap();
    let mut xml = Vec::new();
    result.write_xml(&mut xml).unwrap();
    String::from_utf8(xml).unwrap()
}
fn check(body: &str, xml: &str, expected: &str) {
    let exe = Compiler::compile(&sheet(body)).unwrap();
    let doc = Document::from_xml(xml).unwrap();
    for scan in [true, false] {
        assert_eq!(
            run(
                &exe,
                &doc,
                Options {
                    scan,
                    ..Default::default()
                }
            ),
            expected
        );
    }
}
#[test]
fn design_example_across_snapshots() {
    let xml = include_str!("../docs/xslt-design.md")
        .split("```xml\n")
        .nth(1)
        .unwrap()
        .split("```")
        .next()
        .unwrap();
    let exe = Compiler::compile(xml).unwrap();
    let doc =
        Document::from_xml(r#"<catalog><book title="A"/><book title="B"/></catalog>"#).unwrap();
    let expected = "<titles><title>A</title><title>B</title></titles>";
    assert_eq!(run(&exe, &doc, Options::default()), expected);
    let other = Document::from_xml("<catalog><other/><book title='C'/></catalog>").unwrap();
    assert_eq!(
        run(&exe, &other, Options::default()),
        "<titles><title>C</title></titles>"
    );
    let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("data");
    doc.save_new(&path).unwrap();
    let mapped = common::open_mapped(&path).unwrap();
    for scan in [false, true] {
        assert_eq!(
            run(
                &exe,
                &mapped,
                Options {
                    scan,
                    ..Default::default()
                }
            ),
            expected
        );
    }
    drop(mapped);
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn current_mode_and_named_calls_preserve_focus() {
    check(
        r##"<x:template match="/"><out><x:apply-templates select="r" mode="p:m"/></out></x:template>
    <x:template match="r" mode="p:m"><x:apply-templates mode="#current"/></x:template>
    <x:template match="a">wrong</x:template>
    <x:template match="a" mode="p:m"><x:call-template name="render"/></x:template>
    <x:template name="render"><i n="{{{position()}}}/{last()}"><x:value-of select="(@v, .)" separator=":"/></i></x:template>"##,
        "<r><a v='A'>1</a><a v='B'>2</a></r>",
        r#"<out><i n="{1}/2">A:1</i><i n="{2}/2">B:2</i></out>"#,
    );
}
#[test]
fn patterns_match_candidates_and_sibling_positions() {
    check(
        r#"<x:template match="/"><out><x:apply-templates/></out></x:template>
    <x:template match="/r//p:a[1] | b[@k='a|b']">first</x:template>
    <x:template match="p:a">other</x:template>
    <x:template match="p:*">wild</x:template>
    <x:template match="b"><x:apply-templates select="@*"/></x:template>
    <x:template match="@k">key</x:template>"#,
        "<r xmlns:q='urn:input'><s><q:a/><q:a/><q:z/></s><b k='a|b'/><b k='x'/></r>",
        "<out>firstotherwildfirstkey</out>",
    );
}
#[test]
fn ties_priorities_and_builtins() {
    check(
        r#"<x:template match="a">old</x:template><x:template match="a">last</x:template>
    <x:template match="b" priority="2">explicit</x:template><x:template match="r/b">path</x:template>
    <x:template match="text()">T</x:template>"#,
        "<r><a/><b/>z<!--c--></r>",
        "lastexplicitT",
    );
    check("", "<r>left<!--skip--><a>right</a></r>", "leftright");
    check(
        r#"<x:template match="/"><out><x:apply-templates select="missing"/></out></x:template>"#,
        "<r/>",
        "<out/>",
    );
}
#[test]
fn errors_and_ambiguity() {
    for (body, code) in [
        (r#"<x:template match="a/"/>"#, "XTSE0340"),
        (
            r#"<x:template match="/"><x:call-template name="absent"/></x:template>"#,
            "XTSE0650",
        ),
        (
            r#"<x:template match="/"><x:value-of select="("/></x:template>"#,
            "XPST0003",
        ),
    ] {
        assert_eq!(Compiler::compile(&sheet(body)).unwrap_err().code, code);
    }
    let exe = Compiler::compile(&sheet(
        r#"<x:mode on-multiple-match="fail"/><x:template match="a"/><x:template match="a"/>"#,
    ))
    .unwrap();
    let doc = Document::from_xml("<a/>").unwrap();
    assert_eq!(
        exe.transform(Node::stored(&doc, 0).unwrap(), Options::default())
            .unwrap_err()
            .code,
        "XTDE0540"
    );
}
#[test]
fn named_entry_and_xpath_default_namespace() {
    let exe=Compiler::compile(&sheet(r#"<x:template name="main" xpath-default-namespace="urn:input"><x:apply-templates select="a"/></x:template>
    <x:template match="a" xpath-default-namespace="urn:input">ok</x:template>"#)).unwrap();
    let doc = Document::from_xml("<a xmlns='urn:input'/>").unwrap();
    assert_eq!(
        run(
            &exe,
            &doc,
            Options {
                initial_template: Some(QName {
                    uri: String::new(),
                    local: "main".into()
                }),
                ..Default::default()
            }
        ),
        "ok"
    );
}

#[test]
fn decimal_priorities_and_all_modes() {
    check(
        r##"<x:template match="/"><x:apply-templates select="r/a" mode="m"/></x:template>
    <x:template mode="#all" priority="1.0000000000000000002" match="a">high</x:template>
    <x:template mode="#all" priority="1.0000000000000000001" match="a">low</x:template>"##,
        "<r><a/></r>",
        "high",
    );
}
#[test]
fn builtin_skip_and_fail_modes() {
    check(
        r#"<x:mode on-no-match="shallow-skip"/><x:template match="@a"><x:value-of select="."/></x:template>"#,
        "<r a='ok'>ignored</r>",
        "ok",
    );
    let exe = Compiler::compile(&sheet(r#"<x:mode on-no-match="fail"/>"#)).unwrap();
    let doc = Document::from_xml("<a/>").unwrap();
    assert_eq!(
        exe.transform(Node::stored(&doc, 0).unwrap(), Options::default())
            .unwrap_err()
            .code,
        "XTDE0555"
    );
}

#[test]
fn explicit_versions_namespace_scope_and_dynamic_separator() {
    check(
        r#"<x:template match="/"><o xmlns="urn:literal"><x:apply-templates select="r/a"/></o></x:template>
    <x:template match="a"><x:value-of select="(1,2)" separator="{@sep}"/></x:template>"#,
        "<r><a sep='&amp;'/></r>",
        r#"<o xmlns="urn:literal">1&amp;2</o>"#,
    );
}

#[test]
fn version_two_uses_the_same_processor_and_xpath_focus() {
    let doc = Document::from_xml("<r><a>A</a><a>B</a></r>").unwrap();
    let style = sheet(
        r#"<x:mode name="m" on-no-match="fail"/>
      <x:template match="/"><out version="literal" x:version="2.0"><x:apply-templates select="r/a" mode="m"/></out></x:template>
      <x:template match="a" mode="m" version="3.0"><x:value-of version="2.00" select="(position(), .)" separator=":"/></x:template>"#,
    );
    for version in ["2.0", "2", "2.", " +002.000 ", "3.0", "03.00"] {
        for name in ["stylesheet", "transform"] {
            let xml = style
                .replacen("3.0", version, 1)
                .replace("x:stylesheet", &format!("x:{name}"));
            let exe = Compiler::compile(&xml).unwrap();
            for scan in [false, true] {
                assert_eq!(
                    run(
                        &exe,
                        &doc,
                        Options {
                            scan,
                            ..Default::default()
                        }
                    ),
                    r#"<out version="literal">1:A2:B</out>"#
                );
            }
        }
    }
}

#[test]
fn invalid_and_unsupported_stylesheet_versions_are_distinct() {
    for version in ["", ".", "2e0", "2.0.0", "2_0", "NaN", "2 0"] {
        assert_eq!(
            Compiler::compile(&sheet("").replace("3.0", version))
                .unwrap_err()
                .code,
            "XTSE0110"
        );
    }
    for version in ["1.0", "2.0000000000000000000000000000000001", "4.0"] {
        assert_eq!(
            Compiler::compile(&sheet("").replace("3.0", version))
                .unwrap_err()
                .code,
            "UNSUPPORTED"
        );
    }
    for body in [
        r#"<x:template match="/" version="bad"/>"#,
        r#"<x:template match="/"><out x:version="bad"/></x:template>"#,
    ] {
        assert_eq!(
            Compiler::compile(&sheet(body)).unwrap_err().code,
            "XTSE0110"
        );
    }
    assert_eq!(
        Compiler::compile(&sheet("").replace("version=\"3.0\"", ""))
            .unwrap_err()
            .code,
        "XTSE0010"
    );
}

#[test]
fn lexical_variables_forward_references_and_template_boundaries() {
    check(
        r#"<x:variable name="a" select="$b+1"/><x:variable name="b" select="10"/>
      <x:template match="/"><out a="{$a}">
        <x:variable name="a" select="$a+1"/>
        <inner><x:variable name="a" select="$a+1"/><x:value-of select="$a"/></inner>
        <x:value-of select="$a"/><x:call-template name="use-global"/>
      </out></x:template>
      <x:template name="use-global"><x:value-of select="$a"/></x:template>"#,
        "<doc/>",
        r#"<out a="11"><inner>13</inner>1211</out>"#,
    );
}

#[test]
fn typed_parameters_tunnels_and_caller_focus() {
    check(
        r#"<x:param name="key" select="'keep'"/>
      <x:template match="/"><out><x:apply-templates select="r/a">
        <x:with-param name="p:n" select="count(r/a)"/>
        <x:with-param name="style" tunnel="yes" select="'bold'"/>
      </x:apply-templates></out></x:template>
      <x:template match="a[@key=$key]">
        <x:param name="p:n" as="xs:integer" required="yes"/>
        <x:param name="desc" select="concat(position(), '/', $p:n)"/>
        <x:call-template name="display"><x:with-param name="s" select="$desc"/></x:call-template>
      </x:template>
      <x:template name="display"><x:param name="s"/><x:param name="style" tunnel="yes"/>
        <i style="{$style}"><x:value-of select="$s"/></i></x:template>"#,
        "<r><a/><a key='keep'/></r>",
        r#"<out><i style="bold">2/2</i></out>"#,
    );
}

#[test]
fn temporary_trees_and_typed_sequences() {
    check(
        r#"<x:variable name="tmp"><list><x:value-of select="r/@label"/></list></x:variable>
        <x:template match="/">
        <x:variable name="numbers" as="xs:integer+"><x:sequence select="1 to 3"/></x:variable>
        <x:variable name="empty"/><x:variable name="none" as="item()*"/>
        <out sum="{sum($numbers)}" empty="{$empty instance of xs:string and empty($none)}">
          <x:sequence select="$tmp/list"/>
        </out></x:template>"#,
        "<r label='ok'/>",
        r#"<out sum="6" empty="true"><list>ok</list></out>"#,
    );
}

#[test]
fn invocation_parameters_do_not_leak() {
    use yax_db::{
        query::{Atomic, Item},
        xslt::Parameters,
    };
    let exe=Compiler::compile(&sheet(r#"<x:param name="p:v" as="xs:string" required="yes"/>
      <x:template match="/"><x:param name="local" select="'default'"/><x:value-of select="($p:v,$local)"/></x:template>"#)).unwrap();
    let doc = Document::from_xml("<r/>").unwrap();
    let node = Node::stored(&doc, 0).unwrap();
    for value in ["one", "two"] {
        let mut params = Parameters::default();
        params.global.insert(
            QName {
                uri: "urn:input".into(),
                local: "v".into(),
            },
            vec![Item::Atomic(Atomic::String(value.into()))],
        );
        params.template.insert(
            QName {
                uri: "".into(),
                local: "local".into(),
            },
            vec![Item::Atomic(Atomic::String("test".into()))],
        );
        let out = exe
            .transform_with_parameters(Some(node.clone()), Options::default(), params)
            .unwrap();
        assert_eq!(
            Node::stored(&out, 0).unwrap().string_value(),
            format!("{value} test")
        );
    }
    assert_eq!(
        exe.transform(node, Options::default()).unwrap_err().code,
        "XTDE0050"
    );
}

#[test]
fn binding_errors_have_distinct_codes() {
    for (body, code) in [
        (r#"<x:param name="a"/><x:variable name="a"/>"#, "XTSE0630"),
        (
            r#"<x:template match="/"><x:param name="a"/><x:param name="a"/></x:template>"#,
            "XTSE0580",
        ),
        (
            r#"<x:template match="/"><x:variable name="a" select="1">bad</x:variable></x:template>"#,
            "XTSE0620",
        ),
        (
            r#"<x:template match="/"><x:value-of select="$a"/><x:variable name="a"/></x:template>"#,
            "XPST0008",
        ),
        (
            r#"<x:template name="t"><x:param name="a" required="yes"/></x:template><x:template match="/"><x:call-template name="t"/></x:template>"#,
            "XTSE0690",
        ),
        (
            r#"<x:template match="/"><x:apply-templates><x:with-param name="a"/><x:with-param name="a"/></x:apply-templates></x:template>"#,
            "XTSE0670",
        ),
    ] {
        assert_eq!(Compiler::compile(&sheet(body)).unwrap_err().code, code);
    }
    for (body, code) in [
        (
            r#"<x:variable name="a" select="$b"/><x:variable name="b" select="$a"/><x:template match="/"><x:value-of select="$a"/></x:template>"#,
            "XTDE0640",
        ),
        (
            r#"<x:template match="/"><x:param name="a" required="yes"/></x:template>"#,
            "XTDE0700",
        ),
        (
            r#"<x:template match="/"><x:variable name="a" as="xs:integer" select="'not a number'"/><x:value-of select="$a"/></x:template>"#,
            "XTTE0570",
        ),
    ] {
        let exe = Compiler::compile(&sheet(body)).unwrap();
        let doc = Document::from_xml("<r/>").unwrap();
        assert_eq!(
            exe.transform(Node::stored(&doc, 0).unwrap(), Options::default())
                .unwrap_err()
                .code,
            code
        );
    }
}

#[test]
fn global_defaults_are_deferred_and_use_the_initial_context() {
    check(
        r#"<x:variable name="unused" select="$unused"/>
    <x:variable name="total" select="count(r/i)"/>
    <x:template match="i"><x:value-of select="$total"/></x:template>"#,
        "<r><i/><i/></r>",
        "22",
    );
}

#[test]
fn typed_content_preserves_items_and_identity() {
    check(
        r#"<x:template match="/">
    <x:variable name="values" as="xs:double*"><x:sequence select="1 to 3"/><x:sequence select="(4,5)"/></x:variable>
    <x:variable name="nodes" as="node()+"><x:sequence select="r"/><x:text/><a/></x:variable>
    <out><x:value-of select="(sum($values),count($nodes),$nodes[1] is r,empty($nodes[3]/parent::node()))"/></out>
    </x:template>"#,
        "<r/>",
        "<out>15 3 true true</out>",
    );
}

#[test]
fn static_parameters_are_frozen_in_declaration_order() {
    use yax_db::query::Atomic;
    let xml = sheet(
        r#"<x:param name="seed" static="yes" required="yes"/>
        <x:variable name="label" static="yes" select="upper-case($seed)"/>
        <x:template match="/" expand-text="yes"><out>{$label}</out></x:template>"#,
    );
    let key = QName {
        uri: String::new(),
        local: "seed".into(),
    };
    let exe = Compiler::compile_with_static_parameters(
        &xml,
        [(key, vec![Atomic::String("ok".into())])].into(),
    )
    .unwrap();
    let doc = Document::from_xml("<r/>").unwrap();
    assert_eq!(run(&exe, &doc, Options::default()), "<out>OK</out>");
    assert_eq!(Compiler::compile(&xml).unwrap_err().code, "XTDE0050");
    let forward = sheet(
        r#"<x:variable name="a" static="yes" select="$b"/><x:variable name="b" static="yes" select="1"/>"#,
    );
    assert_eq!(Compiler::compile(&forward).unwrap_err().code, "XPST0008");
}

fn serialized(body: &str) -> Result<String, yax_db::xslt::Error> {
    let exe = Compiler::compile(&sheet(body))?;
    let doc = Document::from_xml("<r/>").unwrap();
    exe.transform_serialized(Node::stored(&doc, 0).unwrap(), Options::default())
}

#[test]
fn output_declarations_merge_and_do_not_change_the_result_tree() {
    let body = r#"<x:output method="xml" version="1.0" omit-xml-declaration="true" cdata-section-elements="a"/>
    <x:output omit-xml-declaration="yes" cdata-section-elements="b"/>
    <x:output name="p:plain" method="text"/>
    <x:template match="/"><r><a>&amp;</a><b>&lt;</b></r></x:template>"#;
    assert_eq!(
        serialized(body).unwrap(),
        "<r><a><![CDATA[&]]></a><b><![CDATA[<]]></b></r>"
    );
    let exe = Compiler::compile(&sheet(body)).unwrap();
    let doc = Document::from_xml("<root/>").unwrap();
    assert_eq!(
        run(&exe, &doc, Options::default()),
        "<r><a>&amp;</a><b>&lt;</b></r>"
    );
    let items = exe
        .transform_sequence(
            Node::stored(&doc, 0),
            Options::default(),
            Default::default(),
            None,
        )
        .unwrap();
    assert_eq!(
        exe.serialize(
            &items,
            Some(&QName {
                uri: "urn:input".into(),
                local: "plain".into()
            })
        )
        .unwrap(),
        "&<"
    );
}

#[test]
fn output_methods_use_the_principal_sequence() {
    assert_eq!(
        serialized(r#"<x:output method="text"/><x:template match="/"><r>A&amp;B</r></x:template>"#)
            .unwrap(),
        "A&B"
    );
    assert_eq!(serialized(r#"<x:output method="json"/><x:template match="/"><x:sequence select="map{'n':[1,true()]}"/></x:template>"#).unwrap(),r#"{"n":[1,true]}"#);
    assert_eq!(serialized(r#"<x:output method="adaptive" item-separator="|"/><x:template match="/"><x:sequence select="(1,2)"/></x:template>"#).unwrap(),"1|2");
    assert_eq!(serialized(r#"<x:output method="text" build-tree="no" item-separator=" / "/><x:template match="/"><x:sequence select="(1,2)"/></x:template>"#).unwrap(),"1 / 2");
    assert_eq!(serialized(r#"<x:output method="json"/><x:template match="/"><x:sequence select="(1,2)"/></x:template>"#).unwrap_err().code,"SERE0023");
}

#[test]
fn output_defaults_and_encodings() {
    assert_eq!(
        serialized(r#"<x:template match="/"><out/></x:template>"#).unwrap(),
        r#"<?xml version="1.0" encoding="UTF-8"?><out/>"#
    );
    let html = serialized(
        r#"<x:output indent="no"/><x:template match="/"><HTML><br/></HTML></x:template>"#,
    )
    .unwrap();
    assert_eq!(html, "<HTML><br></HTML>");
    let xhtml=serialized(r#"<x:output indent="no" omit-xml-declaration="yes" html-version="4"/><x:template match="/"><html xmlns="http://www.w3.org/1999/xhtml"><br/></html></x:template>"#).unwrap();
    assert!(xhtml.contains("<br />"), "{xhtml}");
    let doc = Document::from_xml("<r/>").unwrap();
    let exe=Compiler::compile(&sheet(r#"<x:output method="text" encoding="UTF-16LE" byte-order-mark="yes"/><x:template match="/">é</x:template>"#)).unwrap();
    assert_eq!(
        exe.transform_bytes(Node::stored(&doc, 0).unwrap(), Options::default())
            .unwrap(),
        [255, 254, 233, 0]
    );
}

#[test]
fn output_character_maps_and_errors() {
    assert_eq!(serialized(r#"<x:output method="text" use-character-maps="both"/>
        <x:character-map name="both" use-character-maps="p:base"><x:output-character character="a" string="X"/></x:character-map>
        <x:character-map name="p:base"><x:output-character character="b" string="Y"/></x:character-map>
        <x:template match="/">abc</x:template>"#).unwrap(),"XYc");
    for (body, code) in [
        (
            r#"<x:output method="xml"/><x:output method="text"/>"#,
            "XTSE1560",
        ),
        (r#"<x:output method="unknown"/>"#, "XTSE1570"),
        (r#"<x:output use-character-maps="absent"/>"#, "XTSE1590"),
        (
            r#"<x:character-map name="a" use-character-maps="a"/>"#,
            "XTSE1600",
        ),
        (r#"<x:output indent="sometimes"/>"#, "XTSE0020"),
    ] {
        assert_eq!(Compiler::compile(&sheet(body)).unwrap_err().code, code);
    }
    assert_eq!(serialized(r#"<x:output standalone="yes" omit-xml-declaration="yes"/><x:template match="/"><a/></x:template>"#).unwrap_err().code,"SEPM0009");
}

#[test]
fn output_tree_normalization_and_parameter_documents() {
    let body = r#"<x:output method="text" item-separator="|"/>
        <x:template match="/"><x:sequence select="[1,[2,3]]"/><a><x:sequence select="(4,5)"/></a></x:template>"#;
    assert_eq!(serialized(body).unwrap(), "1|2|3|4 5");
    let xml = sheet(
        r#"<x:output method="xml" parameter-document="params.xml"/>
        <x:template match="/"><r>abc</r></x:template>"#,
    );
    let exe = Compiler::compile_with_resolver(&xml, Default::default(), |uri| {
        assert_eq!(uri, "params.xml");
        Some(
            r#"<serialization-parameters xmlns="http://www.w3.org/2010/xslt-xquery-serialization">
            <method value="text"/></serialization-parameters>"#
                .into(),
        )
    })
    .unwrap();
    let doc = Document::from_xml("<r/>").unwrap();
    assert_eq!(
        exe.transform_serialized(Node::stored(&doc, 0).unwrap(), Options::default())
            .unwrap(),
        "abc"
    );
    assert_eq!(
        serialized(
            r#"<x:output method="text" encoding="ASCII"/><x:template match="/">é</x:template>"#
        )
        .unwrap_err()
        .code,
        "SERE0008"
    );
}

#[test]
fn output_cdata_normalizes_before_encoding_and_bypasses_maps() {
    let body = r#"<x:output method="xml" omit-xml-declaration="yes" cdata-section-elements="a"
        encoding="US-ASCII" normalization-form="NFD" use-character-maps="m"/>
        <x:character-map name="m"><x:output-character character="b" string="X"/></x:character-map>
        <x:template match="/"><a>bç</a></x:template>"#;
    assert_eq!(serialized(body).unwrap(), "<a><![CDATA[bc]]>&#807;</a>");
}

#[test]
fn character_maps_respect_uri_escaping_and_generated_meta_attributes() {
    let body = r#"<x:output method="html" use-character-maps="m" indent="no"/>
        <x:character-map name="m"><x:output-character character="z" string="[Z]"/>
            <x:output-character character="c" string="[C]"/></x:character-map>
        <x:template match="/"><html><head/><a href="z?a=1&amp;b=2">z</a></html></x:template>"#;
    let html = serialized(body).unwrap();
    assert!(html.contains(r#"href="z?a=1&amp;b=2">[Z]</a>"#), "{html}");
    assert!(html.contains("text/html; [C]harset=UTF-8"), "{html}");
    let unescaped =
        serialized(&body.replace("indent=", "escape-uri-attributes=\"no\" indent=")).unwrap();
    assert!(unescaped.contains(r#"href="[Z]?a=1&amp;b=2""#));
}

#[test]
fn adaptive_character_maps_apply_inside_nested_strings_once() {
    let body = r#"<x:output method="adaptive" use-character-maps="m"/>
        <x:character-map name="m"><x:output-character character="a" string="a&amp;"/></x:character-map>
        <x:template match="/"><x:sequence select="map{'a':['a&amp;&quot;']}"/></x:template>"#;
    assert_eq!(serialized(body).unwrap(), r#"map{"a&":["a&&"""]}"#);
}

#[test]
fn conditional_branches_are_lazy_and_lexically_scoped() {
    check(
        r#"<x:template match="/">
        <x:variable name="v" select="'outer'"/>
        <x:if test="()"><x:sequence select="error()"/></x:if>
        <x:choose>
            <x:when test="0"><x:sequence select="error()"/></x:when>
            <x:when test="r"><x:variable name="v" select="'inner'"/><a v="{$v}"/></x:when>
            <x:when test="error()"><bad/></x:when>
            <x:otherwise><bad/></x:otherwise>
        </x:choose>
        <x:choose><x:when test="false()"><bad/></x:when></x:choose>
        <b v="{$v}"/>
    </x:template>"#,
        "<r/>",
        r#"<a v="inner"/><b v="outer"/>"#,
    );
}

#[test]
fn iteration_restores_nested_focus_and_bindings() {
    check(
        r#"<x:template match="/">
        <x:variable name="v" select="'outer'"/>
        <x:for-each select="r/a">
            <x:variable name="v" select="concat($v, position())"/>
            <x:for-each select="(3,1)">
                <x:choose><x:when test="position() = last()"><last v="{$v}"/></x:when>
                    <x:otherwise><n v="{.}" p="{position()}" size="{last()}"/></x:otherwise>
                </x:choose>
            </x:for-each>
            <a id="{@id}" p="{position()}"/>
        </x:for-each>
        <x:for-each select="()"><x:sequence select="error()"/></x:for-each>
        <end v="{$v}" root="{name(*)}"/>
    </x:template>"#,
        r#"<r><a id="x"/><a id="y"/></r>"#,
        r#"<n v="3" p="1" size="2"/><last v="outer1"/><a id="x" p="1"/><n v="3" p="1" size="2"/><last v="outer2"/><a id="y" p="2"/><end v="outer" root="r"/>"#,
    );
}

#[test]
fn iteration_preserves_non_node_items_and_template_focus() {
    assert_eq!(
        serialized(
            r#"<x:output method="adaptive" item-separator="|"/>
        <x:template match="/"><x:for-each select="(map{'a':1},[2],3)">
            <x:call-template name="item"/>
        </x:for-each></x:template>
        <x:template name="item"><x:sequence select="(position(), ., last())"/></x:template>"#
        )
        .unwrap(),
        r#"1|map{"a":1}|3|2|[2]|3|3|3|3"#
    );
}

#[test]
fn control_flow_reports_static_and_dynamic_errors() {
    for body in [
        "<x:choose/>",
        "<x:when test='1'/>",
        "<x:otherwise/>",
        "<x:if/>",
        "<x:for-each/>",
        "<x:choose><x:when/></x:choose>",
        "<x:choose><x:otherwise/><x:when test='1'/></x:choose>",
        "<x:choose><x:when test='1'/><x:otherwise/><x:otherwise/></x:choose>",
        "<x:choose><x:when test='1'/>text</x:choose>",
    ] {
        let xml = sheet(&format!("<x:template match='/'>{body}</x:template>"));
        assert_eq!(
            Compiler::compile(&xml).unwrap_err().code,
            "XTSE0010",
            "{body}"
        );
    }
    for body in [
        "<x:if test='false()'><x:sequence select='$missing'/></x:if>",
        "<x:for-each select='1'><x:variable name='v' select='.'/></x:for-each><x:sequence select='$v'/>",
        "<x:choose><x:when test='1'><x:variable name='v'/></x:when><x:otherwise><x:sequence select='$v'/></x:otherwise></x:choose>",
    ] {
        let xml = sheet(&format!("<x:template match='/'>{body}</x:template>"));
        assert_eq!(Compiler::compile(&xml).unwrap_err().code, "XPST0008");
    }
    assert_eq!(
        serialized("<x:template match='/'><x:if test='(1,2)'/></x:template>")
            .unwrap_err()
            .code,
        "FORG0006"
    );
    assert_eq!(serialized("<x:template match='/'><x:for-each select='1'><x:apply-templates/></x:for-each></x:template>").unwrap_err().code, "XTTE0510");
}

#[test]
fn choice_preserves_branch_whitespace_and_inherits_collation() {
    let body = r#"<x:template match="/"><x:choose xml:space="preserve"
        default-collation="urn:missing http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive">
        <x:when test="'A' = 'a'"> yes </x:when>
        <x:otherwise>no</x:otherwise>
    </x:choose></x:template>"#;
    check(body, "<r/>", " yes ");
    let bad = sheet(
        r#"<x:template match="/"><x:if test="true()" default-collation="urn:missing"/></x:template>"#,
    );
    assert_eq!(Compiler::compile(&bad).unwrap_err().code, "XTSE0125");
}

#[test]
fn sort_keys_are_stable_and_use_unsorted_focus() {
    check(
        r#"<x:template match="/"><x:variable name="direction" select="'descending'"/>
        <x:apply-templates select="r/a">
            <x:sort select="@n" data-type="number" order="{$direction}" stable="yes"/>
            <x:sort select="@id"/>
        </x:apply-templates>
    </x:template><x:template match="a"><v p="{position()}" n="{last()}"><x:value-of select="."/></v></x:template>"#,
        r#"<r><a n="2" id="b">1</a><a n="10">2</a><a n="2" id="a">3</a><a n="2" id="a">4</a></r>"#,
        r#"<v p="1" n="4">2</v><v p="2" n="4">3</v><v p="3" n="4">4</v><v p="4" n="4">1</v>"#,
    );
    assert_eq!(serialized(r#"<x:output method="adaptive" item-separator="|"/>
      <x:template match="/"><x:perform-sort><x:sort><x:sequence select="last()-position()"/></x:sort>
      <x:sequence select="(10,5,3)"/></x:perform-sort></x:template>"#).unwrap(),"3|5|10");
}

#[test]
fn group_membership_keys_order_and_dynamic_scope() {
    check(
        r#"<x:template match="/">
        <x:for-each-group select="r/a" group-by="(@k, @other)">
            <x:sort select="count(current-group())" order="descending"/>
            <g key="{current-grouping-key()}" p="{position()}" size="{last()}">
                <x:call-template name="members"/>
                <x:for-each-group select="current-group()" group-adjacent="string(@k)">
                    <k><x:value-of select="current-grouping-key()"/></k>
                </x:for-each-group>
                <x:value-of select="current-grouping-key()"/>
            </g>
        </x:for-each-group>
    </x:template>
    <x:template name="members"><x:value-of select="current-group()" separator=","/></x:template>"#,
        r#"<r><a k="b" other="a">1</a><a k="a" other="a">2</a><a>3</a></r>"#,
        r#"<g key="a" p="1" size="2">1,2<k>b</k><k>a</k>a</g><g key="b" p="2" size="2">1<k>b</k>b</g>"#,
    );
}

#[test]
fn adjacent_composite_and_pattern_groups() {
    check(
        r#"<x:template match="/">
        <x:for-each-group select="r/*" group-adjacent="(@a,@b)" composite="yes">
            <g n="{count(current-group())}"><x:value-of select="current-grouping-key()"/></g>
        </x:for-each-group>
        <x:for-each-group select="r/*" group-starting-with="b"><s n="{count(current-group())}"/></x:for-each-group>
        <x:for-each-group select="1 to 5" group-ending-with=".[. mod 2 = 0]"><e><x:value-of select="current-group()"/></e></x:for-each-group>
    </x:template>"#,
        r#"<r><a/><a/><b a="1" b="2"/><a/></r>"#,
        r#"<g n="2"/><g n="1">1 2</g><g n="1"/><s n="2"/><s n="2"/><e>1 2</e><e>3 4</e><e>5</e>"#,
    );
}

#[test]
fn grouping_collation_and_nan() {
    check(
        r#"<x:template match="/">
        <x:for-each-group select="('A','a','b',number('NaN'),number('NaN'))" group-by="."
        collation="http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive">
        <g n="{count(current-group())}" k="{current-grouping-key()}"/>
        </x:for-each-group>
    </x:template>"#,
        "<r/>",
        r#"<g n="2" k="A"/><g n="1" k="b"/><g n="2" k="NaN"/>"#,
    );
}

#[test]
fn sort_and_group_errors() {
    for (body, code) in [
        ("<x:sort/>", "XTSE0010"),
        (
            "<x:perform-sort select='1'><x:sort select='.'>x</x:sort></x:perform-sort>",
            "XTSE1015",
        ),
        (
            "<x:perform-sort select='1'><x:sort/><x:sort stable='no'/></x:perform-sort>",
            "XTSE1017",
        ),
        (
            "<x:perform-sort select='1'><x:sort/>x</x:perform-sort>",
            "XTSE1040",
        ),
        (
            "<x:for-each-group select='1' group-by='.' group-adjacent='.'/>",
            "XTSE1080",
        ),
        (
            "<x:for-each-group select='1' group-adjacent='()'/>",
            "XTTE1100",
        ),
        (
            "<x:for-each select='1 to 2'><x:sort select='(1,2)'/></x:for-each>",
            "XTTE1020",
        ),
        ("<x:sequence select='current-group()'/>", "XTDE1061"),
        ("<x:sequence select='current-grouping-key()'/>", "XTDE1071"),
    ] {
        let body = format!("<x:template match='/'>{body}</x:template>");
        assert_eq!(serialized(&body).unwrap_err().code, code, "{body}");
    }
    assert!(yax_db::query::Query::xpath("current-group()").is_err());
}

#[test]
fn reader_streams_independent_subtrees_and_falls_back_for_last() {
    let body = r#"<x:mode streamable="yes"/><x:template match="/"><out>
        <x:for-each select="/r/p:a"><v n="{position()}" id="{@id}"><x:value-of select="p:t"/></v></x:for-each>
    </out></x:template>"#;
    let xml = r#"<r xmlns:p="urn:input"><p:a id="1"><p:t>é&amp;a</p:t></p:a><b/><p:a xmlns:p="urn:else"/><p:a id="3"><p:t>end</p:t></p:a></r>"#;
    for (input, stream) in [
        (body.to_owned(), true),
        (body.replace("position()", "last()"), false),
    ] {
        let exe = Compiler::compile(&sheet(&input)).unwrap();
        assert_eq!(exe.streams_input(&Options::default()), stream);
        let expected = run(&exe, &Document::from_xml(xml).unwrap(), Options::default());
        let reader = std::io::BufReader::with_capacity(3, xml.as_bytes());
        let result = exe.transform_reader(reader, Options::default()).unwrap();
        let mut actual = Vec::new();
        result.write_xml(&mut actual).unwrap();
        assert_eq!(String::from_utf8(actual).unwrap(), expected);
    }
    let exe = Compiler::compile(&sheet(body)).unwrap();
    assert!(
        exe.transform_reader("<r><a/></r><r/>".as_bytes(), Options::default())
            .is_err()
    );
    assert!(
        exe.transform_reader("<r><a/></bad>".as_bytes(), Options::default())
            .is_err()
    );
}

#[test]
fn streamed_adjacent_groups_flush_at_boundaries_and_eof() {
    let body = r#"<x:template match="/"><groups><x:for-each-group select="r/a" group-adjacent="@k">
       <g k="{current-grouping-key()}" n="{position()}"><x:value-of select="current-group()" separator=","/></g>
    </x:for-each-group></groups></x:template>"#;
    let exe = Compiler::compile(&sheet(body)).unwrap();
    let options = Options::default();
    assert!(exe.streams_input(&options));
    let input = r#"<r><a k="a">1</a><b/><a k="a">2</a><a k="b">3</a><a k="a">4</a></r>"#;
    let expected = run(&exe, &Document::from_xml(input).unwrap(), options.clone());
    let result = exe.transform_reader(input.as_bytes(), options).unwrap();
    let mut bytes = vec![];
    result.write_xml(&mut bytes).unwrap();
    assert_eq!(String::from_utf8(bytes).unwrap(), expected);
    assert_eq!(
        expected,
        r#"<groups><g k="a" n="1">1,2</g><g k="b" n="2">3</g><g k="a" n="3">4</g></groups>"#
    );
}

#[test]
fn streaming_stops_at_the_first_body_error() {
    let exe=Compiler::compile(&sheet(r#"<x:template match="/"><x:for-each select="r/a"><x:sequence select="error()"/></x:for-each></x:template>"#)).unwrap();
    assert!(exe.streams_input(&Options::default()));
    // The malformed tail would fail first if the reader built the entire tree.
    assert_eq!(
        exe.transform_reader(b"<r><a/><broken></r>".as_slice(), Options::default())
            .unwrap_err()
            .code,
        "FOER0000"
    );
    assert_eq!(serialized(r#"<x:template match="/"><x:for-each select="1 to 1000000000000"><x:sequence select="error()"/></x:for-each></x:template>"#).unwrap_err().code,"FOER0000");
}

#[test]
fn reader_respects_encodings_and_cross_record_dependencies() {
    let body = r#"<x:template match="/"><out><x:for-each select="r/a"><x:value-of select="."/></x:for-each></out></x:template>"#;
    let exe = Compiler::compile(&sheet(body)).unwrap();
    let xml = "<r><a>α</a><a>é</a></r>";
    let bytes: Vec<_> = std::iter::once(0xfeffu16)
        .chain(xml.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    let result = exe
        .transform_reader(bytes.as_slice(), Options::default())
        .unwrap();
    let mut serialized = vec![];
    result.write_xml(&mut serialized).unwrap();
    assert_eq!(String::from_utf8(serialized).unwrap(), "<out>αé</out>");
    for select in ["count(preceding-sibling::a)", "count(/r/a)", "last()"] {
        let dependent = body.replace(r#"select=".""#, &format!(r#"select="{select}""#));
        let exe = Compiler::compile(&sheet(&dependent)).unwrap();
        assert!(!exe.streams_input(&Options::default()), "{select}");
        let doc = Document::from_xml(xml).unwrap();
        let result = exe
            .transform_reader(xml.as_bytes(), Options::default())
            .unwrap();
        let mut serialized = vec![];
        result.write_xml(&mut serialized).unwrap();
        assert_eq!(
            String::from_utf8(serialized).unwrap(),
            run(&exe, &doc, Options::default())
        );
    }
}

#[test]
fn sort_and_group_collation_attributes_are_evaluated_in_the_caller() {
    check(
        r#"<x:template match="/"><x:variable name="col" select="'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive'"/>
        <x:for-each-group select="('b','a','B','A')" group-by="." collation="{$col}">
            <x:sort select="current-grouping-key()" collation="{$col}"/>
            <g key="{current-grouping-key()}"><x:value-of select="current-group()"/></g>
        </x:for-each-group>
    </x:template>"#,
        "<r/>",
        r#"<g key="a">a A</g><g key="b">b B</g>"#,
    );
}

#[test]
fn shallow_and_deep_copy_have_distinct_identities() {
    check(
        r#"<x:template match="/">
        <x:variable name="nodes" as="element()*"><x:copy-of select="r/a,r/a"/></x:variable>
        <result fresh="{not($nodes[1] is r/a)}" distinct="{not($nodes[1] is $nodes[2])}">
           <x:copy select="r/a"><x:copy-of select="@*"/><changed/></x:copy>
           <x:sequence select="$nodes[1]"/>
        </result>
    </x:template>"#,
        r#"<r><a k="1"><b/>content</a></r>"#,
        r#"<result fresh="true" distinct="true"><a k="1"><changed/></a><a k="1"><b/>content</a></result>"#,
    );
    check(
        r#"<x:template match="/"><x:copy><x:apply-templates/></x:copy></x:template>
        <x:template match="@*|node()"><x:copy><x:apply-templates select="@*|node()"/></x:copy></x:template>"#,
        r#"<r a="1"><b/>hi<!--note--><?go now?></r>"#,
        r#"<r a="1"><b/>hi<!--note--><?go now?></r>"#,
    );
}

#[test]
fn constructed_names_and_simple_content() {
    check(
        r#"<x:template match="/">
        <x:element name="p:{r/@name}">
            <x:attribute name="k">ignored</x:attribute>
            <x:attribute name="k" select="1 to 3" separator=":"/>
            <x:namespace name="q" select="'urn:q'"/>
            <x:attribute name="q:flag" namespace="urn:q">yes</x:attribute>
            <x:comment select="'a---b-'"/>
            <x:processing-instruction name="{'go'}">   a?&gt;b</x:processing-instruction>
            <x:value-of><x:text>done</x:text></x:value-of>
        </x:element>
    </x:template>"#,
        r#"<r name="book"/>"#,
        r#"<p:book xmlns:q="urn:q" xmlns:p="urn:input" k="1:2:3" q:flag="yes"><!--a- - -b- --><?go a? >b?>done</p:book>"#,
    );
}

#[test]
fn document_and_detached_nodes_can_be_reused() {
    check(
        r#"<x:template match="/">
      <x:variable name="attrs" as="attribute()*"><x:attribute name="id">abc</x:attribute><x:copy-of select="r/@k"/></x:variable>
      <x:variable name="ns" as="namespace-node()"><x:namespace name="zz">urn:z</x:namespace></x:variable>
      <x:variable name="doc" as="document-node()"><x:document><a/><b/></x:document></x:variable>
      <out detached="{empty($attrs/parent::*)}" n="{count($doc/*)}">
        <x:sequence select="$ns,$attrs,$doc"/>
      </out>
    </x:template>"#,
        r#"<r k="x"/>"#,
        r#"<out xmlns:zz="urn:z" detached="true" n="2" id="abc" k="x"><a/><b/></out>"#,
    );
}

#[test]
fn namespace_copy_inheritance_and_fixup() {
    check(
        r#"<x:template match="/">
        <x:variable name="v" as="element()"><out x:inherit-namespaces="no">
            <x:namespace name="z">urn:z</x:namespace>
            <x:copy-of select="r/a"/>
            <x:copy-of select="r/a" copy-namespaces="no"/>
        </out></x:variable>
        <test a="{namespace-uri-for-prefix('p',$v/a[1])}" b="{namespace-uri-for-prefix('p',$v/a[2])}" z="{namespace-uri-for-prefix('z',$v/a[1])}"/>
    </x:template>"#,
        r#"<r xmlns:p="urn:extra"><a/></r>"#,
        r#"<test a="urn:extra" b="" z=""/>"#,
    );
    check(
        r#"<x:template match="/"><p:a><x:attribute name="p:id" namespace="urn:other">1</x:attribute></p:a></x:template>"#,
        "<r/>",
        r#"<p:a xmlns:p="urn:input" xmlns:p_1="urn:other" p_1:id="1"/>"#,
    );
}

#[test]
fn invalid_constructor_order_names_and_bindings() {
    for (body, code) in [
        ("<x:attribute name='a'/>", "XTDE0420"),
        ("<a>text<x:attribute name='b'/></a>", "XTDE0410"),
        (
            "<a><b/><x:namespace name='p'>urn:p</x:namespace></a>",
            "XTDE0410",
        ),
        (
            "<a><x:namespace name='p'>a</x:namespace><x:namespace name='p'>b</x:namespace></a>",
            "XTDE0430",
        ),
        (
            "<a><x:namespace name=''>urn:p</x:namespace></a>",
            "XTDE0440",
        ),
        ("<x:element name='a:b:c'/>", "XTDE0820"),
        ("<x:element name='missing:a'/>", "XTDE0830"),
        ("<a><x:attribute name='xmlns'/></a>", "XTDE0855"),
        ("<x:processing-instruction name='Xml'/>", "XTDE0890"),
        (
            "<a><x:namespace name='xml'>bad</x:namespace></a>",
            "XTDE0925",
        ),
        ("<x:comment select='1'>body</x:comment>", "XTSE0940"),
    ] {
        let sheet = format!("<x:template match='/'>{body}</x:template>");
        assert_eq!(serialized(&sheet).unwrap_err().code, code, "{body}");
    }
}

#[test]
fn copy_modes_dispatch_only_for_shallow_descendants() {
    for (mode, expected) in [
        ("shallow-copy", r#"<r k="1"><changed/></r>"#),
        ("deep-copy", r#"<r k="1"><a/></r>"#),
    ] {
        check(
            &format!(
                r#"<x:mode on-no-match="{mode}"/><x:template match="a"><changed/></x:template>"#
            ),
            r#"<r k="1"><a/></r>"#,
            expected,
        );
    }
    check(
        r#"<x:template match="/"><x:for-each select="r"><out fresh="{not(copy-of() is .)}"><x:sequence select="copy-of(a)"/></out></x:for-each></x:template>"#,
        "<r><a/></r>",
        r#"<out fresh="true"><a/></out>"#,
    );
}

#[test]
fn stream_dynamic_construction_and_subtree_copy() {
    let exe = Compiler::compile(&sheet(r#"<x:mode streamable="yes"/><x:template match="/">
        <x:for-each select="/r/a"><x:element name="{@name}"><x:copy-of select="@id|b"/></x:element></x:for-each>
    </x:template>"#)).unwrap();
    let xml = r#"<r><a name="one" id="1"><b/></a><a name="two" id="2"/></r>"#;
    assert!(exe.streams_input(&Options::default()));
    let result = exe
        .transform_reader(xml.as_bytes(), Options::default())
        .unwrap();
    let mut actual = Vec::new();
    result.write_xml(&mut actual).unwrap();
    assert_eq!(actual, br#"<one id="1"><b/></one><two id="2"/>"#);
}

#[test]
fn attribute_sets_merge_in_order_and_use_global_scope() {
    check(
        r#"
    <x:variable name="v" select="'global'"/>
    <x:template match="/">
      <x:variable name="v" select="'local'"/>
      <x:for-each select="r/a">
        <b x:use-attribute-sets="extra" k="literal"/>
        <x:element name="c" use-attribute-sets="base extra"/>
        <x:copy use-attribute-sets="base"><x:attribute name="k">last</x:attribute></x:copy>
      </x:for-each>
    </x:template>
    <x:attribute-set name="extra" use-attribute-sets="base">
      <x:attribute name="v" select="$v"/>
    </x:attribute-set>
    <x:attribute-set name="base"><x:attribute name="k" select="@id"/></x:attribute-set>
    <x:attribute-set name="extra"><x:attribute name="k">extra</x:attribute></x:attribute-set>"#,
        r#"<r><a id="src"/></r>"#,
        r#"<b k="literal" v="global"/><c k="extra" v="global"/><a k="last"/>"#,
    );
}

#[test]
fn namespace_aliases_only_rewrite_literal_names() {
    check(
        r#"<x:template match="/"><p:a p:b="1"><x:element name="p:dynamic"/></p:a></x:template>
    <x:namespace-alias xmlns:t="urn:target" stylesheet-prefix="p" result-prefix="t"/>"#,
        "<r/>",
        r#"<t:a xmlns:t="urn:target" t:b="1"><p:dynamic xmlns:p="urn:input"/></t:a>"#,
    );
}

#[test]
fn typed_constructors_and_copy_validation() {
    check(
        r#"<x:template match="/" xmlns:xs="http://www.w3.org/2001/XMLSchema" exclude-result-prefixes="xs">
      <x:variable name="v" as="element()"><n x:type="xs:integer">004</n></x:variable>
      <x:variable name="a" as="attribute()"><x:attribute name="a" type="xs:integer" select="'005'"/></x:variable>
      <x:variable name="p" as="element()"><x:copy-of select="$v" validation="preserve"/></x:variable>
      <x:variable name="u" as="element()"><x:copy-of select="$v" validation="strip"/></x:variable>
      <x:variable name="tree" as="element()"><root x:validation="preserve"><x:sequence select="$a,$p"/></root></x:variable>
      <result a="{data($tree/@a) instance of xs:integer}" b="{data($tree/n) instance of xs:integer}" c="{data($u) instance of xs:untypedAtomic}" sum="{$v + $a}"/>
    </x:template>"#,
        "<r/>",
        r#"<result a="true" b="true" c="true" sum="9"/>"#,
    );
}

#[test]
fn imported_schema_checks_content_and_inserts_defaults() {
    let body = r#"<x:import-schema>
    <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:element name="r"><xs:complexType><xs:sequence><xs:element name="n" type="xs:int"/></xs:sequence><xs:attribute name="k" default="ok"/></xs:complexType></xs:element>
    </xs:schema></x:import-schema>
    <x:template match="/"><x:document validation="strict"><r><n>3</n></r></x:document></x:template>"#;
    check(body, "<input/>", r#"<r k="ok"><n>3</n></r>"#);
    assert_eq!(
        serialized(&body.replace(">3<", ">bad<")).unwrap_err().code,
        "XTTE1510"
    );
    check(
        r#"<x:template match="/"><x:element name="unknown" validation="lax"/></x:template>"#,
        "<r/>",
        "<unknown/>",
    );
}

#[test]
fn construction_declaration_errors() {
    for (body, code) in [
        (
            "<x:attribute-set name='a' use-attribute-sets='b'/><x:attribute-set name='b' use-attribute-sets='a'/>",
            "XTSE0720",
        ),
        (
            "<x:template match='/'><a x:use-attribute-sets='missing'/></x:template>",
            "XTSE0710",
        ),
        (
            "<x:namespace-alias stylesheet-prefix='bad' result-prefix='p'/>",
            "XTSE0812",
        ),
        (
            "<x:namespace-alias stylesheet-prefix='p' result-prefix='p'/><x:namespace-alias stylesheet-prefix='p' result-prefix='x'/>",
            "XTSE0810",
        ),
        (
            "<x:template match='/'><a x:type='p:missing'/></x:template>",
            "XTSE1520",
        ),
        (
            "<x:template match='/'><x:element name='n' type='xs:int' validation='strip'/></x:template>",
            "XTSE1505",
        ),
        (
            "<x:template match='/'><x:attribute name='k' type='xs:int'>bad</x:attribute></x:template>",
            "XTTE1540",
        ),
        (
            "<x:template match='/'><x:document validation='strict'><a/><b/></x:document></x:template>",
            "XTTE1550",
        ),
    ] {
        assert_eq!(serialized(body).unwrap_err().code, code, "{body}");
    }
}

#[test]
fn schema_resolver_links_relative_includes_and_typed_attributes() {
    let code = sheet(
        r#"<x:import-schema schema-location="models/root.xsd"/>
    <x:template match="/">
       <x:variable name="v" as="element()"><r x:validation="preserve">
          <x:attribute name="id" validation="strict">004</x:attribute>
          <x:element name="n" type="small">2</x:element>
       </r></x:variable>
       <result sum="{$v/n + $v/@id}" typed="{data($v/@id) instance of xs:int}"/>
    </x:template>"#,
    );
    let compile = |xml: &str| {
        Compiler::compile_with_resolver(xml, Default::default(), |uri| {
            Some(match uri{
        "models/root.xsd"=>r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:include schemaLocation="types.xsd"/><xs:attribute name="id" type="xs:int"/></xs:schema>"#,
        "models/types.xsd"=>r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:simpleType name="small"><xs:restriction base="xs:int"><xs:maxInclusive value="5"/></xs:restriction></xs:simpleType></xs:schema>"#,
        _=>return None,
    }.into())
        })
    };
    let doc = Document::from_xml("<doc/>").unwrap();
    let exe = compile(&code).unwrap();
    assert_eq!(
        run(&exe, &doc, Options::default()),
        r#"<result sum="6" typed="true"/>"#
    );
    let bad = compile(&code.replace(">2<", ">6<")).unwrap();
    assert_eq!(
        bad.transform(Node::stored(&doc, 0).unwrap(), Options::default())
            .unwrap_err()
            .code,
        "XTTE1540"
    );
}

#[test]
fn validation_reports_missing_invalid_and_namespace_sensitive_types() {
    let schema = r#"<x:import-schema><xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:element name="n" type="xs:integer"/>
      <xs:attribute name="n" type="xs:integer"/>
    </xs:schema></x:import-schema>"#;
    for (body, code) in [
        ("<missing x:validation='strict'/>", "XTTE1512"),
        ("<n x:validation='lax'>invalid</n>", "XTTE1515"),
        (
            "<a><x:attribute name='n' validation='lax'>bad</x:attribute></a>",
            "XTTE1515",
        ),
        (
            "<a><x:attribute name='v' type='xs:QName'>p:name</x:attribute></a>",
            "XTTE1545",
        ),
    ] {
        let xml = format!("{schema}<x:template match='/'>{body}</x:template>");
        assert_eq!(serialized(&xml).unwrap_err().code, code);
    }
}

#[test]
fn document_validation_checks_identity_constraints_at_the_document_boundary() {
    let body = r#"<x:import-schema>
    <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:element name="r"><xs:complexType><xs:sequence><xs:element name="n" maxOccurs="2">
        <xs:complexType><xs:attribute name="ref" type="xs:ID"/></xs:complexType>
      </xs:element></xs:sequence></xs:complexType></xs:element>
    </xs:schema></x:import-schema>
    <x:template match="/"><x:document validation="preserve"><r x:validation="strict"><n ref="a"/><n ref="a"/></r></x:document></x:template>"#;
    check(body, "<doc/>", r#"<r><n ref="a"/><n ref="a"/></r>"#);
    assert_eq!(
        serialized(&body.replace("preserve", "strict"))
            .unwrap_err()
            .code,
        "XTTE1555"
    );
}

#[test]
fn stripping_preserves_id_lookup_but_removes_type_annotations() {
    check(
        r#"<x:template match="/">
      <x:variable name="tree"><a x:validation="strip"><b><x:attribute name="ref" type="xs:ID">id1</x:attribute></b></a></x:variable>
      <out found="{count(id('id1',$tree))}" stripped="{data($tree/a/b/@ref) instance of xs:untypedAtomic}"/>
    </x:template>"#,
        "<r/>",
        r#"<out found="1" stripped="true"/>"#,
    );
}

fn linked(main: &str, modules: &[(&str, &str)]) -> Result<Executable, yax_db::xslt::Error> {
    Compiler::compile_with_resolver(&sheet(main), Default::default(), |uri| {
        modules
            .iter()
            .find(|(path, _)| *path == uri)
            .map(|(_, body)| sheet(body))
    })
}

#[test]
fn import_subtrees_and_next_match_respect_precedence_before_priority() {
    let modules = [
        (
            "left.xsl",
            r#"<x:template match="r" priority="99"><left/></x:template>"#,
        ),
        (
            "sub/right.xsl",
            r#"<x:import href="base.xsl"/><x:include href="rules.xsl"/>"#,
        ),
        (
            "sub/rules.xsl",
            r#"<x:template match="r"><right><x:apply-imports><x:with-param name="v" select="@id"/></x:apply-imports></right></x:template>"#,
        ),
        (
            "sub/base.xsl",
            r#"<x:template match="r"><x:param name="v"/><base v="{$v}"><x:apply-imports/></base></x:template>"#,
        ),
    ];
    let exe = linked(
        r#"<x:import href="left.xsl"/><x:import href="sub/right.xsl"/>
    <x:template match="r" priority="-3"><top><x:next-match/></top></x:template>
    <x:template match="r" priority="-4"><second><x:apply-imports/></second></x:template>"#,
        &modules,
    )
    .unwrap();
    let doc = Document::from_xml("<r id='7'>text</r>").unwrap();
    for scan in [false, true] {
        assert_eq!(
            run(
                &exe,
                &doc,
                Options {
                    scan,
                    ..Default::default()
                }
            ),
            r#"<top><second><right><base v="7">text</base></right></second></top>"#
        );
    }
}

#[test]
fn imported_declarations_merge_and_include_conflicts_are_static() {
    let lower = r#"<x:variable name="v" select="'low'"/><x:output method="xml"/>
    <x:attribute-set name="s"><x:attribute name="k">old</x:attribute><x:attribute name="a">1</x:attribute></x:attribute-set>
    <x:namespace-alias xmlns:l="urn:low" stylesheet-prefix="p" result-prefix="l"/>
    <x:template name="n">low</x:template>
    <x:template match="/"><p:r x:use-attribute-sets="s"><x:value-of select="$v"/><x:call-template name="n"/></p:r></x:template>"#;
    let modules = [("lib", lower)];
    let exe = linked(
        r#"<x:import href="lib"/>
    <x:variable name="v" select="'high'"/><x:output method="text"/>
    <x:template name="n">!</x:template>
    <x:attribute-set name="s"><x:attribute name="k">new</x:attribute></x:attribute-set>
    <x:namespace-alias xmlns:h="urn:high" stylesheet-prefix="p" result-prefix="h"/>"#,
        &modules,
    )
    .unwrap();
    let doc = Document::from_xml("<r/>").unwrap();
    assert_eq!(
        run(&exe, &doc, Options::default()),
        r#"<h:r xmlns:h="urn:high" k="new" a="1">high!</h:r>"#
    );
    assert_eq!(
        exe.transform_serialized(Node::stored(&doc, 0).unwrap(), Options::default())
            .unwrap(),
        "high!"
    );
    assert_eq!(
        linked("<x:include href='lib'/><x:template name='n'/>", &modules)
            .unwrap_err()
            .code,
        "XTSE0660"
    );
    for (kind, code) in [("import", "XTSE0210"), ("include", "XTSE0180")] {
        let body = format!("<x:{kind} href='loop'/>");
        assert_eq!(linked(&body, &[("loop", &body)]).unwrap_err().code, code);
    }
    assert_eq!(
        linked("<x:include href='missing'/>", &[]).unwrap_err().code,
        "XTSE0165"
    );
}

#[test]
fn schema_patterns_match_typed_documents_elements_and_attributes() {
    check(
        r#"<x:import-schema><xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:attribute name="id" type="xs:int"/>
      <xs:element name="r"><xs:complexType><xs:sequence><xs:element name="n" type="xs:int"/></xs:sequence>
      <xs:attribute ref="id"/></xs:complexType></xs:element>
    </xs:schema></x:import-schema>
    <x:template match="/"><x:variable name="d" as="document-node()"><x:document validation="strict"><r id="1"><n>2</n></r></x:document></x:variable>
    <x:apply-templates select="$d" mode="m"/></x:template>
    <x:template mode="m" match="document-node(schema-element(r))"><doc><x:apply-templates mode="m"/></doc></x:template>
    <x:template mode="m" match="schema-element(r)"><x:apply-templates select="@*|*" mode="m"/></x:template>
    <x:template mode="m" match="schema-attribute(id)"><id/></x:template>
    <x:template mode="m" match="element(n, xs:integer)"><number/></x:template>
    <x:template mode="m" match="n|r|@id"><wrong/></x:template>"#,
        "<input/>",
        "<doc><id/><number/></doc>",
    );
}

#[test]
fn rule_continuations_work_for_union_branches_and_atomic_items() {
    check(
        r#"<x:template match="/"><x:apply-templates select="r,1,2"/></x:template>
        <x:template match="r[@a] | r[@b]">r<x:next-match/></x:template>
        <x:template match=".[. instance of xs:integer]" priority="1">i<x:next-match/></x:template>"#,
        "<r a='a' b='b'/>",
        "rri1i2",
    );
    let exe=linked(r#"<x:import href="low"/><x:template match="/"><x:apply-templates select="1 to 3"/></x:template>
        <x:template match=".[. ge 2]">H<x:apply-imports/></x:template>"#,
        &[("low",r#"<x:template match=".[. ge 1]">L<x:apply-imports/></x:template>"#)]).unwrap();
    let doc = Document::from_xml("<r/>").unwrap();
    assert_eq!(run(&exe, &doc, Options::default()), "L1HL2HL3");
    assert_eq!(
        serialized(
            "<x:template match='/'><x:for-each select='r'><x:next-match/></x:for-each></x:template>"
        )
        .unwrap_err()
        .code,
        "XTDE0560"
    );
}

#[test]
fn embedded_module_resolves_its_own_relative_references() {
    let exe = Compiler::compile_with_resolver(
        &sheet("<x:include href='folder/wrapper.xml#part'/>"),
        Default::default(),
        |uri| match uri {
            "folder/wrapper.xml" => Some(format!(
                "<wrapper>{}</wrapper>",
                sheet("<x:include href='rules.xsl'/>").replace(
                    "version=\"3.0\"",
                    "version=\"3.0\" xml:id='part' xml:base='nested/'"
                )
            )),
            "folder/nested/rules.xsl" => Some(sheet("<x:template match='/'><ok/></x:template>")),
            _ => None,
        },
    )
    .unwrap();
    assert_eq!(
        run(
            &exe,
            &Document::from_xml("<r/>").unwrap(),
            Options::default()
        ),
        "<ok/>"
    );
}

#[test]
fn schema_precedence_is_shared_across_stylesheet_modules() {
    let base = r#"<x:import-schema><xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="n" type="xs:string"/></xs:schema></x:import-schema>
        <x:template match="schema-element(n)"><ok value="{data(.) instance of xs:int}"/></x:template>"#;
    let main = r#"<x:import href="base"/><x:import-schema><xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="n" type="xs:int"/></xs:schema></x:import-schema>
        <x:template match="/"><x:variable name="value" as="element()"><n x:validation="strict">1</n></x:variable><x:apply-templates select="$value"/></x:template>"#;
    let exe = linked(main, &[("base", base)]).unwrap();
    assert_eq!(
        run(
            &exe,
            &Document::from_xml("<doc/>").unwrap(),
            Options::default()
        ),
        r#"<ok value="true"/>"#
    );
}

#[test]
fn explicit_union_priority_represents_one_rule() {
    check(
        r#"<x:template match="r|element(r)" priority="1"><once/><x:next-match/></x:template>
             <x:template match="r"><last/></x:template>"#,
        "<r/>",
        "<once/><last/>",
    );
    for pattern in [". | r", "r | .[true()]", "(.[true()])"] {
        let style = sheet(&format!("<x:template match='{pattern}'/>"));
        assert_eq!(Compiler::compile(&style).unwrap_err().code, "XTSE0340");
    }
}

#[test]
fn stylesheet_functions_recurse_and_keep_globals_separate_from_callers() {
    check(
        r#"
    <x:variable name="label" select="'global'"/>
    <x:template match="/"><x:variable name="label" select="'local'"/>
        <out value="{p:even(12)}" text="{p:label()}"/>
    </x:template>
    <x:function name="p:even" as="xs:boolean" xmlns:xs="http://www.w3.org/2001/XMLSchema">
        <x:param name="n" as="xs:integer"/>
        <x:sequence select="if ($n = 0) then true() else p:odd($n - 1)"/>
    </x:function>
    <x:function name="p:odd"><x:param name="n"/><x:sequence select="not(p:even($n))"/></x:function>
    <x:function name="p:label"><x:sequence select="$label"/></x:function>"#,
        "<r/>",
        r#"<out value="true" text="global"/>"#,
    );
}

#[test]
fn stylesheet_functions_support_lookup_references_and_patterns() {
    check(
        r#"
    <x:function name="p:keep"><x:param name="n"/><x:sequence select="$n/@id = '1'"/></x:function>
    <x:function name="p:double"><x:param name="n"/><x:sequence select="$n * 2"/></x:function>
    <x:template match="a[p:keep(.)]"><out><x:value-of select="for-each((1,2),p:double#1), function-lookup(xs:QName('p:double'),1)(3)" xmlns:xs="http://www.w3.org/2001/XMLSchema"/></out></x:template>"#,
        "<r><a id='1'/><a id='2'/></r>",
        "<out>2 4 6</out>",
    );
}

#[test]
fn stylesheet_function_import_precedence_is_per_arity() {
    let exe = linked(
        r#"<x:import href="lib"/><x:function name="p:f"><high/></x:function>"#,
        &[(
            "lib",
            r#"<x:function name="p:f"><low/></x:function>
            <x:function name="p:f"><x:param name="n"/><other n="{$n}"/></x:function>
            <x:template match="/"><out><x:sequence select="p:f(),p:f(3)"/></out></x:template>"#,
        )],
    )
    .unwrap();
    assert_eq!(
        run(
            &exe,
            &Document::from_xml("<r/>").unwrap(),
            Options::default()
        ),
        r#"<out><high/><other n="3"/></out>"#
    );
}

#[test]
fn stylesheet_function_errors_are_reported_at_the_right_boundary() {
    for (decl, code) in [
        (r#"<x:function name="f"/>"#, "XTSE0740"),
        (
            r#"<x:function name="p:f"/><x:function name="p:f"/>"#,
            "XTSE0770",
        ),
        (
            r#"<x:function name="p:f"><x:param name="a" select="1"/></x:function>"#,
            "XTSE0760",
        ),
        (
            r#"<x:function name="p:f"><x:sequence select="$unbound"/></x:function>"#,
            "XPST0008",
        ),
        (
            r#"<x:function name="p:f"><x:sequence select="p:f(1)"/></x:function>"#,
            "XPST0017",
        ),
    ] {
        assert_eq!(Compiler::compile(&sheet(decl)).unwrap_err().code, code);
    }
    for (decl, call, code) in [
        (
            r#"<x:function name="p:f" as="element()"><x:sequence select="1"/></x:function>"#,
            "p:f()",
            "XTTE0780",
        ),
        (
            r#"<x:function name="p:f"><x:param name="a" as="element()"/></x:function>"#,
            "p:f(1)",
            "XPTY0004",
        ),
        (
            r#"<x:function name="p:f"><x:sequence select="."/></x:function>"#,
            "p:f()",
            "XPDY0002",
        ),
        (
            r#"<x:variable name="v" select="p:f()"/><x:function name="p:f"><x:sequence select="$v"/></x:function>"#,
            "p:f()",
            "XTDE0640",
        ),
    ] {
        let exe = Compiler::compile(&sheet(&format!(
            r#"{decl}<x:template match="/"><x:sequence select="{call}"/></x:template>"#
        )))
        .unwrap();
        let doc = Document::from_xml("<r/>").unwrap();
        assert_eq!(
            exe.transform(Node::stored(&doc, 0).unwrap(), Options::default())
                .unwrap_err()
                .code,
            code
        );
    }
}

#[test]
fn stylesheet_function_cache_preserves_node_identity_and_recursive_results() {
    check(
        r#"
        <x:function name="p:node" new-each-time="no"><x:param name="v"/><n v="{$v}"/></x:function>
        <x:function name="p:fib" cache="yes"><x:param name="n"/>
            <x:sequence select="if ($n lt 2) then $n else p:fib($n - 1) + p:fib($n - 2)"/>
        </x:function>
        <x:template match="/"><out same="{p:node(1) is p:node(1)}" different="{p:node(1) is p:node(2)}"><x:value-of select="p:fib(40)"/></out></x:template>"#,
        "<r/>",
        r#"<out same="true" different="false">102334155</out>"#,
    );
}

#[test]
fn stylesheet_function_availability_checks_expanded_names_and_arity() {
    check(
        r#"<x:function name="p:f"><x:param name="a"/></x:function>
        <x:template match="/"><out><x:value-of select="function-available('p:f'),function-available('p:f',0),function-available('Q{urn:input}f',1),function-available('count',1),function-available('p:missing')"/></out></x:template>"#,
        "<r/>",
        "<out>true false true true false</out>",
    );
}

#[test]
fn keys_combine_declarations_and_return_unique_nodes_in_document_order() {
    check(
        r#"
        <x:key name="p:tags" match="a|b" use="(@id, @alt)"/>
        <x:key name="p:tags" match="a"><x:sequence select="@id"/></x:key>
        <x:template match="/">
          <out all="{key('Q{urn:input}tags', ('y','x','x'))/@n}"
               part="{key('p:tags','x',r/s)/@n}"
               self="{key('p:tags','x',r/a)/@n}"/>
        </x:template>"#,
        "<r><a id='x' n='1'/><s><b id='y' alt='x' n='2'/><a id='y' n='3'/></s></r>",
        r#"<out all="1 2 3" part="2" self="1"/>"#,
    );
}

#[test]
fn keys_respect_composite_order_empty_tuples_and_collations() {
    check(
        r#"
        <x:key name="pair" match="a" composite="yes" use="(@a,@b)"
          collation="http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive"/>
        <x:key name="single" match="a" use="@a"/>
        <x:template match="/">
          <out a="{key('pair',('A','b'))/@n}" b="{key('pair',())/@n}"
            c="{count(key('single',()))}" d="{count(key('pair','A'))}"/>
        </x:template>"#,
        "<r><a a='a' b='B' n='1'/><a a='b' b='a' n='2'/><a n='3'/></r>",
        r#"<out a="1" b="3" c="0" d="0"/>"#,
    );
}

#[test]
fn key_patterns_and_dependent_keys_see_globals_and_the_correct_tree() {
    check(
        r#"
        <x:variable name="target" select="'x'"/>
        <x:key name="first" match="a" use="@id"/>
        <x:key name="second" match="key('first',$target)" use="number(@n)"/>
        <x:template match="/">
            <x:variable name="temp"><a id="x" n="2"><b>temporary</b></a></x:variable>
            <out><x:apply-templates select="key('second',2,$temp)/b, key('second',2)/b"/></out>
        </x:template>
        <x:template match="key('first','x')/b"><v><x:value-of select="."/></v></x:template>"#,
        "<r><a id='x' n='2'><b>original</b></a><a id='z' n='2'><b>other</b></a></r>",
        "<out><v>temporary</v><v>original</v></out>",
    );
}

#[test]
fn keys_merge_across_imports_and_support_dynamic_invocation() {
    let exe = linked(
        r#"<x:import href="lib"/><x:key name="k" match="b" use="@id"/>
        <x:template match="/"><x:variable name="lookup" select="key#2"/>
        <out n="{$lookup('k','1')/@n}" a="{function-available('key',3)}"/></x:template>"#,
        &[("lib", r#"<x:key name="k" match="a" use="@id"/>"#)],
    )
    .unwrap();
    for xml in [
        "<r><a id='1' n='a'/><b id='1' n='b'/></r>",
        "<r><b id='1' n='a'/><a id='1' n='b'/></r>",
    ] {
        assert_eq!(
            run(&exe, &Document::from_xml(xml).unwrap(), Options::default()),
            r#"<out n="a b" a="true"/>"#
        );
    }
}

#[test]
fn key_errors_distinguish_invalid_declarations_cycles_and_bad_contexts() {
    for (decl, code) in [
        (r#"<x:key name="bad::name" match="a" use="."/>"#, "XTSE0020"),
        (r#"<x:template match="key('k', 40+2)//a"/>"#, "XTSE0340"),
        (r#"<x:key name="k" match="a"/>"#, "XTSE1205"),
        (
            r#"<x:key name="k" match="a" use="."><x:template match="/"/></x:key>"#,
            "XTSE0010",
        ),
        (
            r#"<x:key name="k" match="a" use="."/><x:key name="k" match="a" use="." collation="http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive"/>"#,
            "XTSE1220",
        ),
        (r#"<x:key name="k" match="a" use=".">x</x:key>"#, "XTSE1205"),
        (
            r#"<x:key name="k" match="a" use="." collation="urn:missing"/>"#,
            "XTSE1210",
        ),
        (
            r#"<x:key name="k" match="a" use="."/><x:key name="k" match="b" use="." composite="yes"/>"#,
            "XTSE1222",
        ),
        (r#"<x:key name="k" match="a" use="$missing"/>"#, "XPST0008"),
    ] {
        assert_eq!(Compiler::compile(&sheet(decl)).unwrap_err().code, code);
    }
    for (body, code) in [
        (r#"<x:sequence select="key('missing','v')"/>"#, "XTDE1260"),
        (r#"<x:sequence select="key('k','v')"/>"#, "XTDE0640"),
        (
            r#"<x:for-each select="1"><x:sequence select="key('k','v')"/></x:for-each>"#,
            "XTDE1270",
        ),
    ] {
        let style = format!(
            r#"<x:key name="k" match="a" use="key('k','v')"/>
            <x:template match="/">{body}</x:template>"#
        );
        let exe = Compiler::compile(&sheet(&style)).unwrap();
        let doc = Document::from_xml("<a/>").unwrap();
        assert_eq!(
            exe.transform(Node::stored(&doc, 0).unwrap(), Options::default())
                .unwrap_err()
                .code,
            code
        );
    }
}

#[test]
fn key_attribute_postings_keep_node_identity_and_typed_values() {
    check(
        r#"
        <x:key name="numeric" match="@id" use="number(.)"/>
        <x:key name="string" match="@id" use="."/>
        <x:template match="/">
            <out attr="{key('numeric',2)[1] is r/a[1]/@id}"
                string="{count(key('string','2'))}" number="{count(key('numeric',2))}"
                typed="{count(key('numeric','2'))}" restricted="{count(key('numeric',2,r/a[1]))}"/>
        </x:template>"#,
        "<r><a id='02'/><a id='2'/></r>",
        r#"<out attr="true" string="1" number="2" typed="0" restricted="1"/>"#,
    );
}

#[test]
fn whitespace_rules_respect_priority_namespace_and_declaration_order() {
    check(
        r#"
        <x:strip-space elements="*"/>
        <x:preserve-space elements="p:*"/>
        <x:strip-space elements="*:a"/>
        <x:preserve-space elements="Q{}a Q{urn:input}b"/>
        <x:strip-space elements="c" xpath-default-namespace="urn:input"/>
        <x:template match="/"><out><x:for-each select="r/*"><x:value-of select="count(text())"/></x:for-each></out></x:template>"#,
        "<r xmlns:p='urn:input'><a> </a><p:a> </p:a><p:b> </p:b><p:c> </p:c><p:d> </p:d><z> </z></r>",
        "<out>101010</out>",
    );
}

#[test]
fn whitespace_strips_only_xml_whitespace_and_honors_inherited_xml_space() {
    check(
        r#"<x:strip-space elements="*"/>
        <x:template match="/"><out><x:copy-of select="r"/></out></x:template>"#,
        "<r> \n<a xml:space='preserve'> <b> </b><c xml:space='default'> <d> </d> </c> </a>\t<e> x </e><f>\u{a0}</f> <!--c--> <?p test?> </r>",
        "<out><r><a xml:space=\"preserve\"> <b> </b><c xml:space=\"default\"><d/></c> </a><e> x </e><f>\u{a0}</f><!--c--><?p test?></r></out>",
    );
}

#[test]
fn whitespace_imports_conflicts_and_invalid_names() {
    let exe = linked(
        r#"<x:import href="base"/><x:strip-space elements="*"/>
        <x:template match="/"><out n="{count(//text())}"/></x:template>"#,
        &[("base", r#"<x:preserve-space elements="a"/>"#)],
    )
    .unwrap();
    assert_eq!(
        run(
            &exe,
            &Document::from_xml("<a> </a>").unwrap(),
            Options::default()
        ),
        r#"<out n="0"/>"#
    );
    for (body, code) in [
        (
            r#"<x:strip-space elements="p:a"/><x:preserve-space elements="Q{urn:input}a"/>"#,
            "XTSE0270",
        ),
        (r#"<x:strip-space elements="missing:*"/>"#, "XTSE0280"),
        (r#"<x:strip-space elements="*:*"/>"#, "XTSE0020"),
        (r#"<x:strip-space/>"#, "XTSE0010"),
        (
            r#"<x:preserve-space elements="*">x</x:preserve-space>"#,
            "XTSE0260",
        ),
    ] {
        assert_eq!(Compiler::compile(&sheet(body)).unwrap_err().code, code);
    }
}

#[test]
fn whitespace_filtered_source_is_shared_by_globals_keys_and_initial_selection() {
    let exe=Compiler::compile(&sheet(r#"
        <x:strip-space elements="*"/>
        <x:key name="empty" match="a" use="string(.)"/>
        <x:variable name="a" select="/r/a"/>
        <x:template match="a"><out same="{. is $a}" indexed="{. is key('empty','')}" n="{count(text())}"/></x:template>"#)).unwrap();
    let doc = Document::from_xml("<r> <a> </a> </r>").unwrap();
    let result = exe
        .transform_with_parameters(
            Node::stored(&doc, 3),
            Options::default(),
            yax_db::xslt::Parameters {
                global_context: Node::stored(&doc, 0),
                ..Default::default()
            },
        )
        .unwrap();
    let mut xml = vec![];
    result.write_xml(&mut xml).unwrap();
    assert_eq!(
        String::from_utf8(xml).unwrap(),
        r#"<out same="true" indexed="true" n="0"/>"#
    );
    assert_eq!(Node::stored(&doc, 0).unwrap().string_value(), "   ");
}

#[test]
fn whitespace_streaming_keeps_the_root_xml_space_policy() {
    let exe=Compiler::compile(&sheet(r#"<x:strip-space elements="*"/>
        <x:template match="/"><out><x:for-each select="r/a"><v><x:value-of select="."/></v></x:for-each></out></x:template>"#)).unwrap();
    assert!(exe.streams_input(&Options::default()));
    let input = "<r xml:space='preserve'><a> </a><a xml:space='default'> </a></r>";
    let result = exe
        .transform_reader(input.as_bytes(), Options::default())
        .unwrap();
    let mut xml = vec![];
    result.write_xml(&mut xml).unwrap();
    assert_eq!(String::from_utf8(xml).unwrap(), "<out><v> </v><v/></out>");
}

#[test]
fn whitespace_keeps_schema_simple_content_and_remaps_type_annotations() {
    let mut schema = yax_db::schema::SchemaRegistry::default();
    schema
        .load_xsd(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
        <xs:element name="r"><xs:complexType><xs:sequence>
        <xs:element name="a" type="xs:string"/><xs:element name="n" type="xs:int"/>
        </xs:sequence></xs:complexType></xs:element></xs:schema>"#,
        )
        .unwrap();
    let doc = Document::from_xml("<r> <a> </a> <n>42</n> </r>").unwrap();
    let exe=Compiler::compile(&sheet(r#"<x:strip-space elements="*"/>
        <x:template match="/"><out spaces="{count(//text())}" typed="{data(r/n) instance of xs:int}"><x:value-of select="r/a"/></out></x:template>"#)).unwrap();
    let result = exe
        .transform(
            schema.validate(&doc).unwrap().validated_node(0).unwrap(),
            Options::default(),
        )
        .unwrap();
    let mut xml = vec![];
    result.write_xml(&mut xml).unwrap();
    assert_eq!(
        String::from_utf8(xml).unwrap(),
        r#"<out spaces="2" typed="true"> </out>"#
    );
}

#[test]
fn whitespace_does_not_strip_constructed_content_or_explicit_result_text() {
    check(
        r#"<x:strip-space elements="doc item" xpath-default-namespace="urn:input"/>
        <x:preserve-space elements="doc item"/>
        <x:template match="/"><x:text>&#10;</x:text><out><x:apply-templates/>
        <x:variable name="v"><p:item><x:text> </x:text></p:item></x:variable>
        <x:value-of select="count($v//text())"/></out></x:template>"#,
        "<doc xmlns='urn:input'> <item>abc</item> </doc>",
        "\n<out>abc1</out>",
    );
}

#[test]
fn numbering_uses_document_order_and_inclusive_from_boundaries() {
    check(
        r#"
        <x:template match="/"><out><x:for-each select="reverse(//s)">
          <v><x:number/><x:text>:</x:text>
             <x:number level="multiple" count="chapter|s" from="chapter" format="A-01"/>
             <x:text>:</x:text><x:number level="any" count="s" from="chapter"/>
          </v>
        </x:for-each></out></x:template>"#,
        "<r><chapter><s/><s><s/></s></chapter><chapter><s/></chapter></r>",
        "<out><v>1:B-01:1</v><v>1:A-02-01:3</v><v>2:A-02:2</v><v>1:A-01:1</v></out>",
    );
}

#[test]
fn numbering_explicit_select_patterns_see_locals_and_ignore_unrelated_names() {
    check(
        r#"<x:template match="/"><out><x:variable name="k" select="'x'"/>
        <x:number select="r/p:a[last()]"/><x:text>:</x:text>
        <x:number select="r/p:a[last()]" count="p:a[@k=$k]"/><x:text>:</x:text>
        <x:number level="any" select="r/p:a[last()]" count="processing-instruction('p')"/>
        <x:text>:</x:text><x:number select="r/a" count="missing"/>
    </out></x:template>"#,
        "<r xmlns:p='urn:input' xmlns:q='urn:input'><?p a?><?z b?><p:a k='x'/><a/><q:a k='y'/><p:a k='x'/></r>",
        "<out>3:2:1:</out>",
    );
}

#[test]
fn numbering_pictures_rebase_values_and_repeat_the_last_token() {
    check(
        r#"<x:template match="/"><out>
        <x:variable name="fmt" select="'(A-001[i])'"/>
        <x:number value="5, 12.5, 7, 8" format="{$fmt}"/>
        <x:text>:</x:text><x:number value="1 to 4" start-at="0 3" format="1/1"/>
        <x:text>:</x:text><x:number value="123456789012345678901234567890" grouping-size="3" grouping-separator=","/>
        <x:text>:</x:text><x:number value="42" format="٠٠١"/>
        <x:text>:</x:text><x:number value="21" ordinal="yes"/>
        <x:text>:</x:text><x:number value="3" format="Ww" lang="en"/>
        </out></x:template>"#,
        "<r/>",
        "<out>(E-013[vii[viii]):0/4/5/6:123,456,789,012,345,678,901,234,567,890:٠٤٢:21st:Three</out>",
    );
}

#[test]
fn numbering_reports_invalid_attributes_and_dynamic_values() {
    for (attrs, code) in [
        ("value='1' level='single'", "XTSE0975"),
        ("level='other'", "XTSE0020"),
        ("start-at='1..2'", "XTSE0020"),
        ("count='a[@id=$bad]'", "XPST0008"),
        ("count='processing-instruction(p:bad)'", "XTSE0340"),
        ("count='*[empty(current-group())]'", "XTSE1060"),
        ("from='*[empty(current-grouping-key())]'", "XTSE1070"),
        ("format='{$bad}'", "XPST0008"),
    ] {
        let style = sheet(&format!(
            "<x:template match='/'><x:number {attrs}/></x:template>"
        ));
        assert_eq!(Compiler::compile(&style).unwrap_err().code, code);
    }
    for (instruction, code) in [
        ("<x:number value='-1'/>", "XTDE0980"),
        ("<x:number value=\"'invalid'\"/>", "XTDE0980"),
        ("<x:number select='()'/>", "XTTE1000"),
        (
            "<x:for-each select='1'><x:number/></x:for-each>",
            "XTTE0990",
        ),
        ("<x:number value='1' start-at=\"{'bad'}\"/>", "XTDE0030"),
        ("<x:number value='1' lang='42'/>", "XTDE0030"),
    ] {
        let style = sheet(&format!("<x:template match='/'>{instruction}</x:template>"));
        let exe = Compiler::compile(&style).unwrap();
        let doc = Document::from_xml("<r/>").unwrap();
        assert_eq!(
            exe.transform(Node::stored(&doc, 0).unwrap(), Options::default())
                .unwrap_err()
                .code,
            code
        );
    }
}

#[test]
fn numbering_unicode_series_and_dynamic_offsets() {
    check(
        r#"<x:template match="/"><out>
        <x:number value="0, 20, 21, 35, 36, 50, 51" format="①"/>
        <x:text>:</x:text><x:number value="25,26" format="α"/>
        <x:text>:</x:text><x:number value="1233" start-at="{r/@start}"
          grouping-separator="{r/@sep}" grouping-size="{r/@size}"/>
        </out></x:template>"#,
        "<r start='2' sep='_' size='2'/>",
        "<out>⓪.⑳.㉑.㉟.㊱.㊿.51:ω.αα:12_34</out>",
    );
}

#[test]
fn result_documents_are_isolated_and_resolved_against_the_base_output_uri() {
    let style = sheet(
        r#"
        <x:output omit-xml-declaration="yes"/>
        <x:output name="p:plain" method="text"/>
        <x:template match="/">
          <main><x:for-each select="1 to 2">
            <x:variable name="fmt" select="'p:plain'"/>
            <x:result-document href="reports/{.}.txt" format="{$fmt}">
              <row><x:value-of select="current-output-uri()"/></row>
              <x:result-document href="copy-{.}.xml"><n><x:value-of select="."/></n></x:result-document>
            </x:result-document>
            <x:value-of select="."/>
          </x:for-each></main>
        </x:template>"#,
    );
    let exe = Compiler::compile(&style).unwrap();
    let doc = Document::from_xml("<r/>").unwrap();
    for scan in [false, true] {
        let results = exe
            .transform_results(
                Node::stored(&doc, 0),
                Options {
                    scan,
                    ..Default::default()
                },
                Default::default(),
                None,
                Some("file:///tmp/out/index.xml"),
            )
            .unwrap();
        assert_eq!(results.principal.serialize().unwrap(), "<main>12</main>");
        assert_eq!(results.secondary.len(), 4);
        for n in 1..=2 {
            let uri = format!("file:///tmp/out/reports/{n}.txt");
            assert_eq!(results.secondary[&uri].serialize().unwrap(), uri);
            assert_eq!(
                results.secondary[&format!("file:///tmp/out/copy-{n}.xml")]
                    .serialize_bytes()
                    .unwrap(),
                format!("<n>{n}</n>").into_bytes()
            );
        }
    }
}

#[test]
fn result_document_overrides_principal_serialization_and_supports_raw_sequences() {
    assert_eq!(serialized(r#"<x:output method="xml"/><x:template match="/">
      <x:result-document method="text" item-separator="{'|'}"><x:sequence select="1 to 3"/></x:result-document>
    </x:template>"#).unwrap(),"1|2|3");
    let exe=Compiler::compile(&sheet(r#"<x:template match="/">
      <x:result-document href="data.json" method="json"><x:sequence select="map{'n':42}"/></x:result-document>
    </x:template>"#)).unwrap();
    let doc = Document::from_xml("<r/>").unwrap();
    let delivery = exe
        .transform_results(
            Node::stored(&doc, 0),
            Default::default(),
            Default::default(),
            None,
            None,
        )
        .unwrap();
    let json = &delivery.secondary["memory:/data.json"];
    assert_eq!(json.items.len(), 1);
    assert_eq!(json.serialize().unwrap(), r#"{"n":42}"#);
}

#[test]
fn result_document_rejects_duplicate_uris_temporary_output_and_missing_formats() {
    for (body, code) in [
        (
            r#"<x:result-document href="a/../b"/><x:result-document href="b"/>"#,
            "XTDE1490",
        ),
        (
            r#"<x:result-document href="b"><x:result-document href="./b"/></x:result-document>"#,
            "XTDE1490",
        ),
        (
            r#"<main/><x:result-document><other/></x:result-document>"#,
            "XTDE1490",
        ),
        (
            r#"<x:variable name="v"><x:result-document href="temp.xml"/></x:variable><x:sequence select="$v"/>"#,
            "XTDE1480",
        ),
        (r#"<x:result-document format="absent"/>"#, "XTDE1460"),
        (r#"<x:result-document format="{'absent'}"/>"#, "XTDE1460"),
    ] {
        assert_eq!(
            serialized(&format!("<x:template match='/'>{}</x:template>", body))
                .unwrap_err()
                .code,
            code
        );
    }
}

#[test]
fn result_document_dynamic_parameters_and_character_maps_are_local() {
    let exe=Compiler::compile(&sheet(r#"
        <x:character-map name="stars"><x:output-character character="!" string="*"/></x:character-map>
        <x:output omit-xml-declaration="yes"/>
        <x:template match="/">
          <x:variable name="file" select="'settings.xml'"/>
          <x:result-document href="log.txt" parameter-document="{$file}" use-character-maps="stars"><a>Hi!</a></x:result-document>
          <a>Hi!</a>
        </x:template>"#)).unwrap();
    let doc = Document::from_xml("<r/>").unwrap();
    let results=exe.transform_results_with_resolver(Node::stored(&doc,0),Default::default(),Default::default(),None,None,|uri|{
        assert_eq!(uri,"settings.xml");
        Some(r#"<serialization-parameters xmlns="http://www.w3.org/2010/xslt-xquery-serialization"><method value="text"/></serialization-parameters>"#.into())
    }).unwrap();
    assert_eq!(results.principal.serialize().unwrap(), "<a>Hi!</a>");
    assert_eq!(
        results.secondary["memory:/log.txt"].serialize().unwrap(),
        "Hi*"
    );
}

#[test]
fn result_document_in_simple_content_inherits_the_output_state() {
    let body = r#"<x:template match="/"><a><x:attribute name="v">
        <x:result-document href="other"><b/></x:result-document><x:text>ok</x:text>
    </x:attribute></a></x:template>"#;
    check(body, "<r/>", r#"<a v="ok"/>"#);
    assert_eq!(
        serialized(&body.replace("<x:attribute ", "<x:attribute version='2.0' "))
            .unwrap_err()
            .code,
        "XTDE1480"
    );
}

#[test]
fn messages_keep_markup_order_and_focus_without_changing_output() {
    let exe=Compiler::compile(&sheet(r#"
        <x:template match="/">
          <out><x:for-each select="r/a">
            <x:variable name="i" select="position()"/>
            <x:message select="'row', $i" error-code="p:row{$i}"><v><x:value-of select="."/></v><x:comment>ok</x:comment></x:message>
          </x:for-each><x:attribute name="done">yes</x:attribute></out>
        </x:template>"#)).unwrap();
    let doc = Document::from_xml("<r><a>A</a><a>B</a></r>").unwrap();
    for scan in [false, true] {
        let result = exe
            .transform_results(
                Node::stored(&doc, 0),
                Options {
                    scan,
                    ..Default::default()
                },
                Default::default(),
                None,
                None,
            )
            .unwrap();
        assert_eq!(result.messages.len(), 2);
        for (i, m) in result.messages.iter().enumerate() {
            assert!(!m.terminate && !m.assertion);
            assert_eq!(m.code.uri, "urn:input");
            assert_eq!(m.code.local, format!("row{}", i + 1));
            let mut xml = vec![];
            m.content.write_xml(&mut xml).unwrap();
            assert_eq!(
                String::from_utf8(xml).unwrap(),
                format!("row {}<v>{}</v><!--ok-->", i + 1, ["A", "B"][i])
            );
        }
        assert!(
            result
                .principal
                .serialize()
                .unwrap()
                .ends_with(r#"<out done="yes"/>"#)
        );
    }
}

#[test]
fn termination_retains_prior_diagnostics_and_stops_evaluation() {
    let err = serialized(
        r#"<x:template match="/">
        <x:message>before</x:message>
        <x:message terminate="{true()}" error-code="p:stop"><why>halt</why></x:message>
        <x:message>after</x:message>
    </x:template>"#,
    )
    .unwrap_err();
    assert_eq!(err.code, "Q{urn:input}stop");
    assert_eq!(err.message, "halt");
    assert_eq!(err.messages.len(), 2);
    assert!(err.messages[1].terminate);
    assert_eq!(err.messages[0].content.string_value(), "before");
    for (attrs, code) in [
        ("terminate='nope'", "XTSE0020"),
        ("terminate='{2}'", "XTDE0030"),
        ("terminate='yes'", "XTMM9000"),
    ] {
        assert_eq!(
            serialized(&format!(
                "<x:template match='/'><x:message {attrs}/></x:template>"
            ))
            .unwrap_err()
            .code,
            code
        );
    }
}

#[test]
fn assertions_are_lazy_and_configurable_for_each_run() {
    let exe = Compiler::compile(&sheet(
        r#"
        <x:template match="/">
          <x:assert test="true()" select="error()"/>
          <x:assert test="false()" select="'missing'"><x:text> book</x:text></x:assert>
          <ok/>
        </x:template>"#,
    ))
    .unwrap();
    let doc = Document::from_xml("<r/>").unwrap();
    let err = exe
        .transform(
            Node::stored(&doc, 0).unwrap(),
            Options {
                enable_assertions: true,
                ..Default::default()
            },
        )
        .unwrap_err();
    assert_eq!(err.code, "XTMM9001");
    assert!(err.messages[0].assertion);
    assert_eq!(err.message, "missing book");
    assert_eq!(run(&exe, &doc, Options::default()), "<ok/>");
    check(
        r#"<x:template match="/"><x:assert test="error()" select="error()"/><ok/></x:template>"#,
        "<r/>",
        "<ok/>",
    );
}

#[test]
fn caught_assertion_preserves_messages_and_discards_partial_results() {
    let exe=Compiler::compile(&sheet(r#"
        <x:template match="/" xmlns:err="http://www.w3.org/2005/xqt-errors" exclude-result-prefixes="err">
          <x:try>
            <partial/><x:result-document href="retry.xml"><partial/></x:result-document>
            <x:assert test="false()" error-code="p:oops"><why>problem</why></x:assert>
            <x:catch errors="p:oops"><caught><x:sequence select="$err:value"/></caught>
              <x:result-document href="retry.xml"><ok/></x:result-document>
            </x:catch>
          </x:try>
        </x:template>"#)).unwrap();
    let doc = Document::from_xml("<r/>").unwrap();
    let results = exe
        .transform_results(
            Node::stored(&doc, 0),
            Options {
                enable_assertions: true,
                ..Default::default()
            },
            Default::default(),
            None,
            None,
        )
        .unwrap();
    assert_eq!(results.messages.len(), 1);
    assert!(
        results
            .principal
            .serialize()
            .unwrap()
            .contains("<caught><why>problem</why></caught>")
    );
    assert!(
        results.secondary["memory:/retry.xml"]
            .serialize()
            .unwrap()
            .ends_with("<ok/>")
    );
}

#[test]
fn message_content_uses_bound_resources_and_normalizes_zero_length_text() {
    let exe = Compiler::compile(&sheet(
        r#"<x:template match="/">
        <x:variable name="empty" as="text()"><x:text/></x:variable>
        <x:message select="doc('notice.xml')/notice/text()">
           <x:value-of select="('A', '', 'B', $empty, unparsed-text('end.txt'))" separator="|"/>
        </x:message>
        <x:message use-when="false()" select="error()"/>
        <x:message select="1 idiv 0"/>
        <ok/>
    </x:template>"#,
    ))
    .unwrap();
    let doc = Document::from_xml("<notice>start:</notice>").unwrap();
    let mut params = yax_db::xslt::Parameters::default();
    params
        .documents
        .insert("notice.xml".into(), Node::stored(&doc, 0).unwrap());
    params
        .text_resources
        .insert("end.txt".into(), b"C".to_vec());
    let results = exe
        .transform_results(
            Node::stored(&doc, 0),
            Default::default(),
            params,
            None,
            None,
        )
        .unwrap();
    assert_eq!(results.messages.len(), 2);
    assert_eq!(results.messages[0].content.string_value(), "start:A||B|C");
    assert!(
        results.messages[1]
            .content
            .string_value()
            .contains("FOAR0001")
    );
}

#[test]
fn map_constructors_keep_sequences_nodes_and_empty_values() {
    check(
        r#"
    <x:template match="/" xmlns:map="http://www.w3.org/2005/xpath-functions/map" exclude-result-prefixes="map">
      <x:variable name="source" select="r/a"/>
      <x:variable name="one" as="map(*)"><x:map-entry key="'source'" select="$source"/></x:variable>
      <x:variable name="m" as="map(*)">
        <x:map>
          <x:sequence select="$one, map{'extra': 10}"/>
          <x:map-entry key="'empty'"/>
          <x:map-entry key="'nested'"><x:map><x:map-entry key="'n'" select="42"/></x:map></x:map-entry>
          <x:for-each select="r/a">
            <x:map-entry key="@id">
              <x:variable name="i" select="position()"/>
              <x:fallback><x:sequence select="error()"/></x:fallback>
              <x:sequence select="$i, last(), string(.)"/>
            </x:map-entry>
          </x:for-each>
        </x:map>
      </x:variable>
      <out size="{map:size($m)}" same="{$m?source[1] is $source[1]}" present="{map:contains($m,'empty') and empty($m?empty)}" n="{$m?nested?n}">
        <x:value-of select="$m?b" separator="|"/>
      </out>
    </x:template>"#,
        r#"<r><a id="a">first</a><a id="b">second</a></r>"#,
        r#"<out size="6" same="true" present="true" n="42">2|2|second</out>"#,
    );
}

#[test]
fn map_entries_are_standalone_maps_and_serialize_as_json() {
    assert_eq!(
        serialized(r#"<x:template match="/"><x:map/></x:template>"#)
            .unwrap_err()
            .code,
        "SENR0001"
    );
    assert_eq!(
        serialized(
            r#"<x:output method="json"/><x:template match="/">
      <x:map-entry key="'items'" select="[1,2]"><x:fallback><ignored/></x:fallback></x:map-entry>
    </x:template>"#
        )
        .unwrap(),
        r#"{"items":[1,2]}"#
    );
    assert_eq!(
        serialized(r#"<x:output method="json"/><x:template match="/"><x:map/></x:template>"#)
            .unwrap(),
        "{}"
    );
}

#[test]
fn map_constructors_reject_invalid_content_and_duplicate_keys() {
    for (body, code) in [
        (r#"<x:map-entry select="1"/>"#, "XTSE0010"),
        (
            r#"<x:map-entry key="1" select="2">text</x:map-entry>"#,
            "XTSE3280",
        ),
        (r#"<x:map-entry key="$unknown"/>"#, "XPST0008"),
        (r#"<x:map-entry key="()"/>"#, "XPTY0004"),
        (r#"<x:map-entry key="1,2"/>"#, "XPTY0004"),
        (
            r#"<x:map><x:sequence select="map{}, [1]"/></x:map>"#,
            "XTTE3375",
        ),
        (
            r#"<x:map><x:map-entry key="1"/><x:sequence select="map{1.0e0:'x'}"/></x:map>"#,
            "XTDE3365",
        ),
        (
            r#"<x:map><x:for-each select="1 to 20"><x:map-entry key=". mod 10"/></x:for-each></x:map>"#,
            "XTDE3365",
        ),
        (r#"<out><x:map/></out>"#, "XTDE0450"),
    ] {
        assert_eq!(
            serialized(&format!(
                r#"<x:output method="json"/><x:template match="/">{body}</x:template>"#
            ))
            .unwrap_err()
            .code,
            code,
            "{body}"
        );
    }
}

#[test]
fn iterate_carries_only_parameters_and_updates_simultaneously() {
    check(
        r#"<x:template match="/"><out>
      <x:iterate select="r/a">
        <x:param name="a" select="count(r/a)"/>
        <x:param name="b" select="$a + 5"/>
        <x:param name="fixed" select="'kept'"/>
        <x:on-completion><end a="{$a}" b="{$b}" fixed="{$fixed}"/></x:on-completion>
        <step n="{position()}" size="{last()}" item="{.}" a="{$a}"/>
        <x:variable name="fixed" select="'local'"/>
        <x:next-iteration>
          <x:with-param name="a" select="$b"/>
          <x:with-param name="b" select="$a"/>
        </x:next-iteration>
      </x:iterate>
      <x:iterate select="()"><x:param name="n" select="42"/><x:on-completion select="$n"/></x:iterate>
    </out></x:template>"#,
        "<r><a>A</a><a>B</a></r>",
        r#"<out><step n="1" size="2" item="A" a="2"/><step n="2" size="2" item="B" a="7"/><end a="2" b="7" fixed="kept"/>42</out>"#,
    );
}

#[test]
fn iterate_transfers_through_try_and_breaks_only_the_inner_loop() {
    check(
        r#"<x:template match="/"><out>
      <x:iterate select="1 to 2">
        <x:param name="n" select="0"/>
        <x:on-completion><total n="{$n}"/></x:on-completion>
        <x:iterate select="1 to 3">
          <x:on-completion><unexpected/></x:on-completion>
          <x:try>
            <x:if test=". = 2"><x:sequence select="error()"/></x:if>
            <item n="{.}"/>
            <x:catch><x:break><stop n="{.}"/></x:break></x:catch>
          </x:try>
        </x:iterate>
        <x:try><x:next-iteration><x:with-param name="n" select="$n + ."/></x:next-iteration><x:catch><unexpected/></x:catch></x:try>
      </x:iterate>
      <x:iterate select="1 to 1000000000"><x:break select="."/></x:iterate>
    </out></x:template>"#,
        "<r/>",
        r#"<out><item n="1"/><stop n="2"/><item n="1"/><stop n="2"/><total n="3"/>1</out>"#,
    );
}

#[test]
fn iterate_checks_tail_position_scope_and_absent_focus() {
    for (body, code) in [
        (r#"<x:break/>"#, "XTSE0010"),
        (
            r#"<x:iterate select="1"><x:if test="true()"><x:break/></x:if><after/></x:iterate>"#,
            "XTSE3120",
        ),
        (
            r#"<x:iterate select="1"><x:next-iteration><x:with-param name="missing"/></x:next-iteration></x:iterate>"#,
            "XTSE3130",
        ),
        (
            r#"<x:iterate select="1"><x:param name="n" as="xs:integer"/></x:iterate>"#,
            "XTSE3520",
        ),
        (
            r#"<x:iterate select="1"><x:break select="1">bad</x:break></x:iterate>"#,
            "XTSE3125",
        ),
        (
            r#"<x:iterate select="1"><x:on-completion select="$local"/><x:variable name="local" select="1"/></x:iterate>"#,
            "XPST0008",
        ),
        (
            r#"<x:iterate select="1"><x:on-completion select="."/></x:iterate>"#,
            "XPDY0002",
        ),
    ] {
        assert_eq!(serialized(&format!(r#"<x:template match="/" xmlns:xs="http://www.w3.org/2001/XMLSchema">{body}</x:template>"#)).unwrap_err().code,code,"{body}");
    }
}

#[test]
fn analyze_string_scopes_captures_and_counts_both_kinds_of_substring() {
    check(
        r#"
    <x:template name="capture"><g value="{regex-group(1)}"/></x:template>
    <x:template match="/">
      <x:variable name="pattern" select="'([a-z]+)([0-9]+)?'"/>
      <out>
        <x:analyze-string select="r" regex="{$pattern}" flags="{r/@flags}">
          <x:matching-substring>
            <hit n="{position()}" of="{last()}" whole="{regex-group(0)}" digits="{regex-group(2)}">
              <x:analyze-string select="'x'" regex="(x)">
                <x:matching-substring><x:call-template name="capture"/></x:matching-substring>
              </x:analyze-string>
              <x:call-template name="capture"/>
            </hit>
          </x:matching-substring>
          <x:non-matching-substring><gap n="{position()}" value="{.}" empty="{regex-group(0)}"/></x:non-matching-substring>
          <x:fallback><unused/></x:fallback>
        </x:analyze-string>
        <x:call-template name="capture"/>
      </out>
    </x:template>"#,
        r#"<r flags="i">Ab12🐝Z</r>"#,
        r#"<out><hit n="1" of="3" whole="Ab12" digits="12"><g value="x"/><g value="Ab"/></hit><gap n="2" value="🐝" empty=""/><hit n="3" of="3" whole="Z" digits=""><g value="x"/><g value="Z"/></hit><g value=""/></out>"#,
    );
}

#[test]
fn analyze_string_empty_matches_advance_by_unicode_character() {
    check(
        r#"<x:template match="/"><out>
      <x:analyze-string select="'🦀é'" regex="">
        <x:matching-substring><m pos="{position()}"/></x:matching-substring>
        <x:non-matching-substring><x:value-of select="."/></x:non-matching-substring>
      </x:analyze-string>
      <x:analyze-string select="'(a)'" regex="(a)" flags="q">
        <x:matching-substring><literal text="{.}" missing="{regex-group(1)}"/></x:matching-substring>
      </x:analyze-string>
    </out></x:template>"#,
        "<r/>",
        r#"<out><m pos="1"/>🦀<m pos="3"/>é<m pos="5"/><literal text="(a)" missing=""/></out>"#,
    );
}

#[test]
fn analyze_string_reports_structure_and_dynamic_regex_errors() {
    for (regex, flags, body, code) in [
        ("a", "", "", "XTSE1130"),
        (
            "a",
            "",
            "<x:non-matching-substring/><x:matching-substring/>",
            "XTSE0010",
        ),
        (
            "a",
            "",
            "<x:matching-substring/><x:matching-substring/>",
            "XTSE0010",
        ),
        ("[", "", "<x:matching-substring/>", "XTDE1140"),
        ("a", "z", "<x:matching-substring/>", "XTDE1145"),
    ] {
        assert_eq!(serialized(&format!(r#"<x:template match="/"><x:analyze-string select="'a'" regex="{regex}" flags="{flags}">{body}</x:analyze-string></x:template>"#)).unwrap_err().code,code);
    }
}

#[test]
fn analyze_string_dynamic_calls_have_no_current_captures() {
    check(
        r#"<x:template match="/"><out>
      <x:analyze-string select="'abc'" regex="(abc)">
        <x:matching-substring>
          <x:variable name="ref" select="regex-group#1"/>
          <x:variable name="lookup" select="function-lookup(QName('http://www.w3.org/2005/xpath-functions', 'regex-group'), 1)"/>
          <g direct="{1 => regex-group()}" ref="{$ref(1)}" lookup="{$lookup(1)}" negative="{regex-group(-1)}"/>
        </x:matching-substring>
      </x:analyze-string>
    </out></x:template>"#,
        "<r/>",
        r#"<out><g direct="abc" ref="" lookup="" negative=""/></out>"#,
    );
}

#[test]
fn try_catch_preserves_error_values_and_nested_rethrows() {
    check(
        r#"
      <x:function name="p:fail">
        <x:param name="node"/>
        <x:sequence select="error(QName('urn:input','p:stop'), 'original', ($node, 42))"/>
      </x:function>
      <x:template match="/" xmlns:err="http://www.w3.org/2005/xqt-errors" exclude-result-prefixes="err">
        <out>
          <x:try>
            <x:try select="p:fail(r)">
              <x:catch errors="err:*"><wrong/></x:catch>
              <x:catch errors="*:stop" select="error($err:code, $err:description, $err:value)"/>
            </x:try>
            <x:catch errors="p:other p:stop">
              <caught same="{$err:value[1] is r}" n="{$err:value[2]}" message="{$err:description}" code="{local-name-from-QName($err:code)}"/>
            </x:catch>
            <x:catch><wrong/></x:catch>
          </x:try>
        </out>
      </x:template>"#,
        "<r/>",
        r#"<out><caught same="true" n="42" message="original" code="stop"/></out>"#,
    );
}

#[test]
fn try_catch_distinguishes_partial_output_and_global_failures() {
    check(
        r#"<x:template match="/"><out>
        <x:try><partial/><x:sequence select="1 idiv 0"/><x:catch><caught/></x:catch></x:try>
        <x:try rollback-output="no" select="error()"><x:catch><early/></x:catch></x:try>
        <x:try><x:try rollback-output="no"><partial/><x:sequence select="error()"/><x:catch><wrong/></x:catch></x:try>
          <x:catch errors="*:XTDE3530"><late/></x:catch>
        </x:try>
      </out></x:template>"#,
        "<r/>",
        "<out><caught/><early/><late/></out>",
    );
    let err = serialized(
        r#"<x:variable name="bad" select="1 idiv 0"/><x:template match="/">
      <x:try select="$bad"><x:catch><wrong/></x:catch></x:try>
    </x:template>"#,
    )
    .unwrap_err();
    assert_eq!(err.code, "FOAR0001");
}

#[test]
fn try_catch_reports_module_and_instruction_coordinates() {
    let exe=Compiler::compile_named(&sheet(r#"<x:template match="/" xmlns:err="http://www.w3.org/2005/xqt-errors" exclude-result-prefixes="err">
<x:try>
  <x:sequence select="doc('missing.xml')"/>
  <x:catch><error file="{$err:module}" line="{$err:line-number}" col="{$err:column-number}" resource="{contains($err:description,'missing.xml')}"/></x:catch>
</x:try></x:template>"#),"main.xsl",Default::default(), |_|None).unwrap();
    let doc = Document::from_xml("<r/>").unwrap();
    assert_eq!(
        run(&exe, &doc, Options::default()),
        r#"<error file="main.xsl" line="3" col="3" resource="true"/>"#
    );
}

#[test]
fn try_catch_validates_syntax_even_in_unselected_handlers() {
    for (body, code) in [
        (r#"<x:try/>"#, "XTSE0010"),
        (r#"<x:try select="1"><bad/><x:catch/></x:try>"#, "XTSE3140"),
        (
            r#"<x:try select="1"><x:catch select="2"><bad/></x:catch></x:try>"#,
            "XTSE3150",
        ),
        (
            r#"<x:try select="1"><x:catch errors="bad*"/></x:try>"#,
            "XTSE0020",
        ),
        (
            r#"<x:try select="1"><x:catch select="$missing"/></x:try>"#,
            "XPST0008",
        ),
    ] {
        assert_eq!(
            Compiler::compile(&sheet(&format!(
                r#"<x:template match="/">{body}</x:template>"#
            )))
            .unwrap_err()
            .code,
            code
        );
    }
}

#[test]
fn evaluate_reuses_static_context_without_capturing_parameters_or_focus() {
    check(
        r#"<x:template match="/"><out>
        <x:for-each select="r/n">
          <v><x:evaluate xpath="'concat($v, ., position(), last())'" context-item="." as="xs:string" xmlns:xs="http://www.w3.org/2001/XMLSchema">
            <x:with-param name="v" select="position()"/>
          </x:evaluate></v>
        </x:for-each>
      </out></x:template>"#,
        "<r><n>A</n><n>B</n></r>",
        "<out><v>1A11</v><v>2B11</v></out>",
    );
}

#[test]
fn evaluate_uses_supplied_namespaces_and_map_parameters() {
    check(
        r#"<x:template match="/"><out><x:for-each select="r/n">
        <x:evaluate xpath="'concat($v, count(p:a))'" context-item="." namespace-context="."
          with-params="map{QName('', 'v'):'m'}">
          <x:with-param name="v" select="'child'"/>
        </x:evaluate>
    </x:for-each></out></x:template>"#,
        r#"<r xmlns:q="urn:q"><n xmlns:p="urn:q"><q:a/></n><n xmlns:p="urn:r"><q:a/></n></r>"#,
        "<out>m1 m0</out>",
    );
}

#[test]
fn evaluate_isolates_variables_and_reports_catchable_errors() {
    for (expr, code) in [
        ("$secret", "XPST0008"),
        (".", "XPDY0002"),
        ("1 +", "XTDE3160"),
        ("1 div 0", "FOAR0001"),
    ] {
        let body = format!(
            r#"<x:variable name="secret" select="42"/><x:template match="/"><x:evaluate xpath="'{expr}'"/></x:template>"#
        );
        assert_eq!(serialized(&body).unwrap_err().code, code);
    }
    check(
        r#"<x:template match="/"><x:try><x:evaluate xpath="'1 +'"/><x:catch errors="err:XTDE3160" xmlns:err="http://www.w3.org/2005/xqt-errors">caught</x:catch></x:try></x:template>"#,
        "<r/>",
        "caught",
    );
}

#[test]
fn evaluate_disabled_uses_fallback_without_running_xpath() {
    let exe=Compiler::compile(&sheet(r#"<x:template match="/"><out enabled="{element-available('x:evaluate')}"><x:evaluate xpath="error()"><x:fallback>disabled</x:fallback></x:evaluate></out></x:template>"#)).unwrap();
    assert_eq!(
        run(
            &exe,
            &Document::from_xml("<r/>").unwrap(),
            Options {
                disable_evaluation: true,
                ..Default::default()
            }
        ),
        r#"<out enabled="false">disabled</out>"#
    );
}

#[test]
fn evaluate_converts_results_and_inherits_decimal_formats() {
    check(
        r#"<x:decimal-format name="p:f" decimal-separator=","/>
      <x:decimal-format name="p:f" grouping-separator="."/>
      <x:template match="/"><out>
        <x:evaluate xpath="'r/@v'" context-item="." as="xs:integer" xmlns:xs="http://www.w3.org/2001/XMLSchema"/>
        <x:evaluate xpath="&quot;format-number(1.5, '0,00', 'p:f')&quot;"/>
      </out></x:template>"#,
        r#"<r v="003"/>"#,
        "<out>3 1,50</out>",
    );
}

#[test]
fn evaluate_only_exposes_public_stylesheet_functions() {
    check(
        r#"<x:function name="p:hidden" visibility="private"><x:sequence select="5"/></x:function>
        <x:function name="p:visible" visibility="public"><x:sequence select="p:hidden() + 1"/></x:function>
        <x:template match="/"><out><x:evaluate xpath="'p:visible()'"/>
        <x:try><x:evaluate xpath="'p:hidden()'"/><x:catch errors="err:XTDE3160" xmlns:err="http://www.w3.org/2005/xqt-errors">private</x:catch></x:try></out></x:template>"#,
        "<r/>",
        "<out>6private</out>",
    );
}

#[test]
fn use_when_prunes_before_validation_linking_and_module_resolution() {
    let style = sheet(
        r#"
      <x:import use-when="false()" href="missing.xsl"/>
      <x:include use-when="false()" _href="{error()}"/>
      <x:output use-when="false()" method="bad"/>
      <x:template match="/" use-when="false()"><x:unknown use-when="invalid///xpath"/></x:template>
      <x:template match="/">
        <out use-when="literal" x:use-when="true()">
          <skip x:use-when="false()"><x:sequence select="invalid///xpath"/></skip>
          <x:value-of use-when="false()" select="$undefined"/>
          <x:sequence select="'ok'"/>
        </out>
      </x:template>"#,
    );
    let exe =
        Compiler::compile_with_resolver(&style, Default::default(), |_| panic!("excluded module"))
            .unwrap();
    assert_eq!(
        run(
            &exe,
            &Document::from_xml("<r/>").unwrap(),
            Options::default()
        ),
        r#"<out use-when="literal">ok</out>"#
    );
}

#[test]
fn shadow_attributes_follow_static_bindings_across_includes() {
    let style = sheet(
        r#"<x:param static="yes" name="module" select="'unused'"/>
        <x:include href="missing.xsl" _href="{$module}.xsl"/>
        <x:template match="/" _use-when="{$enabled}()" use-when="invalid///xpath">
            <out _ordinary="unchanged"><x:value-of _select="{$expr}" select="invalid///xpath"/></out>
        </x:template>"#,
    );
    let exe = Compiler::compile_with_resolver(
        &style,
        [(
            QName {
                uri: String::new(),
                local: "module".into(),
            },
            vec![yax_db::query::Atomic::String("values".into())],
        )]
        .into(),
        |uri| {
            assert_eq!(uri, "values.xsl");
            Some(sheet(
                r#"<x:variable name="enabled" _static="yes" select="true()"/>
            <x:variable name="expr" static="yes" select="'2 + 3'"/>"#,
            ))
        },
    )
    .unwrap();
    assert_eq!(
        run(
            &exe,
            &Document::from_xml("<r/>").unwrap(),
            Options::default()
        ),
        r#"<out _ordinary="unchanged">5</out>"#
    );
}

#[test]
fn use_when_has_no_dynamic_focus_or_nonstatic_variables() {
    for (body, code) in [
        (r#"<x:template match="/" use-when="."/>"#, "XPDY0002"),
        (
            r#"<x:variable name="v" select="true()"/><x:template match="/" use-when="$v"/>"#,
            "XPST0008",
        ),
        (r#"<x:template match="/" use-when="1, 2"/>"#, "FORG0006"),
        (
            r#"<x:template match="/"><x:value-of x:use-when="false()" select="1"/></x:template>"#,
            "XTSE0090",
        ),
    ] {
        assert_eq!(Compiler::compile(&sheet(body)).unwrap_err().code, code);
    }
}

#[test]
fn use_when_retains_root_attributes_and_checks_import_precedence() {
    let root = r#"<x:stylesheet xmlns:x="http://www.w3.org/1999/XSL/Transform" _version="{'3.0'}" use-when="false()"><x:include href="missing"/></x:stylesheet>"#;
    Compiler::compile(root).unwrap();
    let imported = sheet(r#"<x:variable name="v" static="yes" select="false()"/>"#);
    let import = r#"<x:import href="other"/>"#;
    let variable = r#"<x:variable name="v" static="yes" select="true()"/>"#;
    let compile = |body: &str| {
        Compiler::compile_with_resolver(&sheet(body), Default::default(), |_| {
            Some(imported.clone())
        })
    };
    assert_eq!(
        compile(&format!("{import}{variable}")).unwrap_err().code,
        "XTSE3450"
    );
    let exe = compile(&format!(
        r#"{variable}{import}<x:template match="/" use-when="$v">visible</x:template>"#
    ))
    .unwrap();
    assert_eq!(
        run(
            &exe,
            &Document::from_xml("<a/>").unwrap(),
            Options::default()
        ),
        "visible"
    );
}

#[test]
fn conditional_output_defers_headers_with_their_original_bindings() {
    check(
        r#"<x:template match="/">
      <out><x:for-each select="r/group">
        <group>
          <x:variable name="label" select="@id"/>
          <x:on-non-empty><header id="{$label}"/></x:on-non-empty>
          <x:variable name="label" select="'end'"/>
          <x:sequence select="item"/>
          <x:on-non-empty><footer id="{$label}"/></x:on-non-empty>
          <x:on-empty><missing/></x:on-empty>
        </group>
      </x:for-each></out>
    </x:template>"#,
        r#"<r><group id="a"/><group id="b"><item/></group></r>"#,
        r#"<out><group><missing/></group><group><header id="b"/><item/><footer id="end"/></group></out>"#,
    );
}

#[test]
fn conditional_output_preserves_vacuous_items_only_when_required() {
    check(
        r#"<x:template match="/">
      <out>
        <x:variable name="a" as="item()*">
          <x:on-non-empty select="error()"/>
          <x:sequence select="('', [(), ['']])"/>
          <x:on-empty select="42"/>
        </x:variable>
        <x:variable name="b" as="item()*">
          <x:sequence select="''"/>
          <x:on-non-empty select="'header'"/>
          <x:sequence select="('', 0)"/>
          <x:on-empty select="error()"/>
        </x:variable>
        <x:value-of select="($a,$b)" separator="|"/>
      </out>
    </x:template>"#,
        "<r/>",
        "<out>42||header||0</out>",
    );
}

#[test]
fn where_populated_filters_each_item_without_flattening_arrays() {
    check(
        r#"<x:template match="/">
        <out>
          <x:where-populated>
            <x:attribute name="a" select="''"/>
            <empty att="1"/>
            <parent><empty/></parent>
            <x:comment/>
            <x:processing-instruction name="p"/>
            <space><x:text> </x:text></space>
          </x:where-populated>
          <x:variable name="v" as="item()*"><x:where-populated>
            <x:sequence select="(map{}, [], [(), ['']], [1, ''], map{'a':()}, false())"/>
          </x:where-populated></x:variable>
          <x:value-of select="(count($v),array:size($v[1]),map:size($v[2]),$v[3])" separator="|"
            xmlns:array="http://www.w3.org/2005/xpath-functions/array" xmlns:map="http://www.w3.org/2005/xpath-functions/map"/>
        </out>
    </x:template>"#,
        "<r/>",
        "<out><parent><empty/></parent><space> </space>3|2|1|false</out>",
    );
}

#[test]
fn conditional_output_checks_placement_and_competing_content() {
    for (instructions, code) in [
        ("<x:on-empty/><x:on-empty/>", "XTSE0010"),
        ("<x:on-empty/>later", "XTSE0010"),
        ("<x:on-empty select='1'>text</x:on-empty>", "XTSE3185"),
        (
            "<x:on-non-empty select='1'><v/></x:on-non-empty>",
            "XTSE3185",
        ),
    ] {
        let style = sheet(&format!(
            r#"<x:template match="/">{instructions}</x:template>"#
        ));
        assert_eq!(Compiler::compile(&style).unwrap_err().code, code);
    }
}

#[test]
fn conditional_output_keeps_copied_whitespace_and_ignores_fallback() {
    let doc = "<doc>\n\t<item>a</item>\n\t<item>b</item>\n\t<item>c</item>\n</doc>";
    check(
        r#"<x:template match="/"><out>
        <x:on-non-empty select="23"/>
        <x:copy-of select="/*"/>
        <x:on-non-empty><x:sequence select="23"/><x:fallback>bad</x:fallback></x:on-non-empty>
        <x:fallback>bad</x:fallback>
    </out></x:template>"#,
        doc,
        &format!("<out>23{doc}23</out>"),
    );
}

#[test]
fn where_populated_recurses_and_checks_only_direct_children() {
    check(
        r#"<x:strip-space elements="*"/>
      <x:template match="*">
        <x:where-populated>
          <x:copy><x:copy-of select="@*"/><x:apply-templates/></x:copy>
        </x:where-populated>
      </x:template>"#,
        r#"<r><a id="1"><empty/></a><b>text</b></r>"#,
        "<r><b>text</b></r>",
    );
}

#[test]
fn where_populated_preserves_fork_order_and_node_identity() {
    check(
        r#"<x:template match="/">
        <x:variable name="v" as="item()*">
          <x:where-populated><x:fork>
            <x:sequence select="r/b"/>
            <x:sequence select="r/a"/>
          </x:fork></x:where-populated>
        </x:variable>
        <out><x:value-of select="($v[1] is r/b, $v[2] is r/a, count($v))"/></out>
    </x:template>"#,
        "<r><a>A</a><b>B</b></r>",
        "<out>true true 2</out>",
    );
}

#[test]
fn merge_preserves_ties_and_establishes_action_focus() {
    check(
        r#"<x:template match="/"><out><x:merge>
      <x:merge-source name="a" select="r/a"><x:merge-key select="@k"/></x:merge-source>
      <x:merge-source name="b" select="r/b"><x:merge-key select="@k"/></x:merge-source>
      <x:merge-action><g n="{position()}/{last()}" key="{current-merge-key()}" first="{.}" b="{count(current-merge-group('b'))}"><x:value-of select="current-merge-group()"/></g></x:merge-action>
    </x:merge></out></x:template>"#,
        r#"<r><b k="1">B</b><a k="1">A</a><a k="1">C</a><a k="2">D</a></r>"#,
        r#"<out><g n="1/2" key="1" first="A" b="1">A C B</g><g n="2/2" key="2" first="D" b="0">D</g></out>"#,
    );
}

#[test]
fn merge_sorts_each_anchor_and_restores_outer_context() {
    check(
        r#"<x:template match="/"><out><x:merge>
      <x:merge-source for-each-item="(1,2)" select="(., .+1)" sort-before-merge="yes">
        <x:merge-key order="descending"/><x:merge-key select="position() + last()"/>
      </x:merge-source>
      <x:merge-action><g k="{current-merge-key()}">
        <x:merge><x:merge-source select="9"><x:merge-key/></x:merge-source>
        <x:merge-action><i k="{current-merge-key()}"/></x:merge-action></x:merge>
        <x:value-of select="current-merge-group()"/>
      </g></x:merge-action>
    </x:merge></out></x:template>"#,
        "<r/>",
        r#"<out><g k="3 2"><i k="9"/>3</g><g k="2 2"><i k="9"/>2 2</g><g k="1 2"><i k="9"/>1</g></out>"#,
    );
}

#[test]
fn merge_checks_input_order_and_source_names() {
    for (items, expr, code) in [
        ("(2,1)", ".", "XTDE2220"),
        ("1", "current-merge-group('missing')", "XTDE3490"),
        ("1", "current-merge-group(())", "XPTY0004"),
        ("1", "current-merge-group#0()", "XTDE3480"),
    ] {
        let body = format!(
            r#"<x:template match="/"><x:merge>
          <x:merge-source select="{items}"><x:merge-key/></x:merge-source>
          <x:merge-action><x:sequence select="{expr}"/></x:merge-action>
        </x:merge></x:template>"#
        );
        assert_eq!(serialized(&body).unwrap_err().code, code, "{expr}");
    }
}

#[test]
fn decimal_formats_apply_to_avts_and_xpath_with_expanded_names() {
    check(
        r#"<x:decimal-format decimal-separator="," grouping-separator="." NaN="unknown"
        xpath-default-namespace="urn:unrelated" expand-text="no"/>
      <x:decimal-format name="p:arabic" zero-digit="٠" decimal-separator="٫" minus-sign="−"/>
      <x:template match="/">
        <out amount="{format-number(1234.5, '#.##0,00')}" missing="{format-number((), '0')}">
          <x:value-of select="format-number(-12.5, '٠٫٠', 'Q{urn:input}arabic')"/>
        </out>
      </x:template>"#,
        "<r/>",
        r#"<out amount="1.234,50" missing="unknown">−١٢٫٥</out>"#,
    );
}

#[test]
fn decimal_formats_resolve_precedence_per_property() {
    let exe = linked(r#"<x:import href="base.xsl"/>
        <x:decimal-format name="p:f" decimal-separator=","/>
        <x:template match="/"><out><x:value-of select="format-number(1234.5, '#.##0,0', 'p:f')"/></out></x:template>"#,
        &[("base.xsl",r#"<x:decimal-format name="p:f" decimal-separator="!" grouping-separator="."/>
        <x:decimal-format name="Q{urn:input}f" decimal-separator="?"/>"#)]).unwrap();
    assert_eq!(
        run(
            &exe,
            &Document::from_xml("<r/>").unwrap(),
            Options::default()
        ),
        "<out>1.234,5</out>"
    );
}

#[test]
fn decimal_format_declarations_report_static_errors() {
    for (body, code) in [
        (
            r#"<x:decimal-format><x:text>bad</x:text></x:decimal-format>"#,
            "XTSE0010",
        ),
        (
            r#"<x:template match="/"><x:decimal-format/></x:template>"#,
            "XTSE0010",
        ),
        (r#"<x:decimal-format name="p:bad:name"/>"#, "XTSE0020"),
        (r#"<x:decimal-format name="unknown:f"/>"#, "XTSE0280"),
        (r#"<x:decimal-format typo="!"/>"#, "XTSE0090"),
        (r#"<x:decimal-format digit="xx"/>"#, "XTSE0020"),
        (r#"<x:decimal-format zero-digit="١"/>"#, "XTSE1295"),
        (r#"<x:decimal-format digit="2"/>"#, "XTSE1300"),
        (
            r#"<x:decimal-format infinity="inf"/><x:decimal-format infinity="INF"/>"#,
            "XTSE1290",
        ),
    ] {
        assert_eq!(
            Compiler::compile(&sheet(body)).err().unwrap().code,
            code,
            "{body}"
        );
    }
}

#[test]
fn accumulator_tracks_both_visits_and_reuses_prior_values() {
    check(
        r##"<x:mode use-accumulators="#all"/>
      <x:accumulator name="p:depth" initial-value="0" as="xs:integer">
        <x:accumulator-rule match="*" select="$value + 1"/>
        <x:accumulator-rule match="skip" select="$value"/>
        <x:accumulator-rule match="*" phase="end">
          <x:sequence select="$value - (if (self::skip) then 0 else 1)"/>
        </x:accumulator-rule>
      </x:accumulator>
      <x:template match="/"><out final="{accumulator-after('p:depth')}">
        <x:for-each select="reverse(//*)">
          <n name="{name()}" before="{accumulator-before('Q{urn:input}depth')}" after="{accumulator-after('p:depth')}"/>
        </x:for-each>
      </out></x:template>"##,
        "<r><skip><a/></skip></r>",
        r#"<out final="0"><n name="a" before="2" after="1"/><n name="skip" before="1" after="1"/><n name="r" before="1" after="0"/></out>"#,
    );
}

#[test]
fn accumulator_dependencies_and_copy_provenance() {
    check(
        r#"<x:mode use-accumulators="count total"/>
      <x:accumulator name="count" initial-value="0">
        <x:accumulator-rule match="i" select="$value+1"/>
      </x:accumulator>
      <x:accumulator name="total" initial-value="0">
        <x:accumulator-rule match="i" phase="end" select="$value + accumulator-before('count')"/>
      </x:accumulator>
      <x:template match="/">
        <x:variable name="saved" as="element()"><x:copy-of select="r/i[3]" copy-accumulators="yes"/></x:variable>
        <out total="{accumulator-after('total')}" saved="{$saved/accumulator-before('count')}" fresh="{copy-of(r/i[2])/accumulator-after('total')}"/>
      </x:template>"#,
        "<r><i/><i/><i/></r>",
        r#"<out total="6" saved="3" fresh="3"/>"#,
    );
}

#[test]
fn accumulator_errors_and_lazy_evaluation() {
    let decl = r#"<x:accumulator name="a" initial-value="0">
        <x:accumulator-rule match="r" phase="end" select="accumulator-after('a')"/>
    </x:accumulator>"#;
    check(
        &format!(
            r#"{decl}<x:mode use-accumulators="a"/><x:template match="/"><out n="{{r/accumulator-before('a')}}"/></x:template>"#
        ),
        "<r/>",
        r#"<out n="0"/>"#,
    );
    for (names, expr, code) in [
        ("a", "accumulator-after('a')", "XTDE3400"),
        ("", "accumulator-before('a')", "XTDE3362"),
        ("a", "accumulator-after('missing')", "XTDE3340"),
        ("a", "(1) ! accumulator-before('a')", "XTTE3360"),
        ("a a", "1", "XTSE3300"),
        ("unknown", "1", "XTSE3300"),
    ] {
        let body = format!(
            r#"{decl}<x:mode use-accumulators="{names}"/><x:template match="/"><x:sequence select="{expr}"/></x:template>"#
        );
        assert_eq!(serialized(&body).unwrap_err().code, code, "{expr}");
    }
}

#[test]
fn accumulator_source_documents_have_independent_applicability() {
    let exe=Compiler::compile(&sheet(r#"<x:accumulator name="n" initial-value="0">
      <x:accumulator-rule match="i" select="$value+1"/>
    </x:accumulator>
    <x:template match="/"><out>
      <x:source-document href="data.xml" use-accumulators="n" streamable="yes">
        <x:variable name="read" select="accumulator-after#1"/>
        <n uri="{base-uri(/)}"><x:value-of select="$read('n')"/></n>
      </x:source-document>
      <x:source-document href="data.xml">
        <x:try><x:value-of select="accumulator-after('n')"/>
        <x:catch xmlns:err="http://www.w3.org/2005/xqt-errors" errors="err:XTDE3362">excluded</x:catch></x:try>
      </x:source-document>
      <n><x:value-of select="doc('data.xml')/accumulator-after('n')"/></n>
    </out></x:template>"#)).unwrap();
    let doc = Document::from_xml("<r><i/><i/></r>").unwrap();
    let source = Document::from_xml("<r/>").unwrap();
    let mut params = yax_db::xslt::Parameters::default();
    params
        .documents
        .insert("data.xml".into(), Node::stored(&doc, 0).unwrap());
    let result = exe
        .transform_with_parameters(Node::stored(&source, 0), Options::default(), params)
        .unwrap();
    let mut xml = vec![];
    result.write_xml(&mut xml).unwrap();
    assert_eq!(
        String::from_utf8(xml).unwrap(),
        r#"<out><n uri="data.xml">2</n>excluded<n>2</n></out>"#
    );
}

fn compile_package(
    main: &str,
    library: &[(&str, &str, &str)],
) -> Result<Executable, yax_db::xslt::Error> {
    let sources: Vec<_> = library
        .iter()
        .map(|&(name, version, xml)| yax_db::xslt::PackageSource { name, version, xml })
        .collect();
    Compiler::compile_with_packages(main, "main.xsl", Default::default(), &sources, |_| None)
}
const PRICES: &str = r#"<x:package xmlns:x="http://www.w3.org/1999/XSL/Transform" xmlns:p="urn:input" version="3.0" name="urn:prices" package-version="2.1">
   <x:variable name="rate" select="2"/>
   <x:function name="p:factor"><x:sequence select="$rate"/></x:function>
   <x:function name="p:price" visibility="public"><x:param name="n"/><x:sequence select="$n * p:factor()"/></x:function>
   <x:template name="quote" visibility="final"><x:value-of select="p:price(5)"/></x:template>
</x:package>"#;

#[test]
fn packages_isolate_private_components_and_bind_overrides() {
    let main = sheet(
        r#"<x:use-package name="urn:prices" package-version="2.*">
        <x:override><x:function name="p:price"><x:param name="n"/><x:sequence select="x:original($n)+1"/></x:function></x:override>
    </x:use-package>
    <x:variable name="rate" select="100"/>
    <x:function name="p:factor"><x:sequence select="99"/></x:function>
    <x:template match="/"><out rate="{$rate}" local="{p:factor()}"><x:call-template name="quote"/></out></x:template>"#,
    );
    let exe = compile_package(&main, &[("urn:prices", "2.1", PRICES)]).unwrap();
    assert_eq!(
        run(
            &exe,
            &Document::from_xml("<r/>").unwrap(),
            Options::default()
        ),
        r#"<out rate="100" local="99">11</out>"#
    );
}

#[test]
fn package_visibility_controls_external_entry_and_lookup() {
    let exe = Compiler::compile(
        r#"<x:package xmlns:x="http://www.w3.org/1999/XSL/Transform" version="3.0">
      <x:expose component="template" names="main" visibility="public"/>
      <x:template name="internal"><ok/></x:template>
      <x:template name="main"><x:call-template name="internal"/></x:template>
    </x:package>"#,
    )
    .unwrap();
    let opts = |name: &str| Options {
        initial_template: Some(QName {
            uri: String::new(),
            local: name.into(),
        }),
        ..Default::default()
    };
    let doc = Document::from_xml("<r/>").unwrap();
    assert_eq!(run(&exe, &doc, opts("main")), "<ok/>");
    assert_eq!(
        exe.transform_optional(None, opts("internal"))
            .unwrap_err()
            .code,
        "XTDE0040"
    );
    let main = sheet(
        r#"<x:use-package name="urn:prices"/><x:template match="/"><out private="{function-available('p:factor',0)}" price="{p:price(3)}"/></x:template>"#,
    );
    let exe = compile_package(&main, &[("urn:prices", "2.1", PRICES)]).unwrap();
    assert_eq!(
        run(&exe, &doc, Options::default()),
        r#"<out private="false" price="6"/>"#
    );
}

#[test]
fn packages_reject_bad_versions_missing_components_and_final_overrides() {
    for (body, code) in [
        (
            r#"<x:use-package name="urn:prices" package-version="3+"/>"#,
            "XTSE3000",
        ),
        (
            r#"<x:use-package name="urn:prices"><x:accept component="function" names="p:missing#2" visibility="public"/></x:use-package>"#,
            "XTSE3030",
        ),
        (
            r#"<x:use-package name="urn:prices"><x:override><x:template name="quote"/></x:override></x:use-package>"#,
            "XTSE3060",
        ),
        (
            r#"<x:use-package name="urn:prices"/><x:template match="/"><x:sequence select="p:factor()"/></x:template>"#,
            "XPST0017",
        ),
    ] {
        assert_eq!(
            compile_package(&sheet(body), &[("urn:prices", "2.1", PRICES)])
                .err()
                .unwrap()
                .code,
            code,
            "{body}"
        );
    }
}

#[test]
fn packages_select_the_highest_matching_version_and_reexport_by_arity() {
    let newer = PRICES
        .replace("2.1", "2.10")
        .replace("select=\"2\"", "select=\"4\"");
    let bridge = r#"<x:package xmlns:x="http://www.w3.org/1999/XSL/Transform" xmlns:p="urn:input" version="3.0" name="urn:bridge" package-version="1">
        <x:use-package name="urn:prices" package-version="2.1 to 2.11">
            <x:accept component="function" names="p:price#1" visibility="public"/>
        </x:use-package>
    </x:package>"#;
    let main = sheet(
        r#"<x:use-package name="urn:bridge"/><x:template match="/"><out value="{p:price(3)}"/></x:template>"#,
    );
    let exe = compile_package(
        &main,
        &[
            ("urn:bridge", "1", bridge),
            ("urn:prices", "2.10", &newer),
            ("urn:prices", "2.1", PRICES),
        ],
    )
    .unwrap();
    assert_eq!(
        run(
            &exe,
            &Document::from_xml("<r/>").unwrap(),
            Options::default()
        ),
        r#"<out value="12"/>"#
    );
}

#[test]
fn packages_check_abstract_references_and_override_signatures() {
    let lib = r#"<x:package xmlns:x="http://www.w3.org/1999/XSL/Transform" xmlns:p="urn:input" version="3.0" name="urn:base" package-version="1">
        <x:function name="p:get" visibility="abstract" as="element()"/>
        <x:template name="entry" visibility="public"><x:sequence select="p:get()"/></x:template>
    </x:package>"#;
    let library = [("urn:base", "1", lib)];
    let main = sheet(
        r#"<x:use-package name="urn:base"/><x:template match="/"><x:call-template name="entry"/></x:template>"#,
    );
    let exe = compile_package(&main, &library).unwrap();
    let doc = Document::from_xml("<r/>").unwrap();
    assert_eq!(
        exe.transform(Node::stored(&doc, 0).unwrap(), Options::default())
            .unwrap_err()
            .code,
        "XTDE3052"
    );
    let concrete = main.replace(r#"name="urn:base"/>"#,r#"name="urn:base"><x:override><x:function name="p:get" as="element()"><ok/></x:function></x:override></x:use-package>"#);
    assert_eq!(
        run(
            &compile_package(&concrete, &library).unwrap(),
            &doc,
            Options::default()
        ),
        "<ok/>"
    );
    assert_eq!(
        compile_package(&concrete.replace("element()", "item()*"), &library)
            .unwrap_err()
            .code,
        "XTSE3070"
    );
}

#[test]
fn package_dependencies_cannot_capture_the_callers_globals() {
    let library = PRICES.replace(r#"<x:variable name="rate" select="2"/>"#, "");
    let main = sheet(r#"<x:use-package name="urn:prices"/><x:variable name="rate" select="5"/>"#);
    assert_eq!(
        compile_package(&main, &[("urn:prices", "2.1", &library)])
            .unwrap_err()
            .code,
        "XPST0008"
    );
}

fn compare_stream(body: &str, xml: &str) {
    let exe = Compiler::compile(&sheet(body)).unwrap();
    let expected = run(&exe, &Document::from_xml(xml).unwrap(), Options::default());
    for scan in [false, true] {
        let opts = Options {
            scan,
            ..Default::default()
        };
        assert!(exe.streams_input(&opts), "{body}");
        let mut bytes = Vec::new();
        exe.transform_reader_into(
            std::io::BufReader::with_capacity(2, xml.as_bytes()),
            opts.clone(),
            &mut bytes,
        )
        .unwrap();
        assert_eq!(String::from_utf8(bytes).unwrap(), expected, "{body}");
        let doc = exe.transform_reader(xml.as_bytes(), opts).unwrap();
        let mut tree = Vec::new();
        doc.write_xml(&mut tree).unwrap();
        assert_eq!(String::from_utf8(tree).unwrap(), expected);
    }
}

#[test]
fn stream_writer_dispatches_filtered_paths_and_preserves_wrappers() {
    let body = r#"<x:template match="/"><out xmlns="urn:z"><wrap id="a"><x:apply-templates select="r/a[@keep='y']/b"/></wrap></out></x:template>
    <x:template match="b"><item n="{position()}"><x:value-of select="."/></item></x:template>"#;
    for xml in [
        "<r/>",
        "<r><a/></r>",
        "<r><a keep='y'><b>é&amp;</b><b>2</b></a><a><b>3</b></a><a keep='y'><b>4</b></a></r>",
    ] {
        compare_stream(body, xml);
    }
    compare_stream(
        &body.replace("[@keep='y']", "[position() = 1]"),
        "<r><a><b>first</b></a><a><b>second</b></a></r>",
    );
    for predicate in ["[1]", "[last()]", "[preceding-sibling::a]"] {
        let exe = Compiler::compile(&sheet(&body.replace("[@keep='y']", predicate))).unwrap();
        assert!(!exe.streams_input(&Options::default()), "{predicate}");
    }
}

#[test]
fn stream_writer_retains_atomic_spacing_group_boundaries_and_iteration_state() {
    let xml = "<r><a k='1'>4</a><a k='1'>5</a><a k='2'>6</a></r>";
    for body in [
        r#"<x:for-each select="r/a"><x:variable name="v" select="number(.)"/><x:sequence select="$v"/></x:for-each>"#,
        r#"<x:for-each-group select="r/a" group-adjacent="@k"><g><x:value-of select="current-group()" separator=","/></g></x:for-each-group>"#,
        r#"<x:iterate select="r/a"><x:param name="n" select="0"/><x:on-completion><total v="{$n}"/></x:on-completion><v n="{$n}"/><x:next-iteration><x:with-param name="n" select="$n + number(.)"/></x:next-iteration></x:iterate>"#,
        r#"<x:iterate select="r/a"><x:on-completion><bad/></x:on-completion><x:if test="position() = 2"><x:break select="."/></x:if></x:iterate>"#,
    ] {
        compare_stream(
            &format!(r#"<x:template match="/"><out>{body}</out></x:template>"#),
            xml,
        );
    }
}

#[test]
fn stream_accumulators_include_unselected_records_without_replaying_the_root() {
    compare_stream(
        r#"<x:mode streamable="yes" use-accumulators="n"/>
    <x:accumulator name="n" initial-value="0" streamable="yes">
        <x:accumulator-rule match="r" select="$value + 10"/>
        <x:accumulator-rule match="a" phase="end" select="$value + 1"/>
    </x:accumulator>
    <x:template match="/"><out><x:for-each select="r/a[@keep]"><v start="{accumulator-before('n')}" end="{accumulator-after('n')}"/></x:for-each></out></x:template>"#,
        "<r><a/><a keep=''/><a/><a keep=''/></r>",
    );
}

#[test]
fn stream_source_document_requires_an_explicit_matching_binding() {
    let exe=Compiler::compile(&sheet(r#"<x:template name="go"><out><x:source-document streamable="yes" href="a.xml"><x:for-each select="r/a"><b v="{.}"/></x:for-each></x:source-document></out></x:template>"#)).unwrap();
    let opts = Options {
        initial_template: Some(QName {
            uri: String::new(),
            local: "go".into(),
        }),
        ..Default::default()
    };
    let mut bytes = vec![];
    let input = b"<r><a>1</a><a>2</a></r>".as_slice();
    assert!(
        exe.transform_source_reader_into("other", input, opts.clone(), &mut bytes)
            .is_err()
    );
    assert!(bytes.is_empty());
    exe.transform_source_reader_into("a.xml", input, opts, &mut bytes)
        .unwrap();
    assert_eq!(bytes, br#"<out><b v="1"/><b v="2"/></out>"#);
}

#[test]
fn stream_writer_delivers_before_eof_and_propagates_write_errors() {
    let exe=Compiler::compile(&sheet(r#"<x:template match="/"><out><x:for-each select="r/a"><b/></x:for-each></out></x:template>"#)).unwrap();
    let mut bytes = vec![];
    let input = b"<r><a/><broken></r>".as_slice();
    assert_eq!(
        exe.transform_reader_into(input, Options::default(), &mut bytes)
            .unwrap_err()
            .code,
        "FODC0006"
    );
    assert_eq!(bytes, b"<out><b/>");
    assert_eq!(
        exe.transform_reader_into(input, Options::default(), &mut [0u8; 2][..])
            .unwrap_err()
            .code,
        "SERE0008"
    );
}

#[test]
fn streamed_merge_pulls_sorted_readers_and_preserves_source_ties() {
    let exe=Compiler::compile(&sheet(r#"<x:template name="go"><out><x:merge>
        <x:merge-source streamable="yes" for-each-source="'left.xml'" select="r/a" name="a"><x:merge-key select="@k" data-type="number"/></x:merge-source>
        <x:merge-source streamable="yes" for-each-source="'right.xml'" select="r/a" name="b"><x:merge-key select="@k" data-type="number"/></x:merge-source>
        <x:merge-action><g key="{current-merge-key()}" right="{count(current-merge-group('b'))}"><x:value-of select="current-merge-group()" separator=","/></g></x:merge-action>
    </x:merge></out></x:template>"#)).unwrap();
    let opts = Options {
        initial_template: Some(QName {
            uri: String::new(),
            local: "go".into(),
        }),
        ..Default::default()
    };
    let merge = |left: &str| {
        let mut bytes = Vec::new();
        let readers = std::collections::HashMap::from([
            ("left.xml".to_owned(), left.as_bytes()),
            (
                "right.xml".to_owned(),
                br#"<r><a k="1">C</a><a k="2">D</a></r>"#.as_slice(),
            ),
        ]);
        exe.transform_merge_readers_into(readers, opts.clone(), &mut bytes)
            .map(|()| String::from_utf8(bytes).unwrap())
    };
    assert_eq!(
        merge("<r><a k='1'>A</a><a k='1'>B</a><a k='10'>E</a></r>").unwrap(),
        r#"<out><g key="1" right="1">A,B,C</g><g key="2" right="1">D</g><g key="10" right="0">E</g></out>"#
    );
    assert_eq!(
        merge("<r><a k='2'/><a k='1'/></r>").unwrap_err().code,
        "XTDE2220"
    );
}

#[test]
fn stream_nested_records_release_ancestors_and_keep_namespace_scope() {
    let style = r#"<x:template match="/"><out><x:for-each select="r/group/p:a"><v i="{position()}"><x:value-of select="."/></v></x:for-each></out></x:template>"#;
    compare_stream(
        style,
        r#"<r xmlns:p="urn:input"><group/><group><p:a>A</p:a><p:a>B</p:a></group><group xmlns:p="urn:other"><p:a>C</p:a></group><group><p:a>D</p:a></group></r>"#,
    );
    let exe = Compiler::compile(&sheet(style)).unwrap();
    let mut bytes = vec![];
    let malformed = br#"<r xmlns:p="urn:input"><group><p:a>A</p:a><broken></group></r>"#;
    assert_eq!(
        exe.transform_reader_into(malformed.as_slice(), Options::default(), &mut bytes)
            .unwrap_err()
            .code,
        "FODC0006"
    );
    assert_eq!(bytes, br#"<out><v i="1">A</v>"#);
    compare_stream(
        &style.replace("r/group/p:a", "r/group/p:a[1]"),
        r#"<r xmlns:p="urn:input"><group><p:a>A</p:a><p:a>B</p:a></group><group><p:a>C</p:a></group></r>"#,
    );
}

#[test]
fn streaming_snapshot_copies_the_ancestor_path_and_preserves_identity_boundaries() {
    check(
        r#"<x:template match="/"><out><x:for-each select="r/a/b">
        <x:variable name="s" select="snapshot()"/>
        <v same="{$s is .}" parent="{$s/../@id}" siblings="{count($s/../*)}" root="{name($s/ancestor::*[last()])}" attr="{snapshot(@k)/../@k}" available="{function-available('snapshot',1)}"><x:sequence select="$s"/></v>
        </x:for-each></out></x:template>"#,
        "<r><a id='1'><c/><b k='x'>text</b><d/></a></r>",
        r#"<out><v same="false" parent="1" siblings="1" root="r" attr="x" available="true"><b k="x">text</b></v></out>"#,
    );
    compare_stream(
        r#"<x:template match="/"><out><x:for-each select="r/a/b"><x:sequence select="snapshot()"/></x:for-each></out></x:template>"#,
        "<r><a><b>one</b><b>two</b></a></r>",
    );
}

#[test]
fn streaming_fork_aggregates_share_one_pass_and_keep_prong_order() {
    for xml in ["<r/>", "<r><a>1</a><a>3</a><a>8</a><other/></r>"] {
        compare_stream(
            r#"<x:template match="/"><out><x:fork>
            <x:sequence select="count(r/a)"/><x:sequence select="sum(r/a)"/>
            <x:sequence select="min(r/a)"/><x:sequence select="max(r/a)"/>
            <x:sequence select="avg(r/a)"/><x:sequence select="exists(r/other)"/>
        </x:fork></out></x:template>"#,
            xml,
        );
    }
}

#[test]
fn streaming_events_match_nested_descendants_and_validate_skipped_content() {
    let body = r#"<x:mode streamable="yes"/><x:template match="/"><out><x:fork>
        <x:sequence select="count(.//a)"/><x:sequence select="count(//a//b)"/>
        <x:sequence select="exists(//p:b)"/><x:sequence select="empty(//absent)"/>
    </x:fork></out></x:template>"#;
    compare_stream(
        body,
        r#"<a><a><a><b/><p:b xmlns:p="urn:input"/></a></a><b/></a>"#,
    );
    let exe = Compiler::compile_streaming(&sheet(body)).unwrap();
    for xml in [
        "<r/><r/>",
        "<r><a>",
        "<r><p:x/></r>",
        "<r><b a='1' a='2'/></r>",
        "<r>&bad;</r>",
        "",
    ] {
        assert_eq!(
            exe.transform_reader(xml.as_bytes(), Options::default())
                .unwrap_err()
                .code,
            "FODC0006",
            "{xml}"
        );
    }
}

#[test]
fn streaming_static_checks_distinguish_free_ranging_and_unplanned_expressions() {
    for body in [
        r#"<x:value-of select="preceding-sibling::*"/>"#,
        r#"<x:value-of select="count(r/a)"/><x:value-of select="sum(r/b)"/>"#,
        r#"<x:for-each select="//a"><x:value-of select="."/></x:for-each>"#,
        r#"<x:variable name="v" select="r/a"/><x:sequence select="$v"/>"#,
    ] {
        let style = sheet(&format!(
            r#"<x:mode streamable="yes"/><x:template match="/">{body}</x:template>"#
        ));
        assert_eq!(
            Compiler::compile_streaming(&style).unwrap_err().code,
            "XTSE3430",
            "{style}"
        );
        Compiler::compile(&style).unwrap();
    }
    let style = sheet(r#"<x:template match="/"><x:value-of select="last()"/></x:template>"#);
    let exe = Compiler::compile_streaming(&style).unwrap();
    assert!(
        matches!(exe.transform_streaming(b"malformed".as_slice(),None,Options::default(),None),Err(e) if e.code=="UNSUPPORTED")
    );
}

#[test]
fn streaming_nested_dispatch_and_direct_output() {
    let xml = "<r><a><b>1</b></a><a><b>2</b></a></r>";
    compare_stream(
        r#"<x:mode streamable="yes"/>
        <x:template match="/"><out><x:apply-templates select="r/a"/></out></x:template>
        <x:template match="a"><v><x:apply-templates/></v></x:template>
        <x:template match="b"><x:value-of select="."/></x:template>"#,
        xml,
    );
    for instruction in [
        r#"<x:value-of select="r/a" separator="|"/>"#,
        r#"<x:copy-of select="r/a"/>"#,
    ] {
        let style = format!(r#"<x:template match="/"><out>{instruction}</out></x:template>"#);
        compare_stream(&style, xml);
        compare_stream(&style, "<r/>");
    }
}

#[test]
fn streaming_function_arguments_follow_the_declared_parameter_type() {
    let style = sheet(
        r#"<x:mode streamable="yes"/>
        <x:function name="p:count" xmlns:xs="http://www.w3.org/2001/XMLSchema">
            <x:param name="values" as="xs:decimal*"/>
            <x:sequence select="count($values)"/>
        </x:function>
        <x:template match="/"><out><x:value-of select="p:count(r/item)"/></out></x:template>"#,
    );
    Compiler::compile_streaming(&style).unwrap();
    for ty in ["element()*", "item()*"] {
        let invalid = style.replace("xs:decimal*", ty);
        assert_eq!(
            Compiler::compile_streaming(&invalid).unwrap_err().code,
            "XTSE3430"
        );
    }
    let escaping = sheet(
        r#"<x:mode streamable="yes"/>
        <x:template match="r"><x:sequence select="if (lang('en')) then a else b"/></x:template>"#,
    );
    assert_eq!(
        Compiler::compile_streaming(&escaping).unwrap_err().code,
        "XTSE3430"
    );
}

#[test]
fn stream_compares_and_folds_across_batches() {
    let xml = "<r><g><a>1</a><a>3</a></g><g><a>7</a><a>11</a></g></r>";
    for select in [
        "(./r/g/a) = 7",
        "3 != r/g/a",
        "r/g/a &lt; 0",
        "8 > r/g/a",
        "round(avg(./r/g/a), 2)",
        "round(sum(r/g/a[position() lt 2]))",
        "count(r/g/a[number(.) > 1])",
        "sum(r/g/a/number())",
        "sum(r/g/a ! (number(.) * 2))",
        "count(r/g/a | r/g/a)",
        "count(tail(r/g/a))",
        "sum(subsequence(r/g/a, 2, 2))",
        "not(r/g/a = 1)",
    ] {
        let style = format!(
            r#"<x:template match="/"><out><x:copy-of select="{select}"/></out></x:template>"#
        );
        compare_stream(&style, xml);
        compare_stream(&style, "<r/>");
    }
    let style =
        sheet(r#"<x:template match="/"><out><x:value-of select="r/a = 1"/></out></x:template>"#);
    let exe = Compiler::compile(&style).unwrap();
    assert!(exe.streams_input(&Options::default()));
    assert!(
        exe.transform_reader("<r><a>1</a><b></r>".as_bytes(), Options::default())
            .is_err()
    );
}

#[test]
fn stream_windows_and_conditionals_keep_global_positions() {
    let xml = "<r><a>1</a><a>2</a><a>3</a><a>4</a></r>";
    for select in [
        "head(r/a)",
        "tail(r/a)",
        "remove(r/a, 2)",
        "subsequence(r/a, 0, 3)",
        "subsequence(r/a, 2, 2)",
        "if ($skip) then () else data(r/a)",
    ] {
        let style = format!(
            r#"<x:param name="skip" select="false()"/><x:template match="/"><out><x:value-of select="{select}" separator="|"/></out></x:template>"#
        );
        compare_stream(&style, xml);
        compare_stream(&style, "<r/>");
    }
    for select in [
        "r/a = r/b",
        "r/a eq 1",
        "r/a ! last()",
        "subsequence(r/a, position())",
    ] {
        let style = sheet(&format!(
            r#"<x:template match="/"><out><x:value-of select="{select}"/></out></x:template>"#
        ));
        assert!(
            !Compiler::compile(&style)
                .unwrap()
                .streams_input(&Options::default()),
            "{select}"
        );
    }
}

#[test]
fn stream_sequence_members_outside_the_record_loop_run_once() {
    for expr in [
        "(0, data(r/a), 7, 8)",
        "sum((1, tail(r/a), 10))",
        "count((0, r/a, 7, 8))",
        "($before, r/a, $after)",
    ] {
        let style = format!(
            r#"<x:variable name="before" select="'start'"/>
            <x:variable name="after" select="'end'"/>
            <x:template match="/"><out><x:value-of select="{expr}" separator="|"/></out></x:template>"#
        );
        compare_stream(&style, "<r><a>1</a><a>2</a><a>3</a></r>");
        compare_stream(&style, "<r/>");
    }
}

#[test]
fn stream_group_boundaries_and_non_adjacent_keys() {
    let xml = "<r><a k='A'/><b k='B'/><b k='B'/><a k='A'/><c k='A'/></r>";
    for grouping in [
        r#"group-starting-with="b""#,
        r#"group-ending-with="b""#,
        r#"group-by="(@k, @k, name())""#,
        r#"group-by="(@k, name())" composite="yes""#,
        r#"group-adjacent="@k" collation="http://www.w3.org/2005/xpath-functions/collation/codepoint""#,
    ] {
        let style = format!(
            r#"<x:template match="/"><out>
            <x:for-each-group select="r/*" {grouping}>
                <group n="{{position()}}" size="{{count(current-group())}}">
                    <x:copy-of select="current-group()"/>
                </group>
            </x:for-each-group>
        </out></x:template>"#
        );
        compare_stream(&style, xml);
        compare_stream(&style, "<r/>");
    }
}

#[test]
fn stream_group_in_selected_root_template() {
    let style = r#"<x:mode name="m" streamable="yes"/>
        <x:template match="/"><top><x:apply-templates select="r" mode="m"/></top></x:template>
        <x:template match="r" mode="m"><groups>
            <x:for-each-group select="a" group-adjacent="@k">
                <g k="{current-grouping-key()}"><x:value-of select="current-group()/@v"/></g>
            </x:for-each-group>
        </groups></x:template>"#;
    for xml in [
        "<r/>",
        "<s><a/></s>",
        "<r><a k='x' v='1'/><a k='x' v='2'/><a k='y' v='3'/></r>",
    ] {
        compare_stream(style, xml);
    }
}

#[test]
fn stream_dynamic_wrapper_and_record_attribute_sets() {
    let style = r#"<x:param name="tag" select="'results'"/>
        <x:attribute-set name="fields"><x:attribute name="n" select="@id"/></x:attribute-set>
        <x:template match="/"><x:element name="{$tag}" namespace="urn:out">
            <x:for-each select="r/a">
                <x:element name="{@tag}" use-attribute-sets="fields">
                    <x:attribute name="{@attr}" select="."/>
                </x:element>
            </x:for-each>
        </x:element></x:template>"#;
    compare_stream(
        style,
        "<r><a id='1' tag='b' attr='t'>one</a><a id='2' tag='c' attr='s'>two</a></r>",
    );
    compare_stream(style, "<r/>");
}

#[test]
fn stream_set_operations_overlapping_paths_and_descendants() {
    for query in [
        "count((//a | //b) except //x/a)",
        "count(//a intersect //x//a)",
        "exists(//a except //a)",
        "empty(//b intersect //a)",
        "count(//a | //a//a)",
        "count((r/x/a union r/x/b)/v)",
        "count((r/x/* except r/x/a)/v)",
    ] {
        let style =
            format!(r#"<x:template match="/"><o><x:value-of select="{query}"/></o></x:template>"#);
        compare_stream(
            &style,
            "<r><x><a><v/><a/></a><b><v/></b></x><a/><x><a><v/></a></x></r>",
        );
        compare_stream(&style, "<r/>");
    }
}

#[test]
fn stream_set_with_constructed_globals() {
    for expr in [
        "r/a | $extra",
        "$extra union r/a",
        "$extra except r/a",
        "r/a except $extra",
        "$extra intersect r/a",
        "count(//a union $extra)",
    ] {
        let style = format!(
            r#"<x:variable name="extra" as="element()*"><a>X</a><a>Y</a></x:variable>
            <x:template match="/"><o><x:value-of select="{expr}" separator="|"/></o></x:template>"#
        );
        compare_stream(&style, "<r><a>1</a><a>2</a></r>");
        compare_stream(&style, "<r/>");
    }
}

#[test]
fn streaming_group_and_union_static_errors() {
    for instruction in [
        r#"<x:for-each-group select="r/a" group-adjacent="@k"><o><x:sequence select="count(current-group()),current-group()"/></o></x:for-each-group>"#,
        r#"<x:apply-templates select="(r/a | r/b)/c"/>"#,
    ] {
        let style = sheet(&format!(
            r#"<x:mode streamable="yes"/><x:template match="/"><o>{instruction}</o></x:template>"#
        ));
        assert_eq!(
            Compiler::compile_streaming(&style).unwrap_err().code,
            "XTSE3430"
        );
    }
}

#[test]
fn stream_dynamic_windows_compose_across_records() {
    let xml = "<r><g><a>1</a><a>2</a></g><g><a>3</a><a>4</a><a>5</a></g></r>";
    for expr in [
        "subsequence(r/g/a, $start, $len)",
        "subsequence(r/g/a, $start - 4, $len + 2)",
        "subsequence(r/g/a, 1.5, 2.5)",
        "subsequence(r/g/a, number('NaN'))",
        "subsequence(r/g/a, 1, number('INF'))",
        "subsequence(r/g/a, 2, -1)",
        "remove(r/g/a, $start + 1)",
        "remove(r/g/a, 1000000000000000000000000000)",
        "subsequence(tail(r/g/a), $start, $len)",
        "remove(subsequence(r/g/a, $start), $len)",
        "subsequence(r/g/a, $start)[position() mod $start = 0]",
        "subsequence(r/g/a, $start) ! (number(.) + position())",
        "sum(subsequence(r/g/a, $start, $len))",
        "count(subsequence(//a, $start, $len))",
        "count(tail(remove(//a, $start)))",
        "exists(subsequence(//a, 99))",
        "count(subsequence(r/g/a, $start)[position() lt $len])",
    ] {
        let body = format!(
            r#"<x:param name="start" select="2"/><x:variable name="len" select="$start + 1"/>
          <x:template match="/"><out><x:value-of select="{expr}" separator="|"/></out></x:template>"#
        );
        compare_stream(&body, xml);
        compare_stream(&body, "<r/>");
    }
}

#[test]
fn stream_window_rejects_focus_dependencies_and_reports_bound_errors() {
    for expr in [
        "subsequence(r/a, count(r/b))",
        "remove(r/a, last())",
        "insert-before(r/a, 2, r/b)",
        "insert-before(r/a, count(r/b), 0)",
        "subsequence(r/a, 1)[position() = last()]",
    ] {
        let style = sheet(&format!(
            r#"<x:template match="/"><out><x:value-of select="{expr}"/></out></x:template>"#
        ));
        assert!(
            !Compiler::compile(&style)
                .unwrap()
                .streams_input(&Options::default()),
            "{expr}"
        );
    }
    for expr in [
        "insert-before(r/a, 1.5, 0)",
        "remove(r/a, 1.5)",
        "subsequence(r/a, (1,2))",
    ] {
        let style = sheet(&format!(
            r#"<x:template match="/"><out><x:value-of select="{expr}"/></out></x:template>"#
        ));
        let exe = Compiler::compile(&style).unwrap();
        assert!(exe.streams_input(&Options::default()));
        let err = exe
            .transform_reader("<r/>".as_bytes(), Options::default())
            .unwrap_err();
        assert_eq!(err.code, "XPTY0004");
    }
}

#[test]
fn stream_window_parameters_are_per_invocation() {
    use yax_db::{
        query::{Atomic, Item},
        xslt::Parameters,
    };
    let exe = Compiler::compile(&sheet(r#"<x:output omit-xml-declaration="yes"/><x:param name="start" as="xs:integer" required="yes"/>
        <x:template match="/"><out><x:value-of select="subsequence(r/a, $start, 1)"/></out></x:template>"#)).unwrap();
    let xml = b"<r><a>A</a><a>B</a></r>";
    for (start, expected) in [(2, "<out>B</out>"), (1, "<out>A</out>")] {
        let mut params = Parameters::default();
        params.global.insert(
            QName {
                uri: "".into(),
                local: "start".into(),
            },
            vec![Item::Atomic(Atomic::Integer(start))],
        );
        let result = exe
            .transform_streaming_with_parameters(
                &xml[..],
                None,
                Options::default(),
                Some(true),
                params,
            )
            .unwrap();
        assert_eq!(result.principal.serialize().unwrap(), expected);
    }
}

#[test]
fn stream_insert_before_handles_either_operand_and_flushes_in_order() {
    for expr in [
        "insert-before(r/g/a, $pos, $fixed)",
        "insert-before($fixed, $pos, r/g/a)",
        "insert-before(r/g/a, -3, (7, 8))",
        "insert-before(r/g/a, 999999999999999999999999, 7)",
        "insert-before(r/g/a, 2, ())",
        "insert-before((), 0, r/g/a)",
        "insert-before(r/g/a, 3, $fixed)[position() mod 2 = 1]",
        "insert-before($fixed, 2, r/g/a) ! (number(.) + position())",
        "insert-before(insert-before(r/g/a, 99, $fixed), 6, 0)",
        "subsequence(insert-before(r/g/a, 99, $fixed), 4, 2)",
        "insert-before(tail(r/g/a), 2, $fixed)",
        "sum(insert-before(r/g/a, 99, $fixed))",
        "count(insert-before(//a, 99, $fixed))",
        "count(tail(insert-before($fixed, 2, //a)))",
        "count(subsequence(insert-before(//a, 2, $fixed), 3, 3))",
        "exists(insert-before(//a, 3, 0))",
    ] {
        let body = format!(
            r#"<x:param name="pos" select="2"/><x:variable name="fixed" select="(8,9)"/>
          <x:template match="/"><out><x:value-of select="{expr}" separator="|"/></out></x:template>"#
        );
        compare_stream(
            &body,
            "<r><g><a>1</a><a>2</a></g><g><a>3</a><a>4</a></g></r>",
        );
        compare_stream(&body, "<r/>");
    }
}

#[test]
fn stream_conditionals_select_one_branch_per_document() {
    for inner in [
        r#"<x:value-of select="if ($flag) then count(//b) else sum(r/a)"/>"#,
        r#"<x:value-of select="if (exists(//a)) then (1,2) else (3,4)" separator="|"/>"#,
        r#"<x:value-of select="if (//a) then 5 else 6"/>"#,
        r#"<x:value-of select="count(if (//a) then (1,2) else ())"/>"#,
        r#"<x:value-of select="if (r/a = 2) then 1 else 0"/>"#,
        r#"<x:if test="$flag"><x:value-of select="sum(r/a)"/></x:if>"#,
        r#"<x:choose><x:when test="$flag"><yes><x:value-of select="count(//a)"/></yes></x:when><x:otherwise><no><x:value-of select="tail(r/a)"/></no></x:otherwise></x:choose>"#,
        r#"<x:choose><x:when test="$flag"><ok/></x:when><x:when test="not($flag)"><no/></x:when><x:when test="1 idiv 0"><bad/></x:when></x:choose>"#,
        r#"<x:choose><x:when test="exists(//a)"><found/></x:when><x:when test="$flag"><other/></x:when><x:otherwise><none/></x:otherwise></x:choose>"#,
        r#"<x:if test="empty(//a)"><missing/></x:if>"#,
        r#"<x:value-of select="if ($flag) then (9,8) else tail(r/a)"/>"#,
        r#"<x:value-of select="if ($flag) then subsequence(r/a, 2) else if (not($flag)) then r/b else 1 idiv 0"/>"#,
        r#"<x:value-of select="count(if ($flag) then //a else //b)"/>"#,
        r#"<x:value-of select="sum(if ($flag) then (7,8) else r/a)"/>"#,
        r#"<x:for-each select="if ($flag) then r/a else ()"><v><x:value-of select="."/></v></x:for-each>"#,
    ] {
        for flag in ["true()", "false()"] {
            let body = format!(
                r#"<x:param name="flag" select="{flag}"/><x:template match="/"><out>{inner}</out></x:template>"#
            );
            compare_stream(&body, "<r><a>1</a><b>3</b><a>2</a></r>");
            compare_stream(&body, "<r/>");
        }
    }
}

#[test]
fn stream_conditional_errors_and_consumption_limits() {
    let compile = |inner: &str| {
        Compiler::compile(&sheet(&format!(
            r#"<x:template match="/"><out>{inner}</out></x:template>"#
        )))
        .unwrap()
    };
    let opts = Options::default();
    let exe = compile(r#"<x:if test="(1,2)"><yes/></x:if>"#);
    assert!(exe.streams_input(&opts));
    assert_eq!(
        exe.transform_reader("<r/>".as_bytes(), opts.clone())
            .unwrap_err()
            .code,
        "FORG0006"
    );
    let exe = compile(r#"<x:if test="exists(//a)"><yes/></x:if>"#);
    assert!(exe.streams_input(&opts));
    assert_eq!(
        exe.transform_reader("<r><a/></bad>".as_bytes(), opts.clone())
            .unwrap_err()
            .code,
        "FODC0006"
    );
    let exe = compile(r#"<x:if test="exists(//a)"><x:value-of select="r/b"/></x:if>"#);
    assert!(!exe.streams_input(&opts));
}

#[test]
fn stream_array_constructors_preserve_member_boundaries() {
    for expr in [
        "[(), (8,9), data(r/a), 7]",
        "array {8, data(r/a), 7}",
        "[data(r/a), (8,9)]?*[position() mod 2 = 0]",
        "[8, data(r/a), 9]?* ! (number(.) + position())",
        "array:size([(), data(r/a), (1,2)])",
        "array:size(array {(), data(r/a), (1,2)})",
        "array:size([])",
        "array:flatten([[1, (2,3)], data(r/a), [4]])",
        "array:get([(), data(r/a), 8], 2)",
        "[data(r/a), (7,8)]?2",
        "sum([data(r/a), (1,2)])",
        "count([data(r/a), ()])",
        "count(array {data(r/a)})",
        "count([data(r/a), [1,2]]?*)",
        "r/a ! [data(.), 9]",
        "r/a ! array:size([data(.), ()])",
    ] {
        let body = format!(
            r#"<x:template match="/"><out><x:value-of xmlns:array="http://www.w3.org/2005/xpath-functions/array" select="{expr}" separator="|"/></out></x:template>"#
        );
        compare_stream(&body, "<r><a>1</a><a>2</a><a>3</a></r>");
        compare_stream(&body, "<r/>");
    }
    for select in ["[(), data(r/a), (1,2)]", "array {(), data(r/a), (1,2)}"] {
        let body = format!(
            r#"<x:template match="/"><out><x:for-each select="{select}"><x:value-of xmlns:array="http://www.w3.org/2005/xpath-functions/array" select="array:size(.)"/></x:for-each></out></x:template>"#
        );
        compare_stream(&body, "<r><a>1</a><a>2</a></r>");
        compare_stream(&body, "<r/>");
    }
}

#[test]
fn stream_crawling_paths_preserve_nested_matches_and_order() {
    let xml = r#"<r xmlns:q="urn:input"><g><a id="1">1<a id="2">2</a>3</a><x/><a id="3">4</a></g><q:a>5</q:a><a id="4">6</a></r>"#;
    for expr in [
        "//a/data()",
        "//a/number()",
        "//a/string()",
        "//a/text()",
        "//a/@id",
        "descendant::a",
        ".//a",
        "r//a",
        "//a/a",
        "//a//a",
        "//p:a",
        "//*:a",
        "//a[@id = '2']",
        "outermost(//a)",
        "innermost(//a)",
        "subsequence(//a, 2, 2)",
        "sum(//a)",
        "avg(//a/number())",
        "sum(//a | //p:a)",
        "//a except //a/a",
        "//a intersect //g//a",
        "[//a/data(), 8]?* ! (number(.) + position())",
    ] {
        let body = format!(
            r#"<x:template match="/"><out><x:value-of select="{expr}" separator="|"/></out></x:template>"#
        );
        compare_stream(&body, xml);
        compare_stream(&body, "<a>1<a>2</a>3</a>");
        compare_stream(&body, "<r><g/></r>");
    }
    compare_stream(
        r#"<x:template match="/"><out><x:copy-of select="//a/copy-of()"/></out></x:template>"#,
        xml,
    );
    compare_stream(
        r#"<x:template match="/"><out><x:fork><x:sequence select="sum(//a)"/><x:sequence select="sum(//p:a)"/><x:sequence select="count(r/g)"/></x:fork></out></x:template>"#,
        xml,
    );
}

#[test]
fn crawling_reader_emits_before_container_end_and_validates_skipped_input() {
    let exe = Compiler::compile_streaming(&sheet(r#"<x:mode streamable="yes"/><x:template match="/"><out><x:value-of select="//a/data()"/></out></x:template>"#)).unwrap();
    assert!(exe.streams_input(&Options::default()));
    let mut bytes = vec![];
    let err = exe
        .transform_reader_into(
            b"<r><g><a>ok</a><bad></g></r>".as_slice(),
            Options::default(),
            &mut bytes,
        )
        .unwrap_err();
    assert_eq!(err.code, "FODC0006");
    assert_eq!(bytes, b"<out>ok");
    for xml in [
        "<a/><a/>",
        "<r><b x='1' x='2'/></r>",
        "<r><p:x/></r>",
        "<r><g>",
    ] {
        assert_eq!(
            exe.transform_reader(xml.as_bytes(), Options::default())
                .unwrap_err()
                .code,
            "FODC0006"
        );
    }
    for expr in [
        "//a[1]",
        "descendant::a[last()]",
        "//a/preceding-sibling::*",
    ] {
        let style = sheet(&format!(
            r#"<x:template match="/"><out><x:value-of select="{expr}"/></out></x:template>"#
        ));
        assert!(
            !Compiler::compile(&style)
                .unwrap()
                .streams_input(&Options::default()),
            "{expr}"
        );
    }
}

#[test]
fn streamed_group_cannot_be_consumed_by_a_nested_loop() {
    let style = sheet(
        r#"<x:mode streamable="yes"/><x:template match="/"><out>
        <x:fork><x:for-each-group select="//a" group-by="@id">
          <x:for-each select="1 to 2"><x:variable name="n" select="."/>
            <x:value-of select="current-group()[$n]"/>
          </x:for-each>
        </x:for-each-group></x:fork>
    </out></x:template>"#,
    );
    assert_eq!(
        Compiler::compile_streaming(&style).unwrap_err().code,
        "XTSE3430"
    );
    Compiler::compile_streaming(&style.replace("current-group()[$n]", "$n")).unwrap();
}

#[test]
fn stream_sets_apply_filters_and_maps_after_combining_domains() {
    for expr in [
        "(r/a | r/b)[position() mod 2 = 0]",
        "(r/a union $extra)[position() mod 2 = 1]",
        "($extra | r/a) ! (position() || string(.))",
        "(r/a except $extra) ! name()",
        "(r/a intersect $extra) ! name()",
        "((r/a | $extra) except $extra) ! string(.)",
        "($extra | r/a)/v",
        "(r/a | $extra) ! v",
        "subsequence((//a | $extra), 2, 3)",
        "count(tail(//a union $extra))",
        "count((//a | $extra) intersect $extra)",
        "count((//a | $extra) except //b)",
        "(//a | //b)[position() lt 4]",
    ] {
        let style = format!(
            r#"<x:variable name="extra" as="element()*"><a><v>8</v></a><a><v>9</v></a></x:variable>
        <x:template match="/"><o><x:value-of select="{expr}" separator="|"/></o></x:template>"#
        );
        compare_stream(&style, "<r><a><v>1</v></a><b>2</b><a><v>3</v></a></r>");
        compare_stream(&style, "<r/>");
    }
}

#[test]
fn stream_sets_share_ancestor_identity_across_matches() {
    let xml = r#"<r id="r" xmlns:q="urn:input"><g id="g"><a id="1"/><b id="2"/><a id="3"/></g><g id="h"><q:a id="4"/></g><g id="i"><b/></g></r>"#;
    for expr in [
        "(//a/ancestor::* | //b/ancestor::*) ! name()",
        "(//a/ancestor::* intersect //b/ancestor::*) ! name()",
        "(//b/ancestor::* except //a/ancestor::*) ! local-name()",
        "//a/ancestor-or-self::*/@id union //p:a/ancestor-or-self::*/@id",
        "//b/ancestor::*/@* except //a/ancestor::*/@*",
        "r/g[1]/a/ancestor::*/@id intersect r/g[3]/b/ancestor::*/@id",
        "(//a/ancestor::* | $extra) ! name()",
    ] {
        let style = format!(
            r#"<x:variable name="extra" as="element()"><extra/></x:variable>
        <x:template match="/"><o><x:value-of select="{expr}" separator="|"/></o></x:template>"#
        );
        compare_stream(&style, xml);
        compare_stream(&style, "<r/>");
    }
}

#[test]
fn stream_set_uses_ancestor_headers_within_a_record() {
    let xml = r#"<r id="1"><g id="2" label="A"><a unit="oz"/><a unit="g"/></g></r>"#;
    for expr in [
        "ancestor-or-self::*[@unit]/@unit | ../@* | ancestor::*[@id]/@id",
        "ancestor-or-self::*/@id intersect ../@*",
        "ancestor-or-self::*/@id except ../@*",
    ] {
        let style = format!(
            r#"<x:template match="/"><out><x:for-each select="outermost(//a)">
            <v><x:value-of select="{expr}" separator="|"/></v>
        </x:for-each></out></x:template>"#
        );
        compare_stream(&style, xml);
    }
    let style = sheet(
        r#"<x:mode streamable="yes"/><x:variable name="extra"><a/></x:variable>
      <x:template match="/"><out><x:copy-of select="($extra | //a)/v"/></out></x:template>"#,
    );
    assert_eq!(
        Compiler::compile_streaming(&style).unwrap_err().code,
        "XTSE3430"
    );
}

#[test]
fn stream_constructs_attributes_and_literal_headers_across_records() {
    for inner in [
        r#"<x:attribute name="list" select="r/a" separator="|"/>"#,
        r#"<x:attribute name="{$name}" namespace="urn:test" select="r/a[position() mod 2 = 1]/@v"/>"#,
        r#"<x:attribute name="list" select="r/a/text()" separator="|"/>"#,
        r#"<x:attribute name="list" select="tail(r/a)/number()" separator="{$sep}"/>"#,
        r#"<x:attribute name="a"><x:for-each select="r/a">[<x:value-of select="."/>]</x:for-each></x:attribute>"#,
        r#"<x:attribute name="list" select="r/a" separator="|"/><after/>"#,
        r#"<row list="before:{r/a}:after" fixed="y">value</row>"#,
        r#"<row count="{count(r/a)}"/>"#,
        r#"<x:attribute name="total" select="sum(r/a)"/>"#,
        r#"<row first="{upper-case(head(//a))}">value</row>"#,
        r#"<x:attribute name="a" select="1 to 3" separator="{substring(head(//a),1,1)}"/>"#,
    ] {
        let body = format!(
            r#"<x:param name="name" select="'nums'"/><x:template match="/"><x:variable name="sep" select="'-'"/><out>{inner}</out></x:template>"#
        );
        compare_stream(&body, "<r><a v='a'>1</a><a v='b'>2</a><a v='c'>3</a></r>");
        compare_stream(&body, "<r/>");
    }
}

#[test]
fn stream_constructs_dynamic_names_and_checks_attribute_sets() {
    for inner in [
        r#"<x:element name="{translate(head(//a), ' ', '_')}">ok</x:element>"#,
        r#"<x:attribute name="{head(//a)}" namespace="urn:out">yes</x:attribute>"#,
        r#"<x:element name="result" namespace="urn:{lower-case(head(//a))}">ok</x:element>"#,
    ] {
        let body = format!(r#"<x:template match="/"><out>{inner}</out></x:template>"#);
        compare_stream(&body, "<r><g><a>First</a></g><a>Second</a></r>");
    }
    let style = sheet(
        r#"<x:mode streamable="yes"/><x:attribute-set name="s" streamable="yes"><x:attribute name="id" select="@id"/></x:attribute-set><x:template match="/"><out><x:for-each select="r/a"><item x:use-attribute-sets="s"/></x:for-each></out></x:template>"#,
    );
    Compiler::compile_streaming(&style).unwrap();
    for bad in [
        style.replace("name=\"s\" streamable=\"yes\"", "name=\"s\""),
        style.replace("@id", "last()"),
    ] {
        assert_eq!(
            Compiler::compile_streaming(&bad).unwrap_err().code,
            "XTSE3430"
        );
    }
}

#[test]
fn stream_conditional_content_waits_for_significant_items() {
    for inner in [
        r#"<x:on-non-empty><start/></x:on-non-empty><x:sequence select="r/a"/><x:on-non-empty><end/></x:on-non-empty><x:on-empty><empty/></x:on-empty>"#,
        r#"<x:sequence select="r/a/string()"/><x:on-empty>none</x:on-empty>"#,
        r#"<x:on-non-empty>A</x:on-non-empty><x:sequence select="''"/><x:on-non-empty>B</x:on-non-empty><x:for-each select="r/a"><x:sequence select="string(.)"/></x:for-each><x:on-empty>none</x:on-empty>"#,
        r#"<x:where-populated><x:sequence select="r/a"/></x:where-populated><x:on-empty>none</x:on-empty>"#,
        r#"<x:where-populated><list><x:for-each select="r/a"><x:where-populated><v><x:value-of select="."/></v></x:where-populated></x:for-each></list></x:where-populated><x:on-empty>none</x:on-empty>"#,
        r#"<x:where-populated><x:sequence select="r/a/string()"/></x:where-populated>"#,
    ] {
        let style = format!(r#"<x:template match="/"><out>{inner}</out></x:template>"#);
        for xml in [
            "<r/>",
            "<r><a/><a/></r>",
            "<r><a/><a>two</a><a>three</a></r>",
        ] {
            compare_stream(&style, xml);
        }
    }
}

#[test]
fn stream_conditional_branches_use_the_initial_parameters() {
    for value in ["()", "''", "'prefix'"] {
        for branch in ["on-empty", "on-non-empty"] {
            let style = format!(
                r#"<x:param name="p" select="{value}"/><x:template match="/"><out><x:sequence select="$p"/><x:{branch}><list><x:for-each select="r/a"><v><x:value-of select="."/></v></x:for-each></list></x:{branch}></out></x:template>"#
            );
            compare_stream(&style, "<r><a>1</a><a>2</a></r>");
        }
    }
}

#[test]
fn stream_group_filters_nested_keys_and_group_sizes() {
    for group in [
        r#"<x:for-each-group select="r/a" group-starting-with="a[@v &lt; 0]"><g><x:copy-of select="current-group()"/></g></x:for-each-group>"#,
        r#"<x:for-each-group select="r/a" group-ending-with="*[@v &lt; 0]"><g n="{position()}" of="{last()}"><x:value-of select="current-group()/@v"/></g></x:for-each-group>"#,
        r#"<x:for-each-group select="r/a" group-by="@k"><x:sort select="count(current-group())" order="descending" data-type="number"/><g k="{current-grouping-key()}" n="{position()}" of="{last()}"><x:copy-of select="current-group()"/></g></x:for-each-group>"#,
        r#"<x:for-each-group select="r/a" group-adjacent="@k"><x:sort select="current-grouping-key()"/><g n="{position()}"><x:copy-of select="current-group()"/></g></x:for-each-group>"#,
        r#"<x:for-each-group select="r/a" group-adjacent="year-from-date(xs:date(@d)), format-date(xs:date(@d), '[W]')" composite="yes"><y year="{current-grouping-key()[1]}"><x:for-each-group select="current-group()" group-adjacent="xs:date(@d)"><d date="{current-grouping-key()}"><x:value-of select="sum(current-group()/xs:decimal(@v))"/></d></x:for-each-group></y></x:for-each-group>"#,
    ] {
        let style = format!(
            r#"<x:template xmlns:xs="http://www.w3.org/2001/XMLSchema" match="/"><out>{group}</out></x:template>"#
        );
        compare_stream(
            &style,
            "<r><a k='B' v='1' d='2021-03-01'/><a k='A' v='-1' d='2021-03-02'/><a k='A' v='-2' d='2021-03-02'/><a k='C' v='4' d='2022-02-02'/></r>",
        );
        compare_stream(&style, "<r/>");
    }
}

#[test]
fn stream_groups_of_copied_records_in_root_rules() {
    for select in ["copy-of(a)", "a/copy-of()"] {
        let body = format!(
            r#"<x:mode name="m"/><x:template match="/"><x:apply-templates select="r" mode="m"/></x:template>
        <x:template match="r" mode="m"><out><x:for-each-group select="{select}" group-adjacent="@k"><g><x:copy-of select="current-group()"/></g></x:for-each-group></out></x:template>"#
        );
        compare_stream(&body, "<r><a k='1'/><a k='1'/><a k='2'/></r>");
    }
}

#[test]
fn stream_group_rejects_incomplete_population_focus() {
    for grouping in [
        r#"group-starting-with="a[1]""#,
        r#"group-ending-with="a[position() = 2]""#,
        r#"group-adjacent="last()""#,
    ] {
        let body = format!(
            r#"<x:template match="/"><out><x:for-each-group select="r/a" {grouping}><x:copy-of select="current-group()"/></x:for-each-group></out></x:template>"#
        );
        let exe = Compiler::compile(&sheet(&body)).unwrap();
        assert!(!exe.streams_input(&Options::default()), "{grouping}");
    }
}

#[test]
fn stream_deep_equal_compares_items_across_record_boundaries() {
    for expr in [
        "deep-equal(r/a, $nodes)",
        "deep-equal($nodes, r/a/copy-of(.))",
        "deep-equal(r/a/text(), $nodes/text())",
        "deep-equal((0, r/a/number(), 3), (0, 1, 2, 3))",
        "deep-equal((1,2), r/a/number())",
        "deep-equal(r/a, ())",
        "not(deep-equal(r/a/string(), ('1','2'), $c))",
        "deep-equal(r/a[position() lt 3]/xs:decimal(.), (1,2))",
        "deep-equal(r/a ! [string(.)], (['1'],['2']))",
    ] {
        let body = format!(
            r#"<x:param name="c" select="'http://www.w3.org/2005/xpath-functions/collation/codepoint'"/><x:template match="/" xmlns:xs="http://www.w3.org/2001/XMLSchema"><x:variable name="nodes" as="element()*"><a k="x">1</a><a>2</a></x:variable><out><x:value-of select="{expr}"/></out></x:template>"#
        );
        for xml in [
            "<r/>",
            "<r><a k='x'>1</a></r>",
            "<r><a k='x'>1</a><a>2</a></r>",
            "<r><a>2</a><a>1</a></r>",
            "<r><a k='x'>1</a><a>2</a><a>3</a></r>",
        ] {
            compare_stream(&body, xml);
        }
    }
}

#[test]
fn stream_deep_equal_resolves_collations_and_checks_the_rest_of_the_input() {
    let body = r#"<x:template match="/"><out><x:sequence select="deep-equal('a','a',r/c)"/></out></x:template>"#;
    compare_stream(
        body,
        "<r><c>http://www.w3.org/2005/xpath-functions/collation/codepoint</c></r>",
    );
    let exe = Compiler::compile(&sheet(body)).unwrap();
    for (xml, code) in [
        ("<r/>", "XPTY0004"),
        ("<r><c>urn:invalid</c></r>", "FOCH0002"),
        ("<r><c>x</c><c>y</c></r>", "XPTY0004"),
    ] {
        assert_eq!(
            exe.transform_reader(xml.as_bytes(), Options::default())
                .unwrap_err()
                .code,
            code
        );
    }
    let exe = Compiler::compile(&sheet(&body.replace("'a','a',r/c", "r/a,()"))).unwrap();
    assert!(exe.streams_input(&Options::default()));
    assert_eq!(
        exe.transform_reader("<r><a/><broken></r>".as_bytes(), Options::default())
            .unwrap_err()
            .code,
        "FODC0006"
    );
    let exe = Compiler::compile(&sheet(&body.replace("'a','a',r/c", "r/a,r/b"))).unwrap();
    assert!(!exe.streams_input(&Options::default()));
}

#[test]
fn stream_whole_document_conditions_and_consumers() {
    for inner in [
        r#"<x:value-of select="if ((r/a)[position() mod 2 = 0]) then 'many' else 'few'"/>"#,
        r#"<x:copy-of select="if (copy-of(r/a)) then 0 else 1"/>"#,
        r#"<x:value-of select="(if (r/a/ancestor::*) then 10 else 20) ! (. + 1)"/>"#,
        r#"<x:value-of select="if (r/a/ancestor::*/@id) then 1 else 2"/>"#,
        r#"<x:for-each select="if (r/a) then (1,2) else (3,4,5)"><v n="{position()}" size="{last()}"><x:value-of select="."/></v></x:for-each>"#,
        r#"<x:apply-templates select="if (r/a) then 0 else 1" mode="m"/>"#,
        r#"<x:choose><x:when test="count(r/a) gt 1"><many/></x:when><x:otherwise><few/></x:otherwise></x:choose>"#,
        r#"<x:if test="(r/a)[position() mod 2 = 0]"><even/></x:if>"#,
        r#"<x:value-of select="if (count(r/a) gt 0) then 4 else 5"/>"#,
        r#"<x:value-of select="if ($flag) then (r/a)[position() mod 2 = 0] else (r/a)[position() mod 2 = 1]"/>"#,
        r#"<x:value-of select="(if ($flag) then r/a/ancestor::* else r/a/ancestor-or-self::*) ! name()"/>"#,
    ] {
        for flag in ["false()", "true()"] {
            let body = format!(
                r#"<x:param name="flag" select="{flag}"/><x:template match="/"><out>{inner}</out></x:template><x:template xmlns:xs="http://www.w3.org/2001/XMLSchema" match=".[. instance of xs:integer]" mode="m"><n><x:value-of select="."/></n></x:template>"#
            );
            for xml in [
                "<r/>",
                "<r><a>1</a></r>",
                "<r id='v'><a>1</a><a>2</a><a>3</a></r>",
            ] {
                compare_stream(&body, xml);
            }
        }
    }
}

#[test]
fn stream_conditions_preserve_lazy_branches_and_atomic_ebv() {
    let style = r#"<x:template match="/"><out><x:value-of select="if (r/a) then 7 else 1 idiv 0"/></out></x:template>"#;
    compare_stream(style, "<r><a/></r>");
    let exe = Compiler::compile(&sheet(style)).unwrap();
    assert_eq!(
        exe.transform_reader("<r/>".as_bytes(), Options::default())
            .unwrap_err()
            .code,
        "FOAR0001"
    );
    let exe = Compiler::compile(&sheet(&style.replace("if (r/a)", "if (r/a/number())"))).unwrap();
    assert!(!exe.streams_input(&Options::default()));
}
