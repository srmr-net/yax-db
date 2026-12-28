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
  named model and attribute groups, and simple or complex content extensions.
- Complex content restrictions replace the base particle and inherit
  attribute declarations. Simple content restrictions apply facets to the
  underlying simple value while retaining inherited attributes.
- `xs:any` and `xs:anyAttribute` support namespace lists, `##any`,
  `##other`, `##local` and `##targetNamespace`. Strict wildcards require a
  declaration, lax wildcards validate known names, and skip wildcards
  bypass validation of matching content.
- Global and local declarations, references, form defaults, explicit
  qualification, required attributes, nillability and value constraints.

Facet values and constraints are retained as metadata. The compiler does
not check every XSD grammar or component constraint. It accepts imports of
the built-in XML namespace. Other imports, includes, full derivation
checks, key and uniqueness constraints and XSD 1.1
assertions remain unsupported. Loading a schema never retrieves a URL or opens a referenced file.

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

## Query integration

[The Rust example](../README.md#query-validated-xml) shows both entry points.
Use `DynamicContext::validated_document` for a typed focus. To reuse an
existing validation, bind `annotations.validated_node(pre)` as a focus or
variable. Declaration lookup alone cannot create a validated node. Navigation
retains the annotations and stored identity. The attribute value index uses
lexical strings, so typed equality predicates use the evaluator instead.

`data()` returns the checked atomic value, each list member in order, or
the empty sequence for a nilled simple value. Element-only complex content
raises `FOTY0012` even when nilled. `string()` still sees the XML text. In Rust use
`Item::atomized_values()` for variable cardinality and `Item::atomize()`
for exactly one atomic value. Typed IDs and references participate in
`id()`, `element-with-id()` and `idref()`.

Use `StaticContext::set_schema_registry` to supply declarations for XPath
or XQuery type tests. Alternatively, register XSD text with
`StaticContext::register_schema`. An XQuery `import schema` selects registered
sources by target namespace or explicit location. Relative hints use the
static base URI. Imported definitions and namespace bindings stay local to
that compilation. Unknown locations and mismatched target namespaces raise
`XQST0059`. Duplicate schema imports raise `XQST0058`. For location hints, a host can
install `StaticContext::set_schema_resolver`. Unavailable locations are
skipped if another hint supplies the schema. Each source must match the
target namespace. No implicit file or network resolver is installed.

A [validate expression](https://www.w3.org/TR/xquery-31/#id-validate)
returns a fresh, parentless copy. Schema defaults can add attributes and
text to the copy. The source snapshot remains unchanged.

| Form | Behavior |
| --- | --- |
| `validate { $n }` or `validate strict { $n }` | Require a global declaration for the root element or raise `XQDY0084`. |
| `validate lax { $n }` | Check known declarations and explicit instance types. Unknown elements may remain untyped. |
| `validate type t:Quantity { $n }` | Apply the named type regardless of the root name. Unknown types raise `XQST0104`. |

The operand must be one element or document (`XQTY0030`). A document needs
one element and may also have comments and processing instructions
(`XQDY0061`). Invalid instances raise `XQDY0027`.

### Named simple types and function conversion

A compiled simple type supplies a one-argument constructor, including a
named function reference and dynamic lookup. These expressions use the
same facets as instance validation. Given a restriction of `xs:int` named
`t:Quantity` with minimum 1, the following query returns `true false 5`.

```xquery
import schema namespace t = "urn:shop";
let $make := t:Quantity#1
return ($make("007") instance of t:Quantity,
        0 castable as t:Quantity,
        (2 cast as t:Quantity) + t:Quantity(3))
```

A failed lexical or facet check raises `FORG0001`. Constructors accept the
empty sequence. A list constructor returns its atomic members. A union
constructor chooses a matching member. Pure atomic unions also work as
sequence types in function signatures, `instance of` and `typeswitch`.
Map key tests accept pure atomic unions. A union containing a list type
raises `XPST0051` in a map key declaration.
Function conversion expands list-valued nodes before checking cardinality.
Implicit conversion of untyped values to namespace-sensitive types raises
`XPTY0117`.

### Typed copies and built-in results

`declare construction preserve` retains copied element and attribute types,
list values and nilled state. Newly constructed elements have type
`xs:anyType`. Use `declare construction strip` for untyped output. Copying a
namespace-sensitive attribute separately or dropping the namespace bindings
needed by typed content raises `XQTY0086`. Substitution members participate in
global element references and `schema-element()` tests.

`deep-equal()` compares simple content and attributes by typed value. It
distinguishes empty, mixed, simple and element-only content. Validated copies
apply defaults and omit ignorable whitespace in element-only content.
`Annotations::materialized_document()` exposes these changes as a new
document when needed. Validate that document again before binding its nodes.

The [embedded schema](../src/schema/functions.xsd) covers XML results of
`analyze-string()` and validated `json-to-xml()`. Import the XPath functions
namespace without a location hint to use these declarations in XQuery.
XPath hosts can call `SchemaRegistry::load_function_schema()`.

## XQuery Update revalidation

Set the policy in the query prolog. For example, with the shop schema
registered in the static context, use

```xquery
declare revalidation strict;
import schema namespace t = "urn:shop";
replace value of node /t:order/t:qty with 3
```

Strict mode requires a declaration for each changed tree's document
element or standalone element. Lax mode also accepts unknown roots and
validates known descendants. Both modes validate the final candidate
before publication or staging `fn:put()` output. A schema violation raises
`XQDY0027`. For a document, ID references must resolve within the document.
An independently validated element can refer to IDs outside its subtree.

The default mode, `skip`, removes affected type annotations along the
ancestor path and preserves annotations on unaffected stored subtrees.
Transform copies start untyped. Strict and lax validation materialize
defaults, preserve surviving node IDs and advance the snapshot generation
once. Annotations live in memory. After reopening a snapshot, validate
it against the host's registry to restore the typed view.

## Verification and next steps

Run `cargo test --test schema` for local tests. With the QT4 submodule
present, run `cargo test --test schema -- --include-ignored` to compile
`bib.xsd`, `atomic.xsd` and `userdefined.xsd` as well.

Run `cargo test --test validation -- --include-ignored` to check local
instances and the QT4 bibliography and atomic value documents. Omit the
arguments after `validation` when the submodule is absent.

Run `cargo test --test query_validation` for query integration. Run
`cargo test -p qt-runner schema_bindings` for [QT environment
bindings](qt-conformance.md#schema-aware-environments). Run `cargo test --test snapshot schema_revalidation`
to verify rollback, stable IDs and schema defaults.
