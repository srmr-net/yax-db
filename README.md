# YAX-DB — Yet Another XML Database

YAX-DB is a Rust XML database project inspired by BaseX. The design uses
32-byte records in document order. The extra space allows a 64-bit node ID
and up to 15 bytes of inline UTF-8 per value.

## Build requirements

Install Rust with Cargo, a C compiler and the ICU4C development headers and
libraries (`libicu-dev` on Debian, `icu` on Arch Linux). The build links
`icui18n` and `icuuc` for collation, localized calendar names and number words.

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
Import requires a new destination. Export can replace an existing XML file
and refuses to overwrite a detected snapshot.

Quote XPath expressions to protect them from the shell. Pass namespace
bindings after the expression, for example
`cargo run -- query books.yax '//b:book/@id' b=urn:books`.
Use `=urn:books` for a default element namespace. Each result is printed as
its string value followed by a newline. Empty sequences produce no output.

The CLI uses the safe snapshot reader. XML export preserves stored names,
values, document order and namespace declarations, including unused
prefixes. Export can add redundant declarations to preserve expanded names.
Original quoting, CDATA boundaries and the XML declaration are discarded. In Rust, use
`doc.write_xml(writer)` or `doc.export_xml(path)`.

### XQuery CLI

Use `xquery` to run native XQuery against the snapshot's document node.
Pass a quoted expression, a UTF-8 query file, or standard input.

```sh
cargo run -- xquery books.yax '<titles>{for $b in /books/book return <title>{$b/text()}</title>}</titles>'
printf '%s' 'count(/books/book)' > count.xq
cargo run -- xquery books.yax --file count.xq
printf '%s' '/books/book' | cargo run -- xquery books.yax --file -
```

The first command writes `<titles><title>Rust</title></titles>` for the
snapshot above. Declare namespace prefixes in the XQuery prolog. A query
file supplies its own base URI for relative URI resolution.

The CLI uses `Query::evaluate_bytes` to buffer the result before writing it.
By default, it writes an XML fragment without an added newline. Adjacent
atomic values are space-separated. Return nodes directly to avoid escaping
the markup a second time. Errors go to stderr and leave stdout empty.

Use [output declarations](docs/query-engine.md#xquery-output) to select XML,
HTML, XHTML, text, JSON or adaptive output. For example, this command
writes a JSON array of titles.

```sh
cargo run -- xquery books.yax 'declare option output:method "json"; array { /books/book/string() }'
```

The CLI resolves `output:parameter-document` within the query directory,
or the working directory for an inline query or standard input.

### Transform a private copy

Use `copy ... modify ... return` in an ordinary XQuery to produce a changed
result while keeping the snapshot intact.

```sh
cargo run -- xquery books.yax 'copy $b := /books modify insert node <book>XML</book> into $b return $b'
```

Each copy binding requires exactly one node. Later bindings can reference
earlier copies. All updates in `modify` see the original copies and must
target them or their descendants. The `return` expression sees the updated
trees and can return any ordinary query result.

For one node, `transform with` makes the copy the context item (`.`) and
returns it after applying the updates. The original document stays unchanged.
Parenthesize the transform to navigate its result.

```sh
cargo run -- xquery books.yax '(/books transform with { insert node <book>XML</book> into . })/book'
```

### Update constructed nodes without a database

Use `Query::apply_constructed_updates` for an updating query that builds
its own trees. The Rust API returns one rebuilt root per targeted tree,
in first-target order. The XQuery result sequence remains empty.

```rust
use yax_db::query::{DynamicContext, Query};

let query = Query::xquery("let $a := <a><b/></a> return insert node 'XML' into $a/b").unwrap();
let roots = query.apply_constructed_updates(&DynamicContext::default()).unwrap();
assert_eq!(roots[0].string_value(), "XML");
```

All changes are validated together. This API never publishes a snapshot.
Use a snapshot-bound plan for stored targets.

### Plan and commit XQuery updates

Compile update syntax with `Query::xquery` and inspect the resulting pending
updates with `plan_updates`. Every selector reads the original snapshot.

```rust
use yax_db::{Document, query::{DynamicContext, Query}};

let doc = Document::from_xml("<books><book id='1'>Rust</book></books>").unwrap();
let query = Query::xquery(r#"
    insert node <book>XML</book> as last into /books,
    replace value of node /books/book/@id with 2,
    rename node /books/book as "title"
"#).unwrap();
let plan = query.plan_updates(&doc, &DynamicContext::default()).unwrap();
assert_eq!(plan.entries().len(), 3);
let candidate = plan.apply().unwrap();
assert_eq!(candidate.query("string(/books/title/@id)").unwrap(), ["2"]);
assert_eq!(candidate.resolve(doc.node_ref(2).unwrap()), Some(2));
assert_eq!(doc.query("count(/books/book)").unwrap(), ["1"]);
```

Use `delete nodes /books/book` to select multiple deletion targets or
`replace node /books/book[1] with <book/>` to replace a subtree. Inserts
support `into`, `as first into`, `as last into`, `before` and `after`.
`PendingUpdateList::apply()` returns a validated in-memory candidate. It
preserves surviving node IDs and allocates fresh IDs for copies. The source
document and file stay unchanged. Treat candidate IDs as provisional until
publication. For a plan built from an open snapshot, call
`plan.commit("books.yax")?` to validate and publish it atomically.
Ordinary evaluation and the `xquery` command remain read-only.

```sh
yax-db nodes books.yax
yax-db update books.yax --generation 1 'insert node <book/> into /books'
yax-db update books.yax --generation 2 --file changes.xq
```

Use the generation reported by `nodes`. An empty plan checks the base and
leaves the generation unchanged. On conflict, reopen and review the query
against the current data. If `CommitError::outcome_unknown()` returns a
token, [reconcile the snapshot](docs/transaction-design.md#readers-and-recovery) before retrying.

### Stage output with `fn:put()`

Use `apply_updates_with_puts` to collect serialized documents and elements
after all updates succeed. The host decides where to publish each URI.
This example stores a document in an application-owned map.

```rust
use yax_db::query::{DynamicContext, Query};

let query = Query::xquery("fn:put(<book>XML</book>, 'urn:books:1')").unwrap();
let batch = query.apply_updates_with_puts(&[], &DynamicContext::default()).unwrap();
let mut resources = std::collections::HashMap::new();
for output in batch.puts {
    resources.insert(output.uri, output.bytes);
}
assert_eq!(resources["urn:books:1"], b"<book>XML</book>");
```

For a snapshot-bound plan, use `plan.put_uris()` to inspect destinations
and `plan.apply_with_puts()` to stage the candidate and outputs together.
The CLI and single-file commit API reject plans with pending writes.
See [deferred output](docs/query-engine.md#deferred-output-with-fnput).

### Import an XQuery library

Save this library as `titles.xqm` beside `report.xq`.

```xquery
module namespace t = "urn:titles";

declare function t:title($book as element()) as element() {
    <title>{string($book)}</title>
};
```

In `report.xq`, import the module and pass the stored nodes to its function.

```xquery
import module namespace t = "urn:titles" at "titles.xqm";
<titles>{for-each(/books/book, t:title#1)}</titles>
```

Run `cargo run -- xquery books.yax --file report.xq`. The CLI resolves
relative locations against each importing file. Local files must stay
inside the main query's directory, or the working directory for inline
queries and stdin. Use URI escapes such as `%20` for spaces. The CLI
does not fetch network resources.

See [library modules and imports](docs/query-engine.md#library-modules-and-imports)
for the Rust API and visibility rules.

### Experimental CLI edits

Run `yax-db nodes books.yax` to list the generation, stable reference,
parent reference, kind, name and value in tab-separated columns. Names
and values are quoted and escaped. Each reference combines the database
UUID and decimal node ID. Copy the reference and generation from the same
listing. References remain valid across reordering until the node is retired.

For the freshly imported example above, select its only text node and
change its value. Run these commands from the repository root.

```sh
cargo run -- nodes books.yax > books.tsv
ref=$(awk -F '\t' '$4 == "text" { print $2; exit }' books.tsv)
cargo run -- edit books.yax --generation 1 value "$ref" "Learning Rust"
```

Use `yax-db edit FILE --generation N` followed by one operation.

| Operation | Effect |
| --- | --- |
| `value REF STRING` | Change a value node. |
| `rename REF LOCAL [URI PREFIX]` | Change a name. |
| `delete REF` | Remove the selected node and its descendants. |
| `move REF PARENT [--before REF]` | Move a subtree, preserving IDs. |
| `insert PARENT [--before REF] NODE` | Add a node. Omit the anchor to append. |
| `replace REF NODE` | Retire the target and allocate fresh IDs. |

Use `xml '<book/>'`, `text STRING`, `attribute LOCAL STRING [URI PREFIX]`,
`comment STRING` or `pi TARGET DATA` for NODE. XML accepts one element
with its descendants. Quote each argument containing spaces.

Success prints the new generation. A stale generation or foreign reference
fails without applying the edit. If another writer wins, inspect the latest
listing before rebuilding the command. If the outcome is uncertain, verify
the live document before retrying. Physical power-loss testing is deferred.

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

For files, pass a buffered byte stream to `Document::from_reader`. The CLI
uses the same importer for files and stdin. It detects UTF-8 and UTF-16
byte order marks and reads XML 1.0 encoding declarations. UTF-16LE and
UTF-16BE can also be recognized from their opening markup. A generic
`UTF-16` declaration requires a byte order mark. Declare `ISO-8859-1` for
Latin-1 input or `US-ASCII` to reject non-ASCII bytes. The default is UTF-8.
Conflicting declarations and malformed byte sequences fail the import.

The importer decodes incrementally and stores names and values as UTF-8.
Use `Document::from_xml` for UTF-8 strings. Use `yax_db::decode_xml` when
an API such as schema registration needs the entire XML source as a string.

The importer preserves whitespace inside elements and merges adjacent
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

## Inspect XML Schema declarations

Load an XSD into a registry and look up the declared type of a stored node.

```rust
use yax_db::{Document, schema::{SchemaRegistry, XSD}};

let mut schemas = SchemaRegistry::default();
schemas.load_xsd(r#"
    <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:element name="quantity" type="xs:positiveInteger"/>
    </xs:schema>"#)?;
let doc = Document::from_xml("<quantity>7</quantity>")?;
let annotations = schemas.validate(&doc)?;
let root = doc.table().first_child(0).unwrap();
assert_eq!(annotations.type_id(root), schemas.type_id(XSD, "positiveInteger"));
let ty = annotations.node_type(doc.node_ref(root).unwrap()).unwrap();
assert_eq!(ty.name.as_ref().unwrap().local, "positiveInteger");
# Ok::<(), Box<dyn std::error::Error>>(())
```

`validate` rejects `<quantity>-1</quantity>` and reports the failing
node’s preorder position and constraint. Use `annotate` to inspect declared
types without checking the values. Neither call changes the document.
To save the typed view, call `schemas.validated_document(&doc)?` and
`save_new` on the returned document. Owned and mapped reads restore its
annotations. Keep the schema available for future revalidation.
For multipart schemas, use `load_xsd_with_resolver` to supply documents
referenced by `xs:import`, `xs:include` and `xs:redefine` by absolute URI.
See [XML Schema support](docs/xml-schema.md) for scope and limits.

## Query validated XML

Use a validated focus for XPath. Register XSD text under an absolute URI
to let XQuery import it without file or network access.

```rust
use yax_db::{Document, query::{DynamicContext, Language, Query, StaticContext},
             schema::SchemaRegistry};

let xsd = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="quantity" type="xs:positiveInteger"/>
</xs:schema>"#;
let mut schemas = SchemaRegistry::default();
schemas.load_xsd(xsd)?;
let doc = Document::from_xml("<quantity>07</quantity>")?;
let ctx = DynamicContext::validated_document(&doc, &schemas)?;
let q = Query::xpath("data(/quantity) instance of xs:positiveInteger")?;
assert_eq!(q.evaluate_xml(&ctx)?, "true");

let mut sc = StaticContext::default();
sc.register_schema("urn:example:quantity", xsd).unwrap();
let q = sc.compile(Language::XQuery, r#"
  import schema "" at "urn:example:quantity";
  data(validate strict { <quantity>7</quantity> }) + 1
"#)?;
assert_eq!(q.evaluate_xml(&DynamicContext::default())?, "8");
# Ok::<(), Box<dyn std::error::Error>>(())
```

See [query integration](docs/xml-schema.md#query-integration) for type tests,
validation modes and errors.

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
`save_new()` and CLI import require a new destination. `save()` creates
a file or refreshes an identical snapshot. It rejects stale generations,
unrelated databases, and different contents. `Document::open` validates
the snapshot and copies its records and blobs into memory.

### Locking and durability

Physical power-loss testing is deferred. Treat edits as experimental. Process termination tests exercise recovery while the OS and its
caches remain running. Durability requires the filesystem and device to
honor flushes and preserve atomic replacement across a crash.

Use a local Linux filesystem with advisory locks, atomic rename including
no-replace, and file and directory sync. Keep the database directory
under the control of cooperating processes. Use one path per database.
Final-component symlinks, hard-linked files, names ending in `.lock`,
and names starting with `.yax-tmp-` are rejected.

YAX-DB creates a persistent, empty sibling file such as `books.yax.lock`.
**Do not delete or replace it.** The first open needs permission to create
the lock file if absent. Readers take a shared lock until they open the
snapshot inode. A writer holds an exclusive lock through publication.
Existing readers continue to see their original snapshot. XML file exports
also lock their destination and leave a sibling lock file.

Snapshot writes use a private temporary file in the same directory, sync
and validate it, rename it atomically, then sync the directory. New files
use owner-only permissions. If publication is uncertain, inspect the
`OutcomeUnknown` inside `io::Error::get_ref()` and reconcile its generation
and digest against the live file before retrying.

After a writer dies, reopening a valid snapshot can remove its abandoned
candidate under an exclusive lock. Contention defers cleanup. If first
creation was interrupted before rename, retry creation explicitly. Recovery
never promotes a temporary file or sweeps unrelated files.

### Stable references

Each newly built document receives a fresh UUID and generation 1. Saving
and reopening preserves both, so references work across snapshots of the
same document. An independent XML import receives a different UUID.

```rust,no_run
use yax_db::Document;

let doc = Document::from_xml("<books><book>Rust</book></books>")?;
let reference = doc.node_ref(2).unwrap();
doc.save_new("library.yax")?;
let saved = Document::open("library.yax")?;
assert_eq!(saved.metadata(), doc.metadata());
assert_eq!(saved.resolve(reference), Some(2));
assert_eq!(saved.pre_by_id(reference.node_id), Some(2));
# Ok::<(), Box<dyn std::error::Error>>(())
```

Use `resolve` for persistent references. It returns `None` for missing IDs
and foreign UUIDs. Use `pre_by_id` only for IDs local to the current database.

### Read-only memory mapping

Use `Document::open_mapped` for immutable snapshots. It returns a regular
`Document` with file-backed records and blob bytes. Opening still scans the
whole snapshot for validation and allocates the name and prefix dictionaries.
The reader also verifies SHA-256 and builds an in-memory ID-to-PRE map.
Native XPath queries run directly on the snapshot.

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

## Find elements and attributes by name

```rust
use yax_db::{Document, NameKind};

let doc = Document::from_xml("<books><book id='7'/><book id='8'/></books>")?;
let index = doc.name_index();
assert!(index.lookup_attribute_value("", "id", "7").eq([3]));
let ids = index.lookup(NameKind::Attribute, "", "id");
assert_eq!(ids.filter_map(|pre| doc.value(pre)).collect::<Vec<_>>(), ["7", "8"]);
assert!(doc.scan_name(NameKind::Element, "", "book").eq([2, 4]));
# Ok::<(), yax_db::ImportError>(())
```

For repeated lookups, build the index once and reuse it. Both methods
return preorder positions and match the namespace URI and local name.
Use an empty URI for unqualified names. The index stores one 32-bit
position per element or attribute plus list overhead. It is built in
memory on demand, including for mapped documents. The snapshot format is unchanged.

### Attribute values

`index.lookup_attribute_value(uri, local, value)` returns attribute positions
in document order. Use `doc.table().parent(pre)` to find the owning element.
The first lookup for each expanded attribute name builds a hash map whose
keys borrow the stored strings. Matching is exact and case-sensitive.
Dropping the index releases the maps. They are never written to snapshots.

## Query stored records

```rust
use yax_db::Document;

let doc = Document::from_xml(r#"<books><book id="7">Rust</book></books>"#)?;
assert_eq!(doc.query("/books/book/text()")?, ["Rust"]);

let mut xpath = doc.queries();
assert_eq!(xpath.query("count(/books/book)")?, ["1"]);
assert_eq!(xpath.query("//book[@id='7']/@id")?, ["7"]);
assert!(xpath.query("//book[@id='8']")?.is_empty());
# Ok::<(), Box<dyn std::error::Error>>(())
```

Each result item becomes its XPath string value. An empty sequence returns
an empty vector. Use `xpath.query_with_namespaces("/b:books", &[("b", "urn:books")])`
to bind query prefixes independently of source prefixes.

`doc.query()` and the CLI try specialized indexed plans, then the shared
native evaluator. Reuse `doc.queries()` to share indexes between expressions.
Exact attribute string predicates can use a lazy value index. Specialized
one-shot plans scan attribute postings instead.

The native evaluator supports named and wildcard steps, forward and reverse
axes, predicates, arithmetic, comparisons and node sets. For example,
`//book[1]` selects the first book under each parent. `(//book)[1]` selects
one book in document order. `//book[@id='7']/preceding-sibling::book[1]`
finds the closest earlier book sibling of each matching book.

The string API returns `QueryError::Native` for unsupported expressions
and evaluation errors. The CLI prints the diagnostic and exits unsuccessfully.
Use `doc.xpath()?` for an owned native snapshot that can outlive the document.
It copies records, dictionaries and blobs, including memory-mapped data.
Use `doc.queries()` to borrow the document and reuse indexes across calls.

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

## Experimental typed queries

Use `query_typed` to preserve nodes, atomic values and function items. Compile once
with `Query::xpath` or `Query::xquery` to reuse an expression across snapshots.

```rust
use yax_db::{Document, query::{Atomic, DynamicContext, Item, Query}};

let doc = Document::from_xml("<r><a>one</a><a>two</a></r>")?;
let query = Query::xquery("let $items := /r/a return ($items, count($items))")?;
let items = query.evaluate(&DynamicContext::document(&doc))?;
assert_eq!(items[2], Item::Atomic(Atomic::Integer(2)));
let Item::Node(first) = &items[0] else { panic!() };
assert_eq!(first.reference(), doc.node_ref(2));
assert_eq!(first.string_value(), "one");
# Ok::<(), Box<dyn std::error::Error>>(())
```

XQuery direct XML constructors can embed expressions in attributes and content.
Each evaluation builds a fresh in-memory tree. Stored nodes are copied.

```rust
use yax_db::query::{DynamicContext, Query};

let query = Query::xquery(r#"let $id := 7 return serialize(<book id="{$id}">{1, 2}</book>)"#)?;
let items = query.evaluate(&DynamicContext::default())?;
assert_eq!(items[0].string_value(), r#"<book id="7">1 2</book>"#);
# Ok::<(), Box<dyn std::error::Error>>(())
```

[Computed constructors](docs/query-engine.md#computed-constructors) accept literal
or dynamic names. For example, this query produces `<book id="7">Dune</book>`.

```xquery
let $title := "Dune"
return element book { attribute id { 7 }, $title }
```

Use `evaluate_iter` to pull items on demand. Each item can return a dynamic
error. Dropping the iterator stops evaluation of the remaining stream.

```rust
use yax_db::query::{Atomic, DynamicContext, Item, Query};

let query = Query::xpath("for $n in 1 to 100000000 return $n * $n")?;
let first = query.evaluate_iter(&DynamicContext::default())
    .take(2).collect::<Result<Vec<_>, _>>()?;
assert_eq!(first, [Item::Atomic(Atomic::Integer(1)), Item::Atomic(Atomic::Integer(4))]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

See [lazy sequences](docs/query-engine.md#lazy-sequences) for operations
that still buffer their inputs.

The [typed subset](docs/query-engine.md#current-typed-subset) reports an
error for unsupported syntax. Use `Document::query` or the CLI for native
string results.

Named [function items](docs/query-engine.md#named-function-items) can be
passed between queries. For example, `let $f := upper-case#1 return $f('xml')`
returns `XML`. [Inline functions and partial application](docs/query-engine.md#inline-functions-and-partial-application)
also work in both languages. For example, `let $f := concat('id-', ?) return $f(7)`
returns `id-7`. Rust `FunctionItem::name()` now returns `Option<&QName>` to
represent anonymous functions. Handle `Item::Function` in exhaustive matches.
`Item::atomize()` now returns `Result<Atomic, ErrorCode>` because functions
cannot be atomized.

### XML Schema constructors and errors

The typed API preserves derived types and reports standard error codes.

```rust
use yax_db::{Document, query::ErrorCode};

let doc = Document::from_xml("<r n='42'/>")?;
let value = doc.query_typed("xs:unsignedByte(/r/@n)")?;
assert_eq!(value[0].atomize().unwrap().type_name(), "unsignedByte");
let error = doc.query_typed("xs:unsignedByte(256)").unwrap_err();
assert_eq!(error.code, ErrorCode::FORG0001);
# Ok::<(), Box<dyn std::error::Error>>(())
```

See [constructor support and limits](docs/query-engine.md#xml-schema-constructors).

## Experimental batch edits

Use `Document::commit` on an existing local snapshot. All targets refer to
the original document. A successful batch returns a new document and
advances the generation once. Existing readers keep their original view.

```rust
use yax_db::{Document, Edit, Name};
# fn main() -> Result<(), Box<dyn std::error::Error>> {
let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
std::fs::create_dir(&dir)?;
let path = dir.join("example.yax");
let base = Document::from_xml("<r><a>old</a></r>")?;
base.save_new(&path)?;
let element = base.node_ref(2).unwrap();
let text = base.node_ref(3).unwrap();
let updated = base.commit(&path, &[
    Edit::Rename(element, Name::unqualified("item")),
    Edit::Value(text, "new"),
])?;
assert_eq!(updated.query("/r/item")?, ["new"]);
# std::fs::remove_dir_all(dir)?;
# Ok(())
# }
```

Use `NewNode` for insertions and replacements. A missing sibling anchor
appends to the parent. See the [batch rules](docs/transaction-design.md#private-batch-preparation)
for moves, copies and text merging. On `CommitError::Conflict`, reopen
and review the new generation before rebuilding the batch.
`CommitError::Invalid` leaves the file unchanged. For `CommitError::Io`,
check for `OutcomeUnknown` before retrying.

## Development

To check XPath and XQuery 3.1 against the [tracked baselines](docs/qt-conformance.md#2-run-and-compare),
run the release tests with both pinned catalogs.

```sh
git submodule update --init tests/suites/qt3 tests/suites/qt4
ulimit -s 65536
cargo test --release --locked -p qt-runner --test baseline -- --include-ignored --test-threads=4
```

Ordinary workspace tests check the snapshot files without requiring submodules.

Run `cargo bench --bench workloads` to reproduce the [XML workload benchmarks](docs/benchmarks.md).

Use Rust 2024 edition tooling. Run `cargo build` to compile the library,
`cargo test` to run tests, `cargo fmt --check` to verify formatting, and
`cargo clippy --all-targets -- -D warnings` to lint.

See the [roadmap](TODO.md) and [record layout comparison](docs/32-byte-nodes.md).
The comparison describes design options. The in-memory layout is not yet
a stable file format.

## License

YAX-DB is licensed under the [BSD 3-Clause License](./LICENSE).
