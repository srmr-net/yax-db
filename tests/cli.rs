use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};
use yax_db::Document;

struct Workspace(PathBuf);

impl Workspace {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!("yax-cli-{test}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_yax-db"));
        command.current_dir(&self.0).args(args);
        command
    }

    fn run(&self, args: &[&str]) -> Vec<u8> {
        let output = self.cmd(args).output().unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn semantic_round_trip() {
    let w = Workspace::new("roundtrip");
    let input = r#"<?xml version="1.0"?><?style test?>
<books xmlns="urn:books" xmlns:p="urn:a&amp;b" xml:lang="en">
  <book id="7" p:attr="&quot;&amp;&lt;&#9;&#10;&#13;">café &amp; <![CDATA[<tag>]]>&#13; longer text</book>
  <book id="8">Rust</book><!--note--><p:child><empty xmlns=""/></p:child>
  <p:child xmlns:p="urn:other" p:id="2"/><?done?>
</books><!--end-->"#;
    fs::write(w.0.join("in.xml"), input).unwrap();
    w.run(&["import", "in.xml", "one.yax"]);
    w.run(&["export", "one.yax", "out.xml"]);
    assert_eq!(
        w.run(&["export", "one.yax"]),
        fs::read(w.0.join("out.xml")).unwrap()
    );
    w.run(&["import", "out.xml", "two.yax"]);
    let a = Document::open(w.0.join("one.yax")).unwrap();
    let b = Document::open(w.0.join("two.yax")).unwrap();
    assert_eq!(a.table().records().len(), b.table().records().len());
    for (pre, node) in a.table().records().iter().enumerate() {
        let other = &b.table().records()[pre];
        assert_eq!(node.kind(), other.kind());
        assert_eq!(node.subtree_size(), other.subtree_size());
        assert_eq!(a.table().parent(pre), b.table().parent(pre));
        assert_eq!(a.name(pre), b.name(pre));
        assert_eq!(a.value(pre), b.value(pre));
    }
    for db in ["one.yax", "two.yax"] {
        assert_eq!(
            w.run(&["query", db, "/b:books/b:book/@id", "b=urn:books"]),
            b"7\n8\n"
        );
        assert_eq!(
            w.run(&["query", db, "/books/book[@id='8']/text()", "=urn:books"]),
            b"Rust\n"
        );
        assert_eq!(w.run(&["query", db, "//missing"]), b"");
    }
}

#[test]
fn stdin_and_failures() {
    let w = Workspace::new("errors");
    let mut child = w
        .cmd(&["import", "-", "books.yax"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"<books><book>Rust</book></books>")
        .unwrap();
    assert!(child.wait().unwrap().success());
    let out = w
        .cmd(&["query", "books.yax", "fn:unimplemented-function()"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("XPST0017 at 1:1"));
    let original = fs::read(w.0.join("books.yax")).unwrap();
    fs::write(w.0.join("bad.xml"), "<unfinished>").unwrap();
    for args in [
        &["import", "bad.xml", "books.yax"][..],
        &["export", "books.yax", "./books.yax"],
        &["query", "books.yax", "//*["],
        &["query", "books.yax"],
        &["unknown"],
    ] {
        let out = w.cmd(args).output().unwrap();
        assert!(!out.status.success());
        assert!(!out.stderr.is_empty());
        assert!(out.stdout.is_empty());
        assert_eq!(original, fs::read(w.0.join("books.yax")).unwrap());
    }
    assert_eq!(
        w.run(&["query", "books.yax", "/books/book/text()"]),
        b"Rust\n"
    );
}

#[test]
fn import_creates_checked_snapshot_and_protects_existing_files() {
    let w = Workspace::new("snapshot");
    fs::write(w.0.join("in.xml"), "<r><a>test</a></r>").unwrap();
    w.run(&["import", "in.xml", "data.yax"]);
    let bytes = fs::read(w.0.join("data.yax")).unwrap();
    assert_eq!(&bytes[..8], b"YAXDB\0\x02\0");
    assert_eq!(w.run(&["query", "data.yax", "/r/a"]), b"test\n");
    for args in [
        ["import", "in.xml", "data.yax"],
        ["export", "data.yax", "other.yax"],
    ] {
        fs::write(w.0.join("other.yax"), &bytes).unwrap();
        assert!(!w.cmd(&args).output().unwrap().status.success());
        assert_eq!(fs::read(w.0.join("other.yax")).unwrap(), bytes);
        assert_eq!(fs::read(w.0.join("data.yax")).unwrap(), bytes);
    }
}

#[test]
fn competing_imports_publish_exactly_one_snapshot() {
    let w = Workspace::new("race");
    let lock = fs::File::create(w.0.join("shared.yax.lock")).unwrap();
    lock.lock_shared().unwrap();
    let start = |name: &str| {
        fs::write(w.0.join(name), format!("<winner>{name}</winner>")).unwrap();
        w.cmd(&["import", name, "shared.yax"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let a = start("a.xml");
    let b = start("b.xml");
    lock.unlock().unwrap();
    let a = a.wait_with_output().unwrap();
    let b = b.wait_with_output().unwrap();
    assert_ne!(a.status.success(), b.status.success());
    let winner = if a.status.success() { "a.xml" } else { "b.xml" };
    assert_eq!(
        w.run(&["query", "shared.yax", "/winner"]),
        format!("{winner}\n").as_bytes()
    );
    assert!(w.0.join("shared.yax.lock").is_file());
}

#[test]
fn stable_cli_edits_survive_reordering() {
    let w = Workspace::new("stable");
    fs::write(w.0.join("in.xml"), "<r><a>old</a><b/></r>").unwrap();
    w.run(&["import", "in.xml", "db"]);
    let listing = String::from_utf8(w.run(&["nodes", "db"])).unwrap();
    let rows: Vec<_> = listing
        .lines()
        .skip(1)
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .collect();
    assert_eq!(rows[3][0], "1");
    assert_eq!(rows[3][2], rows[2][1]);
    assert_eq!(&rows[3][3..], ["text", "\"\"", "\"old\""]);
    let (root, a, text, b) = (rows[1][1], rows[2][1], rows[3][1], rows[4][1]);
    let edit = |generation: u64, args: &[&str]| {
        let expected = generation.to_string();
        let mut cmd = vec!["edit", "db", "--generation", &expected];
        cmd.extend_from_slice(args);
        assert_eq!(
            w.run(&cmd),
            format!("generation {}\n", generation + 1).as_bytes()
        );
    };
    edit(1, &["insert", root, "--before", a, "xml", "<first/>"]);
    edit(2, &["value", text, "new"]);
    edit(3, &["move", b, root, "--before", a]);
    edit(4, &["rename", a, "item", "urn:t", "t"]);
    edit(5, &["insert", a, "attribute", "key", "7"]);
    edit(6, &["replace", b, "xml", "<c/>"]);
    assert_eq!(
        w.run(&["query", "db", "//t:item[@key='7']", "t=urn:t"]),
        b"new\n"
    );
    edit(7, &["delete", a]);
    assert_eq!(w.run(&["export", "db"]), b"<r><first/><c/></r>");
    let after = String::from_utf8(w.run(&["nodes", "db"])).unwrap();
    assert!(after.lines().skip(1).all(|line| line.starts_with("8\t")));
    assert!(!after.contains(a));
}

#[test]
fn invalid_cli_edits_leave_snapshot_unchanged() {
    let w = Workspace::new("conflicts");
    fs::write(w.0.join("in.xml"), "<r><a/></r>").unwrap();
    for path in ["one", "two"] {
        w.run(&["import", "in.xml", path]);
    }
    let get = |db: &str| {
        String::from_utf8(w.run(&["nodes", db]))
            .unwrap()
            .lines()
            .nth(3)
            .unwrap()
            .split('\t')
            .nth(1)
            .unwrap()
            .to_string()
    };
    let id = get("one");
    let foreign = get("two");
    w.run(&["edit", "one", "--generation", "1", "rename", &id, "b"]);
    let original = fs::read(w.0.join("one")).unwrap();
    for args in [
        vec!["delete", &id],
        vec!["--generation", "1", "delete", &id],
        vec!["--generation", "3", "delete", &id],
        vec!["--generation", "bad", "delete", &id],
        vec!["--generation", "2", "delete", "2"],
        vec!["--generation", "2", "delete", &foreign],
        vec!["--generation", "2", "move", &id, &foreign],
        vec![
            "--generation",
            "2",
            "insert",
            &id,
            "--before",
            &foreign,
            "text",
            "x",
        ],
        vec!["--generation", "2", "replace", &id, "xml", "<!--x--><a/>"],
        vec!["--generation", "2", "delete", &id, "extra"],
    ] {
        let output = w.cmd(&["edit", "one"]).args(&args).output().unwrap();
        assert!(!output.status.success(), "{args:?}");
        assert!(output.stdout.is_empty());
        assert_eq!(fs::read(w.0.join("one")).unwrap(), original);
    }
}

#[test]
fn competing_cli_edits_advance_generation_once() {
    let w = Workspace::new("edit-race");
    let base = Document::from_xml("<r>old</r>").unwrap();
    let path = w.0.join("db");
    base.save_new(&path).unwrap();
    let target = base.node_ref(2).unwrap();
    let id = format!("{}:{}", target.database_uuid, target.node_id);
    let children = ["left", "right"].map(|value| {
        w.cmd(&["edit", "db", "--generation", "1", "value", &id, value])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    });
    let results = children.map(|child| child.wait_with_output().unwrap());
    assert_eq!(results.iter().filter(|o| o.status.success()).count(), 1);
    let live = Document::open(path).unwrap();
    assert_eq!(live.metadata().generation, 2);
    assert_eq!(
        live.value(live.resolve(target).unwrap()),
        Some(if results[0].status.success() {
            "left"
        } else {
            "right"
        })
    );
}

#[test]
fn xquery_serializes_stored_and_constructed_nodes() {
    use yax_db::query::{DynamicContext, Query};
    let w = Workspace::new("xquery");
    fs::write(
        w.0.join("in.xml"),
        r#"<r><b id="2">A &amp; B</b><b id="1">C</b></r>"#,
    )
    .unwrap();
    w.run(&["import", "in.xml", "db.yax"]);
    let source = r#"<list>{for $b in /r/b order by $b/@id return <entry n="{$b/@id}">{$b/text()}</entry>}</list>"#;
    let expected = r#"<list><entry n="1">C</entry><entry n="2">A &amp; B</entry></list>"#;
    assert_eq!(w.run(&["xquery", "db.yax", source]), expected.as_bytes());
    assert_eq!(
        w.run(&["xquery", "db.yax", "/r/b[1]"]),
        br#"<b id="2">A &amp; B</b>"#
    );
    assert_eq!(
        w.run(&["xquery", "db.yax", "(1, 2, '&amp;')"]),
        b"1 2 &amp;"
    );
    assert!(w.run(&["xquery", "db.yax", "()"]).is_empty());
    // SAFETY: The test owns this snapshot and never modifies it while mapped.
    let doc = unsafe { Document::open_mapped(w.0.join("db.yax")).unwrap() };
    assert_eq!(
        Query::xquery(source)
            .unwrap()
            .evaluate_xml(&DynamicContext::document(&doc))
            .unwrap(),
        expected
    );
}

#[test]
fn xquery_reads_files_and_standard_input() {
    let w = Workspace::new("xquery-file");
    fs::write(w.0.join("in.xml"), r#"<r xmlns="urn:r">café</r>"#).unwrap();
    w.run(&["import", "in.xml", "db.yax"]);
    let source = "declare namespace p='urn:r';\n<out>{/p:r/text()}</out>";
    fs::write(w.0.join("query #1.xq"), format!("\u{feff}{source}")).unwrap();
    let args = ["xquery", "db.yax", "--file", "query #1.xq"];
    assert_eq!(w.run(&args), "<out>café</out>".as_bytes());
    fs::write(w.0.join("query #1.xq"), "static-base-uri()").unwrap();
    assert!(w.run(&args).ends_with(b"/query%20%231.xq"));
    let mut child = w
        .cmd(&["xquery", "db.yax", "--file", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, "<out>café</out>".as_bytes());
}

#[test]
fn xquery_errors_do_not_emit_partial_results() {
    let w = Workspace::new("xquery-errors");
    fs::write(w.0.join("in.xml"), "<r a='1'/>").unwrap();
    w.run(&["import", "in.xml", "db.yax"]);
    for (args, expected) in [
        (vec!["--file"], "Usage"),
        (vec!["--file", "missing.xq"], "missing.xq"),
        (vec!["$missing"], "XPST0008"),
        (vec!["(<ok/>, 1 idiv 0)"], "FOAR0001"),
        (vec!["(<ok/>, /r/@a)"], "SENR0001"),
    ] {
        let output = w.cmd(&["xquery", "db.yax"]).args(args).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(message.contains(expected), "{message}");
    }
}

#[test]
fn xquery_resolves_nested_local_modules_from_each_importing_file() {
    let w = Workspace::new("xquery-import");
    fs::write(w.0.join("in.xml"), "<books><book>Rust</book></books>").unwrap();
    w.run(&["import", "in.xml", "db.yax"]);
    fs::create_dir_all(w.0.join("queries/lib")).unwrap();
    fs::write(
        w.0.join("queries/lib/render.xqm"),
        "module namespace r='render';
        import module namespace t='title' at '../title%20%231.xqm';
        declare function r:list($root){<out>{for-each($root/books/book,t:name#1)}</out>};",
    )
    .unwrap();
    fs::write(
        w.0.join("queries/title #1.xqm"),
        "module namespace t='title';
        declare function t:name($node){<title>{string($node)}</title>};",
    )
    .unwrap();
    fs::write(
        w.0.join("queries/main.xq"),
        "import module namespace r='render' at 'lib/render.xqm'; r:list(.)",
    )
    .unwrap();
    let expected = b"<out><title>Rust</title></out>";
    assert_eq!(
        w.run(&["xquery", "db.yax", "--file", "queries/main.xq"]),
        expected
    );
    assert_eq!(
        w.run(&[
            "xquery",
            "db.yax",
            "import module namespace r='render' at 'queries/lib/render.xqm'; r:list(.)"
        ]),
        expected
    );
}

#[test]
fn xquery_module_imports_stay_in_the_query_directory() {
    let w = Workspace::new("xquery-import-root");
    fs::write(w.0.join("in.xml"), "<r/>").unwrap();
    w.run(&["import", "in.xml", "db.yax"]);
    fs::create_dir(w.0.join("queries")).unwrap();
    fs::write(w.0.join("outside.xqm"), "module namespace m='m';").unwrap();
    std::os::unix::fs::symlink("../outside.xqm", w.0.join("queries/link.xqm")).unwrap();
    for hint in [
        "../outside.xqm",
        "link.xqm",
        "%2e%2e/outside.xqm",
        "https://example.org/m.xqm",
        "absent.xqm",
    ] {
        fs::write(
            w.0.join("queries/main.xq"),
            format!("import module 'm' at '{hint}'; 1"),
        )
        .unwrap();
        let out = w
            .cmd(&["xquery", "db.yax", "--file", "queries/main.xq"])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{hint}");
        assert!(out.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("XQST0059"),
            "{hint}"
        );
    }
}

#[test]
fn xquery_declared_encoding_and_local_parameter_document() {
    let w = Workspace::new("xquery-output");
    fs::write(w.0.join("in.xml"), "<r>café</r>").unwrap();
    w.run(&["import", "in.xml", "db.yax"]);
    fs::write(w.0.join("output.xml"),r#"<serialization-parameters xmlns="http://www.w3.org/2010/xslt-xquery-serialization"><method value="text"/><encoding value="UTF-16LE"/></serialization-parameters>"#).unwrap();
    fs::write(w.0.join("q.xq"),"declare option output:parameter-document 'output.xml'; declare option output:byte-order-mark 'yes'; /r").unwrap();
    assert_eq!(
        w.run(&["xquery", "db.yax", "--file", "q.xq"]),
        b"\xff\xfec\0a\0f\0\xe9\0"
    );
    assert!(
        !w.cmd(&["xquery", "db.yax", "unparsed-text('output.xml')"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn xquery_transform_leaves_snapshot_unchanged() {
    let w = Workspace::new("transform");
    let path = w.0.join("db.yax");
    Document::from_xml("<books><book>Rust</book></books>")
        .unwrap()
        .save_new(&path)
        .unwrap();
    let before = fs::read(&path).unwrap();
    assert_eq!(
        w.run(&[
            "xquery",
            "db.yax",
            "copy $b := /books modify insert node <book>XML</book> into $b return $b"
        ]),
        b"<books><book>Rust</book><book>XML</book></books>"
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn update_requires_current_generation_and_explicit_write_command() {
    let w = Workspace::new("update");
    let path = w.0.join("db.yax");
    Document::from_xml("<r/>").unwrap().save_new(&path).unwrap();
    let insert = "insert node <a/> into /r";
    fs::write(w.0.join("add.xq"), insert).unwrap();
    assert_eq!(
        w.run(&["update", "db.yax", "--generation", "1", "--file", "add.xq"]),
        b"generation 2\n"
    );
    let bytes = fs::read(&path).unwrap();
    for args in [
        &["xquery", "db.yax", insert][..],
        &["update", "db.yax", insert],
        &["update", "db.yax", "--generation", "1", insert],
        &["update", "db.yax", "--generation", "2", "delete node /r"],
        &["update", "db.yax", "--generation", "2", "42"],
    ] {
        assert!(!w.cmd(args).output().unwrap().status.success(), "{args:?}");
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    assert_eq!(
        w.run(&[
            "update",
            "db.yax",
            "--generation",
            "2",
            "delete nodes /r/missing"
        ]),
        b"generation 2\n"
    );
    assert_eq!(w.run(&["query", "db.yax", "count(/r/a)"]), b"1\n");
}

#[test]
fn import_encoded_xml_and_reject_conflicts_before_publication() {
    let w = Workspace::new("encodings");
    let input: Vec<_> = "\u{feff}<r>café 😀</r>"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    fs::write(w.0.join("wide.xml"), input).unwrap();
    w.run(&["import", "wide.xml", "wide.yax"]);
    assert_eq!(w.run(&["export", "wide.yax"]), "<r>café 😀</r>".as_bytes());
    fs::write(
        w.0.join("bad.xml"),
        b"\xef\xbb\xbf<?xml version='1.0' encoding='ISO-8859-1'?><r/>",
    )
    .unwrap();
    assert!(
        !w.cmd(&["import", "bad.xml", "bad.yax"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!w.0.join("bad.yax").exists());
}
