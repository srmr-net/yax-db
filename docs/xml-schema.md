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

### Schema composition

Use `SchemaRegistry::load_xsd_with_resolver` for a root schema with an
absolute location. The callback receives absolute URIs and returns
`Some(xml)` for permitted resources or `None` otherwise. The compiler
performs no file or network I/O. Relative locations use the referring
schema's URI and any `xml:base` on the schema and directive.

```rust
registry.load_xsd_with_resolver("https://example.org/root.xsd", root, |uri| {
    match uri {
        "https://example.org/types.xsd" => Some(types.to_owned()),
        _ => None,
    }
})?;
```

Use `load_xsd_sources` for multiple roots. Supply each location, schema text
and optional expected target namespace. The compiler links the entire graph
before publishing changes. Cycles and repeated paths share components.
Conflicting definitions and namespace mismatches fail the whole load.
Each document retains its namespace bindings and form defaults.

- `xs:include` requires a location. A schema without a target namespace
  adopts the including namespace and can be reused in multiple namespaces.
- `xs:import` references a different namespace. Omit `namespace` to import
  declarations with no namespace. Imports without a location use loaded
  namespaces, other roots or XQuery sources registered for that namespace.
- `xs:redefine` uses the same location and namespace rules as `xs:include`.
  Load the original and its replacements together in one graph.
- The graph is limited to 4,096 distinct resolution requests. XSD 1.1
  `xs:override` and assertions remain unsupported.

### Component redefinition

A redefined simple type must restrict its original. A complex type can
extend or restrict its original. In this example, declarations in
`base.xsd` that use `t:Count` also acquire the upper bound.

```xml
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
           xmlns:t="urn:shop" targetNamespace="urn:shop">
  <xs:redefine schemaLocation="base.xsd">
    <xs:simpleType name="Count">
      <xs:restriction base="t:Count">
        <xs:maxInclusive value="100"/>
      </xs:restriction>
    </xs:simpleType>
  </xs:redefine>
</xs:schema>
```

A model group or attribute group can reference its original once.
A model group self-reference must have both occurrence bounds equal to
one. Without a self-reference, the replacement must restrict the original.
The compiler follows includes and earlier redefinitions to locate the
original. It rejects missing or ambiguous originals, conflicting replacements
and cycles through a nonempty redefinition. A failed load publishes no
changes. To change an already compiled schema, build a fresh registry
from the complete graph.

### Derivation checks

After resolving forward references, the compiler rejects cyclic derivations,
prohibited derivation methods, nested lists, inconsistent facets and
incompatible content models. Restrictions must preserve required attributes
and fixed values. They may narrow occurrence bounds and wildcard namespaces
or prohibit optional attributes. An extension cannot redefine an inherited
attribute. Abstract types require a concrete instance type. Element and
type blocking rules apply to substitution and `xsi:type`.

The compiler checks unique particle attribution in supported models.
It compares the names that can begin competing branches, including
substitution members and wildcards, and checks repetition boundaries
and optional particles across base and extension content. These checks
cover the supported XSD subset.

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
  bounds, text and inherited content. Ambiguous particle choices are
  rejected during compilation.
- Attributes are checked by expanded name, including inherited required
  uses. Defaults and fixed values are checked without inserting nodes.
  ID values must be unique. ID references can point forward.
- `xsi:type` must name a registered derived type. Nilled elements must
  be nillable and empty. Schema location hints never trigger external I/O.

Validation covers the compiler subset above. It shares query-engine limits
on decimal precision and temporal comparisons. List and union nesting is
limited to 64 levels. DTD entity resolution remains unsupported.

### Identity constraints

Declare `xs:key`, `xs:unique` and `xs:keyref` under global or local element
declarations. Each occurrence of the declaring element starts a scope.
Selectors and fields support child paths, `.`, a leading `.//`, wildcards,
namespace prefixes and union branches. A field can end in an attribute step.
Use the restricted XSD XPath grammar. Predicates and function calls are
rejected when the schema loads.

Keys require every field. Unique constraints and references ignore incomplete
tuples. A field selecting multiple nodes is invalid. Tuples compare typed
values, including schema defaults, so integer keys `01` and `1` collide.
References resolve after collecting the keys, regardless of document order.
Unknown targets and mismatched field counts fail schema compilation.
Strict and lax updates check the completed candidate before publication.

## Snapshot annotations

`annotate` walks the node table in preorder. It looks up the document
element globally and resolves each child or attribute against the parent's
declared type and its bases. Unknown names and conflicting element type
matches receive no annotation. This lookup does not enforce particle order
or occurrence counts, apply defaults, or process `xsi:type` and `xsi:nil`.

The result borrows its document and registry. A sparse table maps PRE
positions to type IDs. `node_type` resolves a stable `NodeRef` against the
borrowed snapshot before consulting the table.

Use `registry.validated_document(&doc)?` to create an owned, typed document
and `save_new` to persist it. Materializing defaults or removing ignorable
whitespace creates a fresh tree. Otherwise the copy retains its node IDs.
Both `Document::open` and `Document::open_mapped` restore typed values,
ancestry, QName bindings and nilled state from the
[annotation section](snapshot-format.md#typed-snapshots). The 32-byte node
layout is unchanged. The annotations are covered by the file checksum.
Supply the original schema to compile queries that reference its declarations
or to revalidate future edits. Anonymous type names depend on the exact
schema source bytes.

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
target namespace. Nested dependencies use registered locations first, then
the same host resolver. No implicit file or network resolver is installed.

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

Strict mode requires a declaration for the root element of each tree marked
for revalidation. Lax mode accepts unknown roots and validates known
descendants. Both modes check the whole marked tree after applying all
pending changes. This catches broken identity constraints across siblings
while allowing a key and its references to change in one batch.
A schema violation raises `XQDY0027` before publication or staging
`fn:put()` output. Document ID references must resolve within the document.
An independently validated element can refer to IDs outside its subtree.

The default mode, `skip`, follows the [XQuery Update type removal rules](https://www.w3.org/TR/xquery-update-30/) in section 8.2.5.
Changed typed elements become `xs:anyType` and changed attributes become
`xs:untypedAtomic`. Type removal propagates up to the first untyped
element. Unaffected nodes keep their annotations, including list values
and nilled state. Comment and processing instruction edits alone leave
types intact and do not trigger revalidation.

Insertions and replacements respect `declare construction`. An untyped
parent strips incoming annotations. A typed parent can preserve them,
subject to namespace-sensitive copy checks. Transform copies start untyped.
Strict and lax validation materialize defaults, preserve surviving node IDs
and advance the snapshot generation once. Staged `fn:put()` output for a
surviving descendant includes defaults supplied by its enclosing schema.

Use `SchemaRegistry::validated_document` for a persistently typed base.
Owned and mapped reads restore committed annotations. Raw storage edits
have no registry. They drop affected annotations and preserve unaffected
entries by stable ID.

## Verification and next steps

Run `cargo test --test schema` for local tests. With the QT4 submodule
present, run `cargo test --test schema -- --include-ignored` to compile
`bib.xsd`, `atomic.xsd` and `userdefined.xsd` as well.

Run `cargo test --test validation -- --include-ignored` to check local
instances and the QT4 bibliography and atomic value documents. Omit the
arguments after `validation` when the submodule is absent.

Run `cargo test --test query_validation` for query integration. Run
`cargo test -p qt-runner schema_bindings` for [QT environment
bindings](qt-conformance.md#schema-aware-environments). Run `cargo test --test snapshot`
to verify rollback, stable IDs, schema defaults and typed reopening.
