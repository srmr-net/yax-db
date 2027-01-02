# Native XSLT design

**Status — initial implementation.** The [native compiler](../src/xslt/) supports a subset of
[XSLT 3.0](https://www.w3.org/TR/xslt-30/) using the native XPath 3.1 evaluator.
Compile a stylesheet once and run it against many YAX-DB snapshots. Keep
the [XSLT roadmap](../TODO.md#native-xslt-30-and-future-40-support) as the
implementation checklist.

## First executable transformation

Transform `<catalog><book title="A"/><book title="B"/></catalog>` into
`<titles><title>A</title><title>B</title></titles>` with this stylesheet.

```xml
<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:template match="/">
    <titles><xsl:apply-templates select="catalog/book"/></titles>
  </xsl:template>
  <xsl:template match="book">
    <title><xsl:value-of select="@title"/></title>
  </xsl:template>
</xsl:stylesheet>
```

Compile both XPath expressions once. Start at the source document node,
select the two books in document order and invoke the second rule twice.
Compare the result as XML, including expanded names and child order.
Run the same executable against another document with a different name
dictionary, then against a read-only mapped snapshot. Neither execution
should serialize and reparse the source.

## Running the initial implementation

Pass the stylesheet above as `xml`. The executable retains compiled XPath
plans and expanded names. Each call creates a fresh result document.

```rust
use yax_db::{Document, query::Node, xslt::{Compiler, Options}};

fn titles(xml: &str, source: &Document) -> Result<Document, yax_db::xslt::Error> {
    let executable = Compiler::compile(xml)?;
    executable.transform(Node::stored(source, 0).unwrap(), Options::default())
}
```

Run `cargo test --test xslt` for the example and dispatch tests. Set
`Options::scan` to disable XPath indexes. Supply an expanded QName in
`initial_template` or `initial_mode` to select an entry point.

Each stylesheet module requires an explicit 2.0 or 3.0 version.
Rules support child and attribute name tests, wildcards, basic node kinds,
unions, paths and step predicates. Templates can apply or call other
templates, emit literal elements with attribute value templates, and use
`xsl:text` and `xsl:value-of`. Modes support text-only-copy, shallow-skip,
deep-skip, shallow-copy, deep-copy and fail. Dispatch uses import precedence, decimal priorities and declaration order.

Full pattern grammar and `fn:transform()` integration remain pending.
Templates can dispatch on nodes and atomic items. Template depth is limited to 4,096.
Stylesheet sequence constructors are limited to 128 levels of nesting.

## Stylesheet modules and import precedence

Use `Compiler::compile_with_resolver` to provide module XML. The compiler
resolves nested references relative to the referring module and its
`xml:base` declarations. A fragment can select a stylesheet by `xml:id`.
The resolver receives the document URI without the fragment. The compiler
limits nesting to 128 modules and expansion to 2,048 module occurrences.

`xsl:include` inserts declarations at the reference position with the
including module's precedence. Each `xsl:import` introduces a lower precedence.
Later sibling imports outrank earlier ones. A module outranks every module
it imports, even when a lower rule has a higher explicit priority.

`xsl:apply-imports` searches only the current rule's imported subtree.
`xsl:next-match` selects the next lower rule in dispatch order. Both accept
`xsl:with-param` and fall back to the mode's built-in behavior.
An explicit priority makes a union one rule. Without it, matching branches
participate separately in `xsl:next-match`.

Higher-precedence named templates and global variables override lower
definitions. Output properties merge across levels. Attribute sets run
from lower to higher precedence. The highest-precedence namespace alias
wins, and schemas for a namespace are selected at its highest import level.

## Packages and component visibility

Use `Compiler::compile_with_packages` to supply a library alongside the
principal stylesheet. Package names identify library entries. Only the
host resolver loads resources for includes and imports.

```rust
use yax_db::xslt::{Compiler, PackageSource};

let library = [PackageSource {
    name: "urn:prices",
    version: "2.1",
    xml: prices_xml,
}];
let executable = Compiler::compile_with_packages(
    main_xml, "main.xsl", Default::default(), &library, |_| None,
)?;
```

An `xsl:use-package` with `package-version="2.*"` selects the highest
matching version. Exact versions, open and closed ranges and comma-separated
alternatives are supported. The linker checks the selected XML against
the library metadata, rejects dependency cycles and limits expansion to
512 package instances and 64 dependency edges along a path.

Each package has a component table keyed by kind, expanded name and function
arity. Public and final components become private to the using package by
default. Use `xsl:accept` to hide or re-export them. Within the defining
package, `xsl:expose` can publish selected names. Private helpers remain
available to their own callers even when another package uses the same name.

`xsl:override` redirects calls from the used package. The overriding body
can access the previous concrete implementation via `xsl:original`.
The compiler checks variable and function types and rejects overrides of
final components. Invoking a hidden abstract component raises `XTDE3052`.
The principal package controls external access to named templates and modes.

Remaining work includes complete template signature checks, isolation of
output definitions, whitespace rules and accumulators, and package-relative
resource resolution in the catalog runner.

## Stylesheet functions

The compiler registers each `xsl:function` by expanded QName and arity before
compiling XPath expressions. This supports forward references and mutual
recursion across modules. Higher import precedence wins for each arity.
Equal-precedence duplicates raise `XTSE0770`.

```xml
<xsl:function name="app:double" as="xs:integer">
  <xsl:param name="n" as="xs:integer"/>
  <xsl:sequence select="$n * 2"/>
</xsl:function>
```

With `app` bound to an application namespace and `xs` to XML Schema, call
`app:double(3)` or pass `app:double#1` to `for-each()`. XPath expression
contexts, including pattern predicates, can use `function-lookup()` and
`function-available()`. A call starts without a focus, current template
rule or current group. Its body sees its parameters, local variables and
stylesheet globals. XPath function conversion applies to arguments and
the raw result sequence. Result type mismatches raise `XTTE0780`.

The transformation caches converted arguments and results for `cache="yes"`
and `new-each-time="no"`. Node arguments compare by identity. Cache entries
last for the transformation and can grow with the number of distinct calls.
Recursion is limited to 256 active calls. Tail-call optimization, streamable
functions and complete override signature checking remain pending.

## Numbering

`xsl:number` counts in source document order even when templates process
a sorted sequence. Use `select` to choose a single node or omit it to
number the context node. The default count matches its kind and name.
`single` numbers the nearest matching ancestor or self, `multiple` numbers
each matching level, and `any` counts matches in document order. A matching
`from` node bounds the search and can itself contribute to the count.

```xml
<xsl:number level="multiple" count="chapter|section" format="I.01"/>
<xsl:number value="position()" start-at="0" format="001"/>
```

Use `value` for explicit numbers or a sequence. Formatting reuses XPath
integer pictures and ICU word formatting. The last format token, separator
and starting value repeat as needed. Unicode symbol series fall back to
decimal outside their range. Repeated sibling and document scans can be
quadratic when numbering every node in a large tree.

## Decimal formats

Declare [`xsl:decimal-format`](https://www.w3.org/TR/xslt-30/#element-decimal-format)
at the top level. Omit `name` to configure two-argument `format-number()`.
For a named format, pass its name as the third argument. The picture uses
the chosen format’s symbols.

```xml
<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:decimal-format name="price" decimal-separator="," grouping-separator="."/>
  <xsl:template match="/">
    <total amount="{format-number(1234.5, '#.##0,00', 'price')}"/>
  </xsl:template>
</xsl:stylesheet>
```

This produces `<total amount="1.234,50"/>`. The compiler groups declarations
by expanded name and resolves each property independently across imports.
Conflicting values at the highest applicable precedence raise `XTSE1290`.
The zero digit must start a Unicode decimal digit family (`XTSE1295`).
Active picture symbols must be distinct from one another and from the
digits in that family (`XTSE1300`). The resulting formats are shared with
XPath expressions, attribute value templates and `xsl:evaluate`.

## Source whitespace

Use `xsl:strip-space` to remove whitespace-only text children and
`xsl:preserve-space` to retain them. The default is preservation.

```xml
<xsl:strip-space elements="*"/>
<xsl:preserve-space elements="pre Q{urn:doc}code"/>
```

Higher import precedence wins first. Exact names outrank namespace and
local-name wildcards, which outrank `*`. Declaration order breaks ties
between overlapping wildcards. Opposite rules for the same expanded name
test at equal precedence raise `XTSE0270`. Unprefixed names use
`xpath-default-namespace`.

The processor respects inherited `xml:space="preserve"` until a descendant
resets it with `xml:space="default"`. It retains simple typed content and
removes ignorable whitespace in schema-defined element-only content.
Only XML whitespace characters qualify. Mixed text, temporary trees and
explicit result text are unchanged.

The initial selection and global context share a filtered tree when they
refer to the same source. Unchanged trees stay borrowed. When text nodes
are removed, a transient copy remaps preorder positions and type annotations
before XPath, matching and key construction. The record reader applies the
same rules to each record with its enclosing root.

## Keys and document lookup

A stylesheet can declare a named index and query it from XPath expressions
or use `key()` at the head of a match pattern.

```xml
<xsl:key name="by-author" match="book" use="author/@id"/>
<xsl:template match="catalog">
  <xsl:copy-of select="key('by-author', ('a1', 'a2'), .)"/>
</xsl:template>
```

The two-argument call searches the context node's document. The third
argument restricts results to that node and its descendants. The tree must
have a document node as its root. Results retain node identity and appear
once in document order.

Declarations with the same expanded name contribute across imports.
They must agree on collation and `composite`. A declaration supplies either
`use` or a sequence constructor. The processor atomizes the result in a
singleton focus for each matching node. With `composite="yes"`, the whole
sequence forms one ordered tuple, including the empty tuple.

The first lookup builds an in-memory index for that name and tree. Exact
element and attribute patterns can use the database name index. Lookup
checks typed equality within each candidate bucket. Scan-only execution
visits the node table and compares values without bucket filtering.
Circular key dependencies raise `XTDE0640`. The transformation retains
indexed trees until it finishes. Stylesheets declaring keys use materialized
input so a lookup can reach nodes outside the current record.

## Control flow and iteration

`xsl:if` and `xsl:choose` use XPath effective boolean values. The compiler
checks every branch for undeclared variables and invalid template calls.
Execution stops at the first true `xsl:when` and evaluates only its body.
An optional final `xsl:otherwise` supplies the fallback. Each branch has a
local scope. XPath expressions inherit the first supported URI in the nearest
`default-collation` list.

`xsl:for-each` evaluates its selection once and processes items in sequence
order, including atomic values, nodes, maps, arrays and functions. Each
iteration starts with the enclosing bindings and sets its own context item,
`position()` and `last()`. Nested loops restore the outer focus on exit.
Unsorted loops pull from the native XPath iterator when the body cannot
observe the total size. The executor buffers selections for sorting and
when focus size may be needed, including indirect template calls.

### Conditional output

Use [conditional content construction](https://www.w3.org/TR/xslt-30/#element-where-populated)
to surround a result with a header or footer, or to supply a replacement
when the ordinary instructions produce no significant items.

```xml
<xsl:template match="books">
  <list>
    <xsl:on-non-empty><heading>Titles</heading></xsl:on-non-empty>
    <xsl:where-populated>
      <xsl:for-each select="book">
        <title><xsl:value-of select="title"/></title>
      </xsl:for-each>
    </xsl:where-populated>
    <xsl:on-empty><missing/></xsl:on-empty>
  </list>
</xsl:template>
```

- `xsl:where-populated` filters individual items. A childless element is
  removed even if it has attributes. A parent with an empty child survives.
  Empty maps and zero-length strings are removed. Whitespace is significant.
- `xsl:on-non-empty` runs at its original position if any ordinary sibling
  produces a non-vacuous item. An empty element or empty map qualifies.
  Conditional branches cannot trigger one another.
- `xsl:on-empty` must come last. It replaces the entire vacuous result,
  including empty strings, empty documents and zero-length text nodes.
  Both conditional instructions accept either `select` or a body.

Both tests inspect nested array members and retain the original array when
it qualifies. Evaluation preserves node identity and lexical bindings.
The runtime buffers ordinary instruction results until the first qualifying
result. Filtering materializes the enclosed sequence. Non-streaming
`xsl:fork` evaluates its branches in source order.

### Dynamic XPath evaluation

[`xsl:evaluate`](https://www.w3.org/TR/xslt-30/#element-evaluate) evaluates
`xpath` in the calling stylesheet to obtain XPath source. The target expression
gets a separate focus and variable bindings. For example, the outer expression
reads a parameter from the stylesheet and the inner expression counts books.

```xml
<xsl:evaluate xpath="'count(book[@category = $category])'" context-item="."
              as="xs:integer" xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xsl:with-param name="category" select="$requested-category"/>
</xsl:evaluate>
```

Without `context-item`, the target has no focus. Map entries in `with-params`
use QName keys and override matching child parameters. Only public and final
stylesheet functions are visible. The target inherits decimal formats and the
default collation. Use `namespace-context` to take namespace bindings from a
node, `base-uri` to resolve relative references and `schema-aware="yes"` to
make imported schema types available. The `as` type uses function conversion.

Each instruction caches at most one compiled expression, keyed by source,
namespace bindings, base URI and schema awareness. The cache excludes runtime
values. Source longer than 64 KiB bypasses the cache.

Treat XPath source as executable code. Pass untrusted values as parameters.
Set `Options::disable_evaluation` to run `xsl:fallback` instead, or raise
`XTDE3175` if none is supplied. With evaluation enabled, catch malformed
XPath as `XTDE3160` and runtime errors by their original codes.

## Analyzing strings

Use `xsl:analyze-string` to process matching and intervening substrings
in input order. The `regex` and `flags` attributes are attribute value
templates. Double literal braces in a quantifier.

```xml
<xsl:analyze-string select="." regex="([A-Z]{{2}})-([0-9]+)" flags="i">
  <xsl:matching-substring>
    <code region="{regex-group(1)}" number="{regex-group(2)}"/>
  </xsl:matching-substring>
  <xsl:non-matching-substring><xsl:value-of select="."/></xsl:non-matching-substring>
</xsl:analyze-string>
```

Each branch sees its substring as `.`. Both kinds count toward `position()`
and `last()`, even if one branch is omitted. The processor buffers the
substrings to establish this focus. Empty matches advance the search by
one Unicode character without discarding intervening text.

`regex-group(0)` returns the whole match. Positive indices identify
capturing groups. Missing groups and non-matching branches return an
empty string. Nested analyses restore the outer captures on exit.
Dynamic calls through `regex-group#1` have no current captures.

### Stateful iteration

Use `xsl:iterate` to carry parameters between items. Declare the parameters
first, followed by an optional `xsl:on-completion` and the loop body.

```xml
<xsl:iterate select="order/line">
  <xsl:param name="total" select="0"/>
  <xsl:on-completion select="$total"/>
  <xsl:next-iteration>
    <xsl:with-param name="total" select="$total + number(@amount)"/>
  </xsl:next-iteration>
</xsl:iterate>
```

The selection and initial values use the outer focus. Each step sees the
current item, position and size. All arguments to `xsl:next-iteration` use
the same step's bindings. Parameters omitted from the update retain their
values. Local variables expire at the end of each step.

Normal exhaustion runs `xsl:on-completion` once with the final parameters
and absent focus. An empty selection uses the initial values. `xsl:break`
emits its result and exits the innermost loop without running completion.
Both transfers must be in tail position, including inside conditional
branches and `xsl:try` or `xsl:catch`. The loop pulls items lazily when the
body cannot observe the selection size. The XML reader supports
record selections, literal parameter initializers, local bodies and
completion expressions. Parameters that collect prior items can still grow
with the input.

## Copying and XML construction

Use `shallow-copy` to retain a tree while overriding selected nodes.
For example, this mode replaces each `status` attribute and preserves
the rest of the input.

```xml
<xsl:mode on-no-match="shallow-copy"/>
<xsl:template match="@status">
  <xsl:attribute name="status" select="'checked'"/>
</xsl:template>
```

The `deep-copy` rule copies the entire subtree without dispatching descendants.
An explicit `xsl:copy` evaluates its body for an element or document.
Use `xsl:copy-of` or the XSLT XPath function `copy-of()` for independent
copies with fresh node identities.

`xsl:element`, `xsl:attribute`, `xsl:namespace` and `xsl:processing-instruction`
accept attribute value templates for names. Use `xsl:document` to wrap
a sequence and `xsl:comment` to emit comment nodes. Supply namespaces
and attributes before children. The last attribute with a given expanded
name wins. Namespace fixup retains bindings needed by names even when
`copy-namespaces="no"` or `exclude-result-prefixes` omits other bindings.
Use `inherit-namespaces="no"` to limit propagation to children.

## Schema-aware construction

Import an inline `xs:schema` or supply a `schema-location` through
`Compiler::compile_with_resolver`. Only the host resolver can load external
schemas, including nested XSD imports and includes. XPath expressions and
typed bindings share the compiled registry. Use `Executable::result_context()`
to evaluate XPath over the result with the same schema definitions.

- `validation="strict"` requires a matching declaration. `lax` checks known
  declarations and accepts undeclared names.
- `type="xs:integer"` selects an explicit type. Use `xsl:type` or
  `xsl:validation` on literal result elements. Specifying both is an error.
- `default-validation` accepts `strip` (the default) or `preserve`.
  Stripping retains ID lookup while removing the type annotation.
  Explicit document validation checks document-wide identity constraints.

Match patterns reuse XPath sequence types. Examples include
`element(total, xs:decimal)`, `attribute(*, xs:integer)`,
`schema-attribute(id)` and `document-node(schema-element(order))`.
Named typed tests and schema declaration tests default to priority 0.25.
A typed wildcard defaults to 0. Predicates and multi-step patterns use 0.5.

XSD restrictions can replace emptiable mixed content with an inline simple
type. Later extensions and restrictions inherit the effective value facets
and complex attributes. Imports without an inline schema or location and
some complex derivations remain unsupported.

## Attribute sets and namespace aliases

```xml
<xsl:attribute-set name="metadata">
  <xsl:attribute name="source" select="@id"/>
</xsl:attribute-set>
<xsl:template match="book">
  <entry xsl:use-attribute-sets="metadata" kind="book"/>
</xsl:template>
```

Sets see global bindings and the caller's focus. Declarations with the same
name merge in stylesheet order. Referenced sets run first, then the set's
own attributes. Literal attributes and later constructed attributes override
earlier values. Use unprefixed `use-attribute-sets` on `xsl:element` and
`xsl:copy`. The reader uses the full tree when a stylesheet declares sets.

`xsl:namespace-alias` maps the namespace identified by `stylesheet-prefix`
to the one identified by `result-prefix`. Both accept `#default`. The compiler
rewrites literal result names and namespace bindings. XPath, computed names
and copied source nodes keep their original namespaces.

## Sorting and grouping

Use leading `xsl:sort` instructions on `xsl:for-each`, `xsl:apply-templates`,
`xsl:for-each-group` or `xsl:perform-sort`. Keys see the original position
and size. Bodies see the sorted positions. The shared stable merge sort
preserves input order on ties and supports multiple keys, numeric and text
conversion, ascending or descending order, language and case preferences,
and explicit collations. Sort keys and populations are buffered in memory.

`xsl:for-each-group` supports `group-by`, `group-adjacent`,
`group-starting-with` and `group-ending-with`. Key-based grouping accepts
composite keys. A non-composite `group-by` item can join several groups but
appears only once per key. Group sort keys and bodies see the first member,
`current-group()` and, for key-based groups, `current-grouping-key()`.
Nested groups restore the enclosing group on exit. The grouping functions
are scoped to XSLT. Boundary patterns support the native node patterns and
item predicates such as `.[. instance of xs:string]`.

## Merging

[`xsl:merge`](https://www.w3.org/TR/xslt-30/#element-merge) takes one or more
sources followed by an action. Each source selects one input sequence per
anchor. Use `for-each-item` for XPath items or `for-each-source` for document
URIs resolved by the host. Without either attribute, selection uses the
enclosing focus.

```xml
<xsl:merge xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:merge-source name="orders" select="orders/order">
    <xsl:merge-key select="@customer"/>
  </xsl:merge-source>
  <xsl:merge-source name="credits" select="credits/credit">
    <xsl:merge-key select="@customer"/>
  </xsl:merge-source>
  <xsl:merge-action>
    <account id="{current-merge-key()}" orders="{count(current-merge-group('orders'))}">
      <xsl:copy-of select="current-merge-group()"/>
    </account>
  </xsl:merge-action>
</xsl:merge>
```

Each key sees a singleton focus. Corresponding keys must agree on sort
options. Inputs must already be ordered (`XTDE2220`) unless the source
requests `sort-before-merge="yes"`. The executor merges pairs of runs,
preserving source, anchor and item order for ties. Each action sees the
first group member as its context item and the group position and count
through `position()` and `last()`. Nested merges restore the enclosing group.
Pass group values explicitly across template and function calls.

Tree execution materializes the runs and groups. The reader API
`transform_merge_readers_into(inputs, options, writer)` accepts a
`HashMap<String, R>` for `R: BufRead`. Select a named initial template
containing a merge with presorted, streamable `for-each-source` inputs.
Bind each resolved URI once. Each input retains one record and its selected
rows. The processor collects one equal-key group, preserving tie order by
source, anchor and row. An out-of-order input raises `XTDE2220`.
Sorting, schema validation and merge-source accumulators require tree execution.

## Accumulators

Declare an [accumulator](https://www.w3.org/TR/xslt-30/#accumulators)
at the top level and list it in `use-accumulators` on the initial mode.
Use `#all` to enable all declarations. The default list is empty.

```xml
<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
                xmlns:xs="http://www.w3.org/2001/XMLSchema" exclude-result-prefixes="xs">
  <xsl:mode use-accumulators="items"/>
  <xsl:accumulator name="items" as="xs:integer" initial-value="0">
    <xsl:accumulator-rule match="item" select="$value + 1"/>
  </xsl:accumulator>
  <xsl:template match="section">
    <count><xsl:value-of select="accumulator-after('items') - accumulator-before('items')"/></count>
  </xsl:template>
</xsl:stylesheet>
```

The example counts descendant items in each section. The initial expression
runs with the tree root as its context. Each rule sees the visited node and
the previous `$value`. The last matching rule for each phase wins.
`accumulator-before()` returns the value after the start rule and
`accumulator-after()` returns the value after descendants and the end rule.
Attributes and namespace nodes have no traversal events.

The transformation caches values per tree and expanded name. Ordinary
lookups advance only as far as requested. Rules can read previously computed
values, including those of other accumulators. A circular dependency raises
`XTDE3400`. The cache is discarded after the transformation.

`xsl:source-document` and URI-based merge sources have their own
`use-accumulators` lists. Temporary trees and `doc()` resources allow all
accumulators. A standalone `xsl:copy-of` result can retain source values
with `copy-accumulators="yes"`. XPath `copy-of()` retains them automatically.
The streaming reader supports literal initial values and scalar updates
on named element patterns in record loops and template dispatch. It
advances through unselected records too. Each new record inherits the
previous end values without replaying the document or root start event.
Other accumulator plans require tree execution.

## Streaming XML input

Use `Executable::transform_reader` with a buffered XML reader. Call
`streams_input(&options)` before opening the input to check reader eligibility.
For example, this template qualifies.

```xml
<xsl:template match="/" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <rows>
    <xsl:for-each select="catalog/book">
      <row id="{@id}"><xsl:value-of select="title"/></row>
    </xsl:for-each>
  </rows>
</xsl:template>
```

To write UTF-8 XML incrementally, pass a writer to
`transform_reader_into(reader, options, writer)`. This produces the XML
equivalent of `transform_reader` followed by `Document::write_xml`. It
does not apply `xsl:output` settings. A late error may leave a partial
document. Use a temporary file when publication must be atomic.

The reader splits an element path at the deepest safe child step. For
`r/group/item`, it retains one item with its ancestor names, attributes
and namespace context. For `r/group/item[1]`, it keeps the group so the
predicate sees all siblings. Running accumulators use direct child records
to preserve traversal order. The planner supports record-local filters,
unsorted loops, local bindings, template dispatch,
stateful iteration and all four grouping forms. An exact root template can
dispatch a relative child selection into the reader. The root header
distinguishes a matching empty root from a different root.

Literal wrappers and `xsl:element` can surround a selection when their
names, namespaces and attributes are independent of the input. Within
a record, the reader can evaluate dynamic names, attributes, namespaces
and record-local attribute sets using the ordinary constructor code.
The writer retains one output batch, preserving wrapper
namespaces and spacing between atomic results across batches.

For example, reject fallback before consuming a potentially large input.

```rust
let options = yax_db::xslt::Options::default();
if !executable.streams_input(&options) {
    return Err("stylesheet requires a tree".into());
}
executable.transform_reader_into(reader, options, writer)?;
```

### Streamed grouping

The reader supports composite keys, nested grouping over `current-group()`
and record-local patterns such as `group-ending-with="a[@v &lt; 0]"`.
Sibling-position tests such as `a[1]` require a complete sibling focus.
Exact root templates can group copied records using `copy-of(a)` or
`a/copy-of()`.

Adjacent groups and groups with start or end patterns normally release their
members at each boundary. When the group body needs `last()` or groups
are sorted, the reader retains completed groups, sets the group count
and uses the tree evaluator's stable sort before emitting results.
Explicit streamability checks still reject sorting streamed nodes.
Non-adjacent `group-by` retains
all groups until end of input to preserve first-seen order. Its memory
usage can grow with the entire population, even with incremental XML
output. Iteration parameters that accumulate every item can also exhaust memory.
`transform_reader` also retains the complete result document.

Global dependencies, sorting, positional record filters, `last()`, and
cross-record navigation can require the complete tree. Both principal
reader methods fall back for unproven plans. Check `streams_input` to
reject such plans before reading. The explicit source and merge reader
methods reject unsupported plans. Use `transform_streaming` for a principal
result tree with no input fallback. Raw sequence delivery is unsupported.

Eligible `count()`, `exists()` and `empty()` calls inspect element events
directly, including nested descendant matches. Aggregate branches of
`xsl:fork` share one traversal and emit results in branch order. Numeric
reductions can retain one input record. Nested template dispatch stays
within that record and mode. Use `snapshot()` to retain a detached copy
with its ancestor path, excluding siblings.

`Compiler::compile_streaming` checks declared streamable modes and
streamed source documents. It reports `XTSE3430` for detected violations
such as competing consuming operands and `UNSUPPORTED` for expressions
it cannot classify. These partial posture and sweep checks do not
guarantee an executable reader plan. Ordinary compilation continues to
allow tree execution.

### Incremental XPath plans

The planner splits paths where the remaining expression can run independently
on each record. A general comparison against a literal, such as
`r/item/price > 100`, combines batch results with logical OR. This also
applies to `!=`, which needs only one unequal pair. An empty selection
returns false. Once a comparison succeeds, the reader still checks the
remaining XML for well-formedness.

Eligible filters, computed steps, simple maps and set operations run
within each batch. A union combines the two sets of candidate element
names and uses the shallower fixed depth, when present, to preserve
document order and node identity. Eligible `count()`, `empty()`
and `exists()` calls over nested union, intersection and difference
expressions check membership at each element start. Paths can overlap
without double counting. For a source path combined with a constructed
global variable, the reader applies the set operation separately to
the two disjoint trees and emits the global result once.

For `round(avg(r/item), 2)`
the aggregate spans all batches and rounding runs once at the end.

Each `head()`, `tail()`, `remove()` and `subsequence()` stage tracks its
own position across batches. For example,
`subsequence(r/item, $start, $length)[position() mod 2 = 1]` selects
alternate items starting with the first item in the window. A simple
map after the filter sees positions in the filtered sequence.

The reader evaluates source-independent bounds once per transformation
using XPath rounding and type conversion. Bounds can reference global
variables and stylesheet parameters. Pass atomic values in
`Parameters::global` to `Executable::transform_streaming_with_parameters`
to reuse a compiled stylesheet with different bounds. Bounds that read
the source and predicates requiring the final sequence size still need
a tree.

`insert-before()` can stream either sequence operand. For
`insert-before(r/item, $pos, $extra)`, the reader evaluates the position
and extra items once, then counts input items across batches. Positions
below one prepend. Positions beyond the sequence append, including on
empty input. For `insert-before($fixed, 2, r/item)`, the reader splits
the fixed sequence and emits its two parts around the streamed items.
Downstream filters, maps and aggregates see the combined sequence.
The position and the other operand must be independent of the source.

A sequence such as `(0, data(r/item), 9)` emits its fixed prefix and
suffix once, even for an empty document element.

### Streamed deep equality

For `deep-equal(r/a, $expected)` and the reversed argument order, the
reader evaluates the fixed sequence once. Each batch is compared with
the corresponding slice of that sequence using the XPath evaluator's
node, atomic, map and array equality rules. End of input confirms that
the lengths match. A mismatch does not stop XML validation.

The collation can come from a parameter or the stylesheet default.
When both sequences are fixed, the reader can instead stream the
collation argument, retaining at most two items to detect a cardinality
error. Two independent source selections require tree execution.

### Dynamic XML construction

The reader can build an element or attribute when one field depends on
the streamed source. This includes computed names, namespace URIs,
separators, attribute values and literal result attribute templates.
For example, `<summary entries="{count(r/a)}"/>` keeps a count, while
`<xsl:attribute name="ids" select="r/a/@id" separator="|"/>` retains
the complete joined value until the start tag can be written.

Eligible expressions around `head()` use the first matching record and
continue checking the remaining XML. Other selections combine batches in
document order. The reader and tree evaluator share the rules for merging
adjacent text nodes, inserting separators and fixing up namespaces.
Streamable attribute sets must declare `streamable="yes"` and pass static
checks, including referenced sets.

A header that needs independent traversals or a second pass over the
source for its children has no incremental plan.

### Streamed set operations

The reader evaluates `union` (or `|`), `intersect` and `except` by node
identity. For nested operations mixing source paths with constructed
globals, it applies the same expression separately to each tree domain.
It combines the results before applying filters, simple maps and windows.
For example, `(//item | $extra)[position() mod 2 = 0]` counts across
record boundaries and continues into the fixed nodes. An empty source
selection still evaluates the fixed side.

Ancestor sets need shared identities across records. For projections
such as `(//a/ancestor::* intersect //b/ancestor::*) ! name()` and
`//a/ancestor::*/@id except //b/ancestor::*/@id`, the reader keeps one
tree of relevant element headers, attributes and ancestor paths. It
retains peers needed for numeric child predicates and validates skipped
XML. It evaluates the set at end of input. Memory grows with retained
headers. Expressions needing complete ancestor content cannot use this
plan.

### Descendant selections

A crawling path can select an element and its descendants. For
`//ITEM/PRICE`, the reader starts a batch at an outermost `ITEM`, keeps
the complete subtree and evaluates the path once with its ancestor
elements in scope. Nested matches stay in the same batch. This preserves
order, namespace bindings and node identity for overlapping paths.
The next sibling can be processed independently.

The same plan supports `descendant::PRICE`, `//PRICE/data()`,
`//PRICE/number()`, `//ITEM/copy-of()` and `outermost(//ITEM)`.
Set operations and aggregate forks can share boundaries. The XML reader
validates skipped elements and continues checking input after a match.

Memory depends on the largest retained subtree and its ancestor path.
If the document element matches, that subtree can span the document.
Positional predicates at a descendant boundary, cross-record navigation
and accumulator rules that need skipped elements still require a different
plan or tree execution. In a streamable group, a nested loop cannot
repeatedly consume the enclosing `current-group()`. The static checker
reports `XTSE3430` for that use.

### Array constructors

The reader supports one source-dependent operand in a square or curly
array constructor. For example, `[(), data(r/item), (7, 8)]` always has
three members. With `array { (), data(r/item), (7, 8) }`, each item
becomes a separate member. Fixed operands run once per transformation,
even when the streamed selection is empty.

Wildcard lookup (`?*`) concatenates member sequences without unwrapping
nested arrays. `array:flatten()` unwraps them recursively. Both can feed
positional filters and simple maps across batches. XML output, numeric
aggregates and `array:size()` can consume the constructor without retaining
the full array. When a consumer needs an array item, such as an
`xsl:for-each` over the array itself, the reader retains its members until
the end of input. Indexed lookup currently uses that same representation.

### Conditional execution

For `xsl:if`, `xsl:choose` and XPath `if`, the reader can choose a plan
before reading XML when the test depends only on stylesheet parameters,
global variables or other source-independent expressions. It tests
`xsl:when` arms in order and initializes only the selected branch. A
constant result is emitted once, including when the source has no
matching records.

For `if ($flag) then count(//item) else sum(r/price)`, only the chosen
aggregate runs. For `if (r/price = 0) then "free" else "paid"`, the
comparison runs across batches. The reader uses its final result to
evaluate the selected expression once, preserving XPath error handling
and `xsl:value-of` separators.

A filtered node test such as `if ((r/a)[position() mod 2 = 0])` counts
positions across records. The reader can also test copied nodes and
eligible ancestor or attribute selections. Only node sequences use
existence as their boolean value. Atomic results follow XPath effective
boolean value rules.

A single `xsl:when` or `xsl:if` can compare an aggregate such as
`count(r/a) gt 1` and choose between source-independent bodies. A
completed XPath conditional can feed a simple map, `xsl:for-each` or
`xsl:apply-templates`. The selected sequence supplies the focus size
and positions, including for atomic template matches.

An element existence test such as `exists(//item)` can instead inspect
start events. In that case the selected body must be independent of the
source. The reader validates the rest of the XML even after a match.
A test that consumes the document followed by a second traversal still
requires tree execution. Conditions within a record use the ordinary
XPath evaluator and can inspect that record.

### Conditional content construction

The reader applies the [conditional output](#conditional-output) rules
across records. With a source-independent prefix, it can select a final
`xsl:on-empty` or `xsl:on-non-empty` branch before reading the XML. It
still checks the input for malformed XML when the branch is skipped.

For a streamed `xsl:sequence` or record-local `xsl:for-each`, the reader
holds the undecided prefix until a significant item arrives. It then
emits pending `xsl:on-non-empty` branches in their original positions
and continues with subsequent records. At end of input, `xsl:on-empty`
replaces a wholly vacuous prefix.

`xsl:where-populated` filters individual results before the sibling tests.
When it filters a constructed wrapper, the reader retains that result
element until it can inspect its children. A prefix outside a nested
branch wrapper can also require buffering the output. Plans with multiple
independent source traversals still require tree execution.

### XPath classification

The classifier tracks two properties from the [XSLT streamability rules](https://www.w3.org/TR/xslt-30/#streamability).
Posture describes where the result nodes can occur. Sweep describes
whether evaluating the expression advances the input.

| Expression | Posture | Sweep |
| --- | --- | --- |
| `@id` | Grounded | Motionless |
| `../..` | Climbing | Motionless |
| `a union b` | Crawling | Consuming |
| `//a` | Crawling | Consuming |
| `//a/data()` | Grounded | Consuming |
| `if (@flag) then count(a) else count(b)` | Grounded | Consuming |
| `count(a) + count(b)` | Roaming | Free-ranging |

Mutually exclusive branches may each consume input. Sequential operands
compete for the same reader. A filter on streamed nodes must be motionless.
For example, `a[@id]` can inspect the start tag, while `a[last()]` needs
the sequence size. The classifier tracks local variable bindings, set
operations, maps, arrays and functions that pass through node sequences.
For unclassified stylesheet functions (XSLT 3.0 §19.8.5.1),
an atomic parameter such as `xs:decimal*` atomizes streamed nodes. Passing
them to an `element()*` parameter raises `XTSE3430`. Calls with unresolved
signatures and streamed arguments remain unsupported. Classification alone never enables reader execution.

## Variables and parameters

Use `xsl:variable` for global or local values. Supply stylesheet parameters
to `Executable::transform_with_parameters` using expanded QNames and XDM
sequences. For example, a stylesheet declaring
`<xsl:param name="title" required="yes"/>` accepts the following binding.

```rust
use yax_db::{Document, query::{Atomic, Item, Node, QName}, xslt::{Executable, Options, Parameters}};

fn with_title(exe: &Executable, doc: &Document) -> Result<Document, yax_db::xslt::Error> {
    let mut params = Parameters::default();
    params.global.insert(
        QName { uri: String::new(), local: "title".into() },
        vec![Item::Atomic(Atomic::String("Books".into()))],
    );
    exe.transform_with_parameters(Node::stored(doc, 0), Options::default(), params)
}
```

- Global values are cached per run. Forward references use the global focus.
  The compiler checks lexical scope and execution detects circular dependencies.
- Template parameters precede ordinary instructions. Pass values with
  `xsl:with-param` on `xsl:call-template` or `xsl:apply-templates`.
  `Parameters::template` supplies initial values. Tunnel values pass through
  intermediate calls until overridden. Use `Parameters::tunnel` to seed them.
- A `select` expression preserves XDM values. Content without `as` constructs
  a temporary document. With `as`, sequence constructors preserve individual
  items and use XPath function conversion. An empty untyped binding defaults
  to the empty string. An explicitly typed empty binding defaults to `()`.
- Use `Compiler::compile_with_static_parameters` for atomic static parameters.
  Non-atomic static values remain unsupported.

## Conditional inclusion and shadow attributes

The compiler processes [conditional inclusion](https://www.w3.org/TR/xslt-30/#conditional-inclusion)
before linking declarations or compiling template bodies. Use `use-when` on
XSLT instructions and `xsl:use-when` on literal result elements. A false
condition excludes the entire subtree, including nested static expressions.
On the stylesheet root it excludes only the children. An excluded import
or include never calls the module resolver.

```xml
<xsl:param name="debug" static="yes" select="false()"/>
<xsl:param name="field" static="yes" select="'title'"/>
<xsl:template match="book">
  <trace xsl:use-when="$debug">Reading book</trace>
  <xsl:value-of _select="{$field}"/>
</xsl:template>
```

A shadow attribute such as `_select` supplies a static value template. Its
expanded text replaces any ordinary `select` before XPath compilation. Here
the compiled expression selects the `title` child of each book. Underscored
attributes on literal result elements retain their ordinary names.

Static expressions have no source focus. They see preceding static bindings
in stylesheet tree order, including those from included and imported modules.
An inconsistent later declaration with higher import precedence raises
`XTSE3450`. The compiler keeps the original source locations for diagnostics.

## Boundaries and ownership

The sibling `src/xslt/` module keeps stylesheet syntax and execution together.
Expose narrow crate-private operations from the [query engine](query-engine.md)
where the public API lacks the necessary access.

| Proposed component | Responsibility |
| --- | --- |
| `compiler.rs` | Load stylesheet modules, resolve static contexts and compile declarations into an immutable `Executable`. |
| `patterns.rs` | Compile match patterns and test candidate items. |
| `templates.rs` | Index rules by mode and node test, resolve conflicts and select built-in rules. |
| `instructions.rs` | Represent sequence constructors, literal result elements and calls with source locations. |
| `execute.rs` | Own per-run state, dispatch templates and evaluate compiled XPath. |
| `output.rs` | Construct result trees, handle result destinations and invoke shared serialization. |
| `error.rs` | Preserve standard error names, phases, locations and nested XPath diagnostics. |

The Rust entry point is `xslt::Compiler::compile`, returning an
`xslt::Executable`. Its `transform` method takes a source `query::Node` and
run options. The first convenience API returns an owned principal `Document`.
Internally, instructions produce XDM sequences. Raw results retain source node identity and lifetimes.

An executable owns compiled instructions, expanded QNames, XPath plans and
module locations. It never owns a source snapshot, caller focus or a
document-local name ID. Each run owns its globals, key tables, output
destinations and evaluation state. Borrow source nodes for the duration of
the run and respect the snapshot's reader lifetime. Transformation does
not edit or publish the source.

## Compilation

1. Decode XML with the existing importer. Identify XSLT instructions by
   namespace URI. Retain module URI and source spans through parsing so
   diagnostics can identify an attribute expression within the stylesheet.
   The stored node table alone does not provide lexical source locations.
2. Build the static context at each instruction. Track in-scope namespaces,
   effective base URI, `xpath-default-namespace`, default collation, version
   and whitespace rules. The default namespace of a literal result element
   does not implicitly become the XPath default element namespace.
3. Register declarations before linking references. Compile XPath attributes
   with [`StaticContext::compile`](../src/query/static_context.rs) and
   `Language::XPath`. Validate variable visibility against stylesheet scope.
   Bind [stylesheet functions](#stylesheet-functions) and `current()` during evaluation.
4. Compile patterns separately from selection expressions. Compile each
   attribute value template into literal and expression segments, respecting
   escaped braces and XPath quoting. Keep explicit text, stylesheet
   whitespace stripping and source whitespace stripping distinct.

The compiler follows [XSLT 3.0 section 3.9.2](https://www.w3.org/TR/xslt-30/).
Versions 2.0 and 3.0 share the same execution rules and XPath evaluator.
Validate `version` on XSLT elements and `xsl:version` on literal result
elements as decimal values. Malformed versions raise `XTSE0110`. Other
numeric versions remain unsupported. The catalog profile stays at 3.0,
so cases requiring an exclusively 2.0 processor remain out of scope.

## Matching and execution

Begin with `/`, element and attribute names, wildcards, `text()` and
`node()`. Extend to unions, paths and predicates with tests for sibling
position and ancestor context. A pattern asks whether a given item matches.
Evaluating the same text as a relative XPath from that item can select
its children instead.

For each mode, shortlist rules by node kind and expanded name. Include
wildcard and general patterns. Test candidates, then rank matches by import
precedence and explicit or computed priority. Resolve remaining ties using
the mode's `on-multiple-match` policy, normally the last declaration.
The current rule records its rank and imported subtree for subsequent dispatch.
When no rule matches, the current mode selects the built-in rule.
The default policy is `text-only-copy`.

Use an explicit stack of execution frames. Each frame holds its instruction
position, lexical bindings, focus, current mode and rule, parameters and
output destination. Use [`DynamicContext::set_focus`](../src/query/dynamic_context.rs)
for the item, one-based position and size of the selected sequence.
Preserve the item at XPath expression entry for `current()` when predicates
change the focus. A named template call preserves focus. Applying templates
establishes a new focus for each selected item.

Replace a frame for a tail call only when no result checks, pending output
or cleanup remain. Keep continuations for remaining siblings and closing
elements. Reuse the query engine's pull iterators where practical. Buffer
when sorting or determining an unknown sequence size requires it. Lazy
iteration over an existing tree does not establish XSLT streamability.

## Results and integration

Use [`DocumentBuilder`](../src/storage.rs) for constructed trees. Share
namespace fixup, node copying and adjacent-text handling with XQuery where
their rules agree. Keep `xsl:sequence` values intact until a construction
boundary. Implement `xsl:value-of` atomization and separators explicitly.
The [shared serializer](../src/query/functions/data/serialize.rs) accepts a
sequence and resolved output parameters.

### Principal output

The compiler merges [XSLT output declarations](https://www.w3.org/TR/xslt-30/#serialization)
by expanded name. Conflicting scalar settings raise `XTSE1560`. Character maps
can reference later declarations. Use `Compiler::compile_with_resolver` to
supply parameter documents by URI. The default compiler performs no file or
network reads.

- `transform` always returns an owned document.
- `transform_sequence` follows `build-tree` unless the caller overrides it.
  JSON and adaptive methods default to raw sequences. An explicit
  `item-separator` applies at the root of each output that declares it.
- `transform_serialized` returns Unicode text. `transform_bytes` applies the
  declared encoding. A Unicode byte-order mark appears as U+FEFF in text.
- `serialize` and `serialize_bytes` accept an existing sequence and an
  optional output QName. Without a method, the first element of a document
  can select HTML or XHTML. The fallback is XML.

### Map constructors

Use `xsl:map-entry` on its own for a singleton map. Wrap a sequence of
maps in `xsl:map` to combine their entries. An empty constructor produces
an empty map.

```xml
<xsl:variable name="by-id" as="map(*)">
  <xsl:map>
    <xsl:for-each select="book">
      <xsl:map-entry key="string(@id)" select="author"/>
    </xsl:for-each>
  </xsl:map>
</xsl:variable>
```

Each key must atomize to one atomic value. The value keeps the entire
sequence, including node identity and empty sequences. Supply the value
with either `select` or a sequence constructor. Combining both raises
`XTSE3280`. A non-map item in `xsl:map` raises `XTTE3375`. Duplicate keys
raise `XTDE3365` using the same key comparisons as XPath `map:merge()`.

### Messages and assertions

Use `xsl:message` for diagnostics and `xsl:assert` for a condition that must
hold. Both accept `select` followed by a sequence constructor. Each diagnostic
builds a separate document, preserving elements, comments and text.

```xml
<xsl:message select="'Processing', @id"/>
<xsl:assert test="exists(title)" error-code="app:missing-title" xmlns:app="urn:books">
  <missing id="{@id}"/>
</xsl:assert>
```

Assertions are disabled by default. Enable them for an individual run.

```rust
let options = yax_db::xslt::Options {
    enable_assertions: true,
    ..Default::default()
};
let run = executable.transform_results(Some(source), options, Default::default(), None, None);
let messages = match &run {
    Ok(results) => &results.messages,
    Err(error) => &error.messages,
};
for message in messages {
    println!("{} {}", message.code.local, message.content.string_value());
}
```

The engine collects messages in emission order without writing to a console.
Use `message.content.write_xml(...)` for markup. Principal-only methods
discard diagnostics on success. Failed assertions raise `XTMM9001` and
`terminate="yes"` raises `XTMM9000` unless `error-code` supplies a QName.
Disabled assertions skip the test and content. Successful assertions skip
the content. A dynamic error constructing diagnostic content is reported as
text. Unsupported instructions still fail the transformation.

### Error handling

Use `xsl:try` around the operation that can fail. Each `xsl:catch` may
return a sequence with `select` or construct its result in the body.

```xml
<xsl:try xmlns:err="http://www.w3.org/2005/xqt-errors" select="doc('books.xml')">
  <xsl:catch errors="err:FODC0002"><missing file="books.xml"/></xsl:catch>
  <xsl:catch select="error($err:code, $err:description, $err:value)"/>
</xsl:try>
```

The first matching handler runs with the original focus. Error names can
be QNames, EQNames or wildcards such as `err:*`, `*:FODC0002` and `*`.
Omitting `errors` catches any eligible dynamic error. Errors in a handler
propagate to the enclosing try. Static errors, unsupported instructions
and failures initializing global variables or parameters bypass local handlers.

`$err:value` preserves the sequence passed to `fn:error()`, including node
identity. Terminating messages and assertions supply the diagnostic document
and remain in the message log. `$err:additional` is empty. Use
`Compiler::compile_named` to identify the principal module in `$err:module`.
Line and column numbers are one-based and refer to the instruction's opening
tag. When a more precise location is unavailable, the handler reports the
enclosing try location.

The default rollback discards the failed body's partial sequence. With
`rollback-output="no"`, a matching handler can recover before output starts.
After output starts the attempt raises `XTDE3530`, which an outer try can
catch. Completed secondary results remain available unless the handler
replaces them. Incomplete destinations are released.

`xsl:source-document` loads host-supplied XML and accepts
an XML ID fragment. For incremental input, select a named initial template
and call `transform_source_reader_into(uri, reader, options, writer)`.
The template must wrap a single streamable source instruction with a
matching literal URI and an eligible record plan. Fragment selection and
schema validation are unavailable on this path.

Bind document nodes in `Parameters::documents` and bytes in
`Parameters::text_resources` for XPath `doc()` and `unparsed-text()`.
The host provides the URI keys. These bindings grant no filesystem access.
Use `transform_results_with_resources` to supply a `DynamicContext` with
a host-controlled document resolver. Explicit document bindings take
precedence over the resolver.

### Secondary results

Use `Executable::transform_results` to collect every output in memory.
Each `ResultDocument` exposes its XDM `items` and retains its own effective
serialization settings for `serialize()` and `serialize_bytes()`.

```xml
<xsl:output name="plain" method="text"/>
<xsl:template match="/">
  <index>
    <xsl:for-each select="books/book">
      <xsl:result-document href="titles/{@id}.txt" format="plain">
        <xsl:value-of select="title"/>
      </xsl:result-document>
      <entry id="{@id}"/>
    </xsl:for-each>
  </index>
</xsl:template>
```

For a source containing a book with `id="42"`, read its title like this.

```rust
let results = executable.transform_results(
    Some(source), Default::default(), Default::default(), None,
    Some("file:///exports/index.xml"),
)?;
let index = results.principal.serialize()?;
let title = results.secondary["file:///exports/titles/42.txt"].serialize_bytes()?;
```

Relative destinations resolve against the invocation's base output URI,
including inside another result document. Without a base, `current-output-uri()`
starts empty and relative secondary keys use `memory:/principal.xml` as their
base. Omitting `href` targets the principal result. Writing twice to a
normalized destination raises `XTDE1490`. A result document in a temporary
tree such as a variable initializer raises `XTDE1480`.

The host controls publication. Validate destinations against application
policy before writing any bytes. Principal-only convenience methods discard
secondary results. Use `transform_results_with_resolver` to supply XML for
dynamic `parameter-document` references. These resolve relative to the
stylesheet module. Extension serialization methods and tracking reads of
external documents for `XTDE1500` remain pending.

### XPath integration

The [current transform adapter](../src/query/functions/data.rs) accepts
`stylesheet-location` and `source-node`, invokes a registered Rust function
and returns a map containing `output`. Preserve `query::Stylesheet` and
`bind_stylesheet`. Add a separate compiled-stylesheet registration method
backed by a shared registry of callbacks or immutable executables. Define
replacement by URI consistently for both registration methods.

Route the Rust API and [`fn:transform()`](https://www.w3.org/TR/xpath-functions-31/#func-transform)
through the same executor. Start with the two existing options and document
delivery. Add stylesheet text and node sources, initial modes and templates,
parameters, raw and serialized delivery, then secondary results. Test option
conflicts and output map keys before widening the runner's capability gates.

Require explicit host resolvers for stylesheet modules and external inputs.
Resolve relative references against the referring module's base URI.
Reject include cycles and disallowed access. Collect secondary outputs by
absolute URI, reject duplicate destinations and leave file publication to
the host. No query or stylesheet should gain implicit filesystem or network
access.

## Database integration

Use existing XPath indexes for selection. Template dispatch indexes rules,
while `xsl:key` indexes values computed for a particular source tree.
Build key tables on demand per transformation, keyed by tree identity and
expanded key name. Respect the key's collation, multiple values, uniqueness
of returned nodes and document order. Never reuse node positions across
generations. Benchmark before introducing persistent key indexes or a
cross-run stylesheet cache.

## Delivery and acceptance

1. **Runner.** The [XSLT catalog adapter](xslt-conformance.md) tracks the
   pinned suite inventory and a separate native execution baseline with
   processor capabilities and per-case outcomes.
2. **First transformation.** Run the example above through Rust and
   `fn:transform()`. Cover built-in rules, mode isolation, priority ties,
   namespace aliases in source prefixes, empty selections, `position()`
   and `last()`. Require identical indexed and scan results and diagnostics.
3. **Core language.** Extend pattern and function coverage. Test static and dynamic
   errors by QName and phase. Record implementation gaps separately.
4. **Advanced features.** Complete package isolation, general accumulator and merge
   streaming, and broader schema coverage.
   Extend streamability analysis beyond independent child records and
   test peak memory with large adjacent groups and result sequences.

For each milestone, compare against the preceding XSLT baseline and run
the [existing regression profiles](qt-conformance.md#2-run-and-compare).
Measure cold compilation separately from repeated execution, result
construction and serialization. Include deep trees, many competing rules
and large sibling sequences. Track peak memory and verify that execution
leaves stored inputs unchanged.
