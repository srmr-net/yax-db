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
