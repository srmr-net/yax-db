# XML Schema support

Use [the Rust API](../README.md#inspect-xml-schema-declarations) to compile
schema components and inspect their declared types. The registry accepts a
subset of XSD. Loading a schema does not enable validation or change how
XPath and XQuery evaluate a document.

## Schema compilation

`SchemaRegistry::default()` supplies the XML Schema built-in types. The
registry and query evaluator share atomic type ancestry. XPath's numeric
union remains specific to the query type system.

`load_xsd` parses XML with the existing document importer. Global types,
elements, attributes and notations occupy separate name tables keyed by
namespace URI and local name. QName references use the namespace bindings
at the reference site. In a schema with a target namespace, bind a prefix
to that namespace and use it in references such as `type="tns:Order"`.

The compiler reserves type IDs before linking references. This permits
forward references and recursive element declarations. Cycles through
base, list item or union member types are errors. Failed loads leave the
registry unchanged. IDs are local to one registry and must never be
serialized as portable type identifiers.

Supported components include

- Named and anonymous simple types, restrictions, lists and unions.
- Complex types with sequences, choices, all groups, occurrence bounds,
  attributes and simple or complex content extensions.
- Global and local declarations, references, form defaults, explicit
  qualification, required attributes, nillability and value constraints.

Facet values and constraints are retained as metadata. The compiler does
not check every XSD grammar or component constraint. Includes, imports,
wildcards, identity constraints and XSD 1.1 assertions are outside this
subset. Loading a schema never retrieves a URL or opens a referenced file.

## Instance validation

Call `registry.validate(&doc)` to check a stored document against its global
root declaration. On success the result contains annotations for the
matched elements and attributes. On failure `ValidationError.pre` identifies
the offending node, or the parent for a missing child or attribute.
`ValidationError.message` describes the failed check. No partial annotations
are returned.

- Simple values reuse the query engine’s lexical conversions, including
  arbitrary-precision integers and bounded decimals. QName values use the
  instance namespace scope. Enumeration and fixed values use the declaration
  scope and compare in the typed value space.
- Restrictions check whitespace, full-string XSD patterns, enumerations,
  lengths, digit limits and inclusive or exclusive bounds. Length counts
  Unicode code points, decoded binary octets or list items. Patterns at
  one restriction level are alternatives. Inherited restrictions still apply.
- Complex content checks sequences, choices, unordered all groups, occurrence
  bounds, text and inherited content. The matcher assumes deterministic XSD
  models. The compiler does not establish unique particle attribution.
- Attributes are checked by expanded name, including inherited required
  uses. Defaults and fixed values are checked without inserting nodes.
  ID values must be unique. ID references can point forward.
- `xsi:type` must name a registered derived type. Nilled elements must
  be nillable and empty. Schema location hints never trigger external I/O.

Validation covers the compiler subset above. It shares query-engine limits
on decimal precision and temporal comparisons. List and union nesting is
limited to 64 levels. XSD identity constraints such as `xs:key`, DTD entity
resolution and full schema component consistency checks remain outside
this implementation.

## Snapshot annotations

`annotate` walks the node table in preorder. It looks up the document
element globally and resolves each child or attribute against the parent's
declared type and its bases. Unknown names and conflicting element type
matches receive no annotation. This lookup does not enforce particle order
or occurrence counts, apply defaults, or process `xsi:type` and `xsi:nil`.

The result borrows its document and registry. A sparse table maps PRE
positions to type IDs. `node_type` resolves a stable `NodeRef` against the
borrowed snapshot before consulting the table. Annotations require no
changes to 32-byte records, mapped data or snapshot checksums. Rebuild
them when the snapshot changes.

## Verification and next steps

Run `cargo test --test schema` for local tests. With the QT4 submodule
present, run `cargo test --test schema -- --include-ignored` to compile
`bib.xsd`, `atomic.xsd` and `userdefined.xsd` as well.

Run `cargo test --test validation -- --include-ignored` to check local
instances and the QT4 bibliography and atomic value documents. Omit the
arguments after `validation` when the submodule is absent.

XPath and XQuery still use untyped stored nodes. Schema-aware atomization,
schema imports, QT environment bindings and update revalidation remain
separate integration work.
