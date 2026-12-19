# YAX-DB — Yet Another XML Database

YAX-DB is a Rust XML database project inspired by BaseX. The design uses
32-byte records in document order. The extra space allows a 64-bit node ID
and up to 15 bytes of inline UTF-8 per value.

## Import XML

```rust
use yax_db::Document;

let doc = Document::from_xml(r#"<books><book id="7">Rust</book></books>"#)?;
let table = doc.table();
let books = table.first_child(0).unwrap();
let book = table.first_child(books).unwrap();
assert_eq!(doc.name(book).unwrap().local, "book");
assert_eq!(doc.value(table.first_child(book).unwrap()), Some("Rust"));
# Ok::<(), yax_db::ImportError>(())
```

For files, pass a buffered reader to `Document::from_reader`. The importer
streams UTF-8 XML 1.0 through `quick-xml` and keeps the resulting document
in memory. It preserves whitespace inside elements and merges adjacent
text, CDATA, and references. Namespace declarations resolve names and
do not appear as attributes. DTDs are disabled. Only predefined entities
and character references are accepted. Maximum element depth is 1,024.

Use `DocumentBuilder` to append resolved names and UTF-8 values in document
order. The dictionary shares IDs across names with the same namespace URI
and local name. Prefixes are preserved per occurrence. Longer values go
into an append-only in-memory blob store. `Document::value` borrows either
representation without copying.

Use `TableBuilder` directly for low-level work with numeric IDs and spans.
The document occupies position zero in the immutable preorder table.

## Query stored records

```rust
use yax_db::Document;

let doc = Document::from_xml(r#"<books><book id="7">Rust</book></books>"#)?;
assert_eq!(doc.query("/books/book/text()")?, ["Rust"]);

let mut xpath = doc.xpath()?;
assert_eq!(xpath.query("count(/books/book)")?, ["1"]);
assert_eq!(xpath.query("//book[. = 'Rust']/@id")?, ["7"]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

Each result item becomes its XPath string value. An empty sequence returns
an empty vector. Use `xpath.query_with_namespaces("/b:books", &[("b", "urn:books")])`
to bind query prefixes independently of source prefixes.

`doc.query()` builds an Xee tree from the preorder table for each call.
Reuse `doc.xpath()?` to pay that cost once. The snapshot requires extra
memory and works without the original XML. Namespace bindings are rebuilt
from stored names, so unused declarations are unavailable.

## Try the record API

```rust
use yax_db::{DocumentBuilder, Name};

let mut builder = DocumentBuilder::default();
let root = builder.start_element(Name::unqualified("book")).unwrap();
builder.attribute(Name::unqualified("id"), "7").unwrap();
let text = builder.text("A long title café").unwrap();
builder.end_element().unwrap();
let doc = builder.finish().unwrap();
assert_eq!(doc.table().first_child(root), Some(text));
assert_eq!(doc.name(root).unwrap().local, "book");
assert_eq!(doc.value(text), Some("A long title café"));
```

## Development

Use Rust 2024 edition tooling. Run `cargo build` to compile the library,
`cargo test` to run tests, `cargo fmt --check` to verify formatting, and
`cargo clippy --all-targets -- -D warnings` to lint.

See the [roadmap](TODO.md) and [record layout comparison](docs/32-byte-nodes.md).
The comparison describes design options. The in-memory layout is not yet
a stable file format.

## License

YAX-DB is licensed under the [BSD 3-Clause License](LICENSE).
