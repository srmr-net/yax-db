mod common;
use yax_db::{
    Document,
    query::{Node, QName},
    xslt::{Compiler, Executable, Options},
};

fn sheet(body: &str) -> String {
    format!(
        r#"<x:stylesheet xmlns:x="http://www.w3.org/1999/XSL/Transform" version="3.0" xmlns:p="urn:input">{body}</x:stylesheet>"#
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
