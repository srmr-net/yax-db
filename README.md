# YAX-DB — Yet Another XML Database

YAX-DB is a Rust XML database project inspired by BaseX. The design uses
32-byte records in document order. The extra space allows a 64-bit node ID
and up to 15 bytes of inline UTF-8 per value.

## Command line

Run from the project root. The example imports XML from stdin, queries
the saved snapshot, and exports XML to a file.

```sh
printf '%s' '<books><book id="7">Rust</book></books>' | cargo run -- import - books.yax
cargo run -- query books.yax '/books/book/text()'
cargo run -- export books.yax books.xml
```

The query prints `Rust`. Use `cargo run -- import input.xml books.yax` to
read a file. Omit the export destination or use `-` to write to stdout.
Import and export replace existing destination files on success.

Quote XPath expressions to protect them from the shell. Pass namespace
bindings after the expression, for example
`cargo run -- query books.yax '//b:book/@id' b=urn:books`.
Use `=urn:books` for a default element namespace. Each result is printed as
its string value followed by a newline. Empty sequences produce no output.

The CLI uses the safe snapshot reader. XML export preserves stored names,
values, and document order. It reconstructs namespace declarations and
escapes text. Original quoting, CDATA boundaries, unused namespace
declarations, and the XML declaration are not retained. In Rust, use
`doc.write_xml(writer)` or `doc.export_xml(path)`.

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

## Save and reopen

```rust,no_run
use yax_db::Document;

let doc = Document::from_xml("<books><book>Rust</book></books>")?;
doc.save("books.yax")?;
let saved = Document::open("books.yax")?;
assert_eq!(saved.query("/books/book/text()")?, ["Rust"]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

Each [snapshot](docs/snapshot-format.md) contains one complete document.
Saving syncs a temporary file in the same directory and renames it over
the destination. `Document::open` reads the file and copies validated records and blobs
into memory. Version 1 has no transactions, locking, or crash recovery.

### Read-only memory mapping

Use `Document::open_mapped` for immutable snapshots. It returns a regular
`Document` with file-backed records and blob bytes. Opening still scans the
whole snapshot for validation and allocates the name and prefix dictionaries.
XPath evaluation still creates a separate Xee tree.

```rust,no_run
use yax_db::Document;

// SAFETY: all writers replace snapshots by rename and never edit them in place.
let doc = unsafe { Document::open_mapped("books.yax")? };
assert_eq!(doc.query("/books/book/text()")?, ["Rust"]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

**Safety requirement:** No process may write to or truncate the mapped file
from the start of the call until the document is dropped. This includes
writes through other paths or existing file handles. Saving a new snapshot
by rename leaves existing readers on the previous version. Use the safe
`Document::open` when you cannot guarantee immutability.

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
