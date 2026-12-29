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
    let old = sheet("").replace("3.0", "2.0");
    assert_eq!(Compiler::compile(&old).unwrap_err().code, "UNSUPPORTED");
    check(
        r#"<x:template match="/"><o xmlns="urn:literal"><x:apply-templates select="r/a"/></o></x:template>
    <x:template match="a"><x:value-of select="(1,2)" separator="{@sep}"/></x:template>"#,
        "<r><a sep='&amp;'/></r>",
        r#"<o xmlns="urn:literal">1&amp;2</o>"#,
    );
}
