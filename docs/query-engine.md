# A shared native XPath and XQuery engine

**Incremental implementation.** Build one engine with XPath 3.1 and XQuery 3.1
entry points. Track implementation progress in the [roadmap](../TODO.md).

## Current typed subset

The experimental [Rust API](../src/query/mod.rs) parses both languages into
a shared AST. `StaticContext::compile` resolves namespace prefixes and checks
function names and arities. Unknown functions raise `XPST0017`. Use
`StaticContext::variable_name` to expand a lexical variable name without
the leading `$`. Use `DynamicContext::bind` for external
variables and `set_focus` for an item, one-based position and size.
Diagnostics carry an `ErrorCode`, an `ErrorPhase`, a byte offset and
one-based line and character column. Unsupported syntax and execution gaps
are distinct from [standard errors](qt-conformance.md#5-standard-error-codes).

- Both entry points support literals, nested comments, sequences, variables,
  sequential `let` bindings, simple `for … return` expressions, quantified `some` and `every` expressions, context
  items and named paths using
  `/`, `//` and `@`. XQuery accepts version declarations for 1.0, 3.0 and 3.1
  using the same native language subset. XQuery normalizes physical CRLF and CR
  line endings to LF before decoding character references. An explicit `&#13;`
  remains a carriage return. Malformed references raise `XPST0003` and numeric
  references to invalid XML characters raise `XQST0090`.
- Both languages support nested `if (condition) then expression else expression`.
  The engine parses both branches and evaluates only the selected one.
  For example, `if (exists(@price)) then xs:decimal(@price) else ()`
  returns an empty sequence when the attribute is absent. Parenthesize a
  branch that returns a sequence, as in `if ($ok) then (1, 2) else ()`.
  A condition without an effective boolean value raises `FORG0006`.
- Functions include `count`, `exists`, `empty`, `data`, `string`, `boolean`,
  `true`, `false`, `not`, `position` and `last`. Conversions cover atomization,
  string values and effective boolean values.
- [Core functions](../src/query/functions/) include numeric rounding,
  `number`, `sum`, `avg`, `min` and `max`. For example, `sum(/order/item/@price)`
  atomizes the attributes and converts untyped values to doubles.
  Year-month duration aggregates accumulate signed 64-bit months.
- String functions include `concat`, `string-join`, `normalize-space`, case
  conversion, codepoint conversion, substring searches and comparisons.
  Positions count Unicode codepoints. Collations support codepoint order,
  HTML ASCII case folding, simple Unicode case folding and
  [locale-sensitive comparison](#locale-sensitive-collations).
- Sequence functions include `head`, `tail`, `reverse`, `subsequence`, `remove`,
  `insert-before`, `zero-or-one`, `one-or-more` and `exactly-one`. For example,
  `subsequence(reverse(/log/event), 1, 5)` returns up to five nodes in
  reverse document order.
- A path step evaluates each input occurrence with its original position
  and size. Atomic results retain that sequence order. Node results remove
  duplicates and use document order. Across trees, the implementation uses
  process-local creation order, which can differ from declaration order
  for lazy bindings. This ordering is independent of persistent node IDs.
- [Regular expressions](../src/query/functions/patterns.rs) use `regexml`
  directly for XPath patterns. Functions include `matches`, `replace`,
  `tokenize` and `analyze-string`. Flags are `i` (ignore case), `m`
  (multiline), `s` (dot matches newlines), `x` (ignore pattern whitespace)
  and `q` (literal pattern and replacement). A thread-local cache retains
  up to eight compiled patterns. Backtracking has no execution timeout.
- Use `//book[matches(@isbn, '^\d{13}$')]` to filter stored nodes.
  `analyze-string('A12', '([A-Z])(\d+)')//fn:group[@nr='2']` selects
  the group containing `12`. Generated elements share ownership of their
  transient tree and have no persistent reference. Rust `Node` handles
  implement `Clone` and no longer implement `Copy`. Borrow nodes from
  sequences with `let Item::Node(node) = &items[0] else { return };`.
- Integer literals, casts and integer arithmetic use arbitrary precision.
  The evaluator keeps values that fit in `Atomic::Integer(i64)` inline and
  stores larger values in `Atomic::BigInteger(BigInt)`. Use `Atomic::as_integer()`
  to read either representation, including derived integer types.
  For example, `9223372036854775807 + 1` returns the integer `9223372036854775808`.
- [Lazy sequences](#lazy-sequences) support ranges beyond one million items.
  General comparisons of integer ranges and singleton integers can use
  endpoints directly, including reversed ranges. Expression nesting is limited to 64 levels.
  `ConstructedTree` wraps an in-memory document with transient node identity.
  [Declared functions](#declared-xquery-functions) are scoped to their defining module.
  FLWOR includes [count and windows](#count-and-window-clauses). See [library imports](#library-modules-and-imports).
- Paths support all twelve non-namespace axes, kind tests, namespace
  wildcards and chained predicates. The deprecated namespace axis is
  unsupported. Reverse steps evaluate predicates in proximity order before
  sorting and removing duplicates. Parenthesized filters preserve input
  sequence order. Each predicate receives a fresh position and size.
  XPath and XQuery accept parenthesized steps after `/` and `//`.
  For example, `/r/g/(a)[last()]` selects the last `a` child of each
  `g`, while `(/r/g/a)[last()]` selects one node across all groups.
- Operators include unary signs, arithmetic, short-circuit `and` and `or`,
  general, value and node comparisons, concatenation, simple map, ranges,
  union, intersection and difference. A materialized range is limited to
  one million items. Additive chains and flat XQuery `let` clauses
  allow up to 256 operations or bindings each. Other operator chains
  allow up to 64 operations.

### XQuery declarations and bindings

The parser accepts version declarations for 1.0, 3.0 and 3.1. The host
supplies decoded Unicode. An optional `encoding` declaration checks the
encoding name without transcoding the source. Unknown vendor options are
ignored. Unknown standard XQuery options raise `XQST0123`.

A global initializer can reference later declarations. A direct reference
to its own variable raises `XPST0008`. An indirect cycle raises `XQDY0054`
when evaluated. Host values override declared external defaults only.
Local bindings remain sequential and can shadow globals.

```xquery
declare variable $limit := $base + 1;
declare variable $base external := 2;
every $n as xs:integer in 1 to $limit satisfies $n gt 0
```

Typed `some` and `every` bindings check each visited item without promotion.
A type mismatch raises `XPTY0004`. Short-circuit evaluation can skip later
items. [Schema imports and validation](xml-schema.md#query-integration)
use explicitly supplied schemas. The compiler checks namespace bindings and
location syntax before resolving imports.

### XQuery control flow

`switch` atomizes the operand and each case key to zero or one value.
It compares keys in order using the default collation. Two empty operands
match, as do two NaNs. Consecutive cases can share a return expression.

```xquery
switch ($status)
  case "draft" case "pending" return "open"
  case () return "unknown"
  default return "closed"
```

`typeswitch` tests the entire sequence in order without atomizing it.
The first matching case binds the original sequence for that branch.
The default branch can also bind a variable.

```xquery
typeswitch ($input)
  case $n as xs:integer | xs:decimal return $n + 1
  case $nodes as element()+ return $nodes/name()
  default $other return count($other)
```

`try { $a div $b } catch err:FOAR0001 { () }` handles division by zero.
Catch clauses accept expanded names, namespace and local wildcards, and
`|` alternatives. The first matching handler receives `$err:code`,
`$err:description`, `$err:value`, `$err:line-number` and `$err:column-number`.
`$err:module` and `$err:additional` currently return empty sequences.
Static errors, unsupported operations and errors in earlier bindings
propagate past the handler, even when a lazy binding is first read inside
the protected expression.

An updating `try` checks duplicate renames and replacements within its
own pending update list. A handler can catch those conflicts. Successful
updates merge into the surrounding list after the protected expression
finishes. A conflict at that boundary can be caught by an enclosing
`try`. A transform checks target ownership after its modify clause
finishes, so discarded updates cannot cause `XUDY0014`.

Selected return branches stream. The engine materializes a `typeswitch`
operand and buffers a protected `try` result so late errors discard all
partial output. The usual one-million-item materialization limit applies.

### Named function items

Use `name#arity` to reference a supported built-in or XML Schema constructor.
Names can be unprefixed, prefixed or URI-qualified. Arguments are sequences,
so `count#1((1,2,3))` passes one argument and returns three.

```xpath
let $f := fn:upper-case#1 return $f('xml')
(lower-case#1, upper-case#1)[2]('abc')
Q{http://www.w3.org/2001/XMLSchema}integer#1('42')
function-arity(concat#3)
```

Each example is a separate expression. Use `function-name()` for the expanded
QName and `instance of function(*)` to test the item kind. Dynamic calls
require exactly one function with the matching arity or raise `XPTY0004`.
References retain their original focus for context-dependent calls, along
with namespace bindings, collation and implicit timezone.

Rust callers can extract `Item::Function(f)`, inspect `f.name()` and
`f.arity()`, and call `f.invoke(args)` with one sequence per argument.
The string API displays named functions as `Q{uri}local#arity`. XPath
`string()`, atomization and `deep-equal()` reject function items.

### String constructors and pragmas

A string constructor preserves literal characters, including entity references.
An interpolation atomizes its sequence, expands arrays and separates the
values with spaces. Adjacent interpolations add no extra separator. A map
or other non-array function cannot be atomized and raises `FOTY0013`.

```xquery
declare namespace app = "urn:example";
declare %app:label("inventory") variable $ids := (3, 5);
(# app:hint use-cache #) { ``[Book IDs: `{$ids}`]`` }
```

This returns `Book IDs: 3 5`. The lexer treats pragma content as opaque.
The engine has no registered pragma handlers, so it evaluates the fallback
body. An absent fallback expression raises `XQST0079`.

### Context items and modes

```xquery
declare ordering unordered;
declare construction strip;
declare context item as element(book) external := <book id="7"/>;
ordered { string(@id) }
```

The host can supply the external item through `DynamicContext::set_focus`.
The CLI supplies the snapshot document node, so this example requires
a matching host element or an absent focus to use the default. Omit
`external` to always evaluate the initializer. It runs without a context
item. Its result must be a singleton matching the declared type without
conversion. The resulting focus has position and size one. A library may
constrain the same item with an external declaration without a default.

`ordered {}` and `unordered {}` accept enclosed expressions. The engine
chooses stable document order wherever unordered mode permits a choice.
Explicit FLWOR sort keys still apply. Construction defaults to `preserve`, which
retains annotations on copied nodes. Use `strip` to produce untyped copies.
See [typed copies](xml-schema.md#typed-copies-and-built-in-results).

### Declared XQuery functions

Declare a function in the main query prolog and end the declaration with
a semicolon. The predeclared `local` prefix is available without a namespace
declaration. Pass the context node explicitly when a function needs it.

```xquery
declare function local:title($book as element()) as element() {
    <title>{string($book)}</title>
};
<titles>{for-each(/books/book, local:title#1)}</titles>
```

Names resolve by namespace URI, local name and arity. A second declaration
with the same name and arity raises `XQST0034`, even if its parameter types
differ. Use a custom namespace or `declare default function namespace "urn:app";`
to define your own names. After changing the default, qualify standard
functions with `fn:`.

Functions can call later declarations and recurse mutually. The evaluator
reuses the current frame for direct tail calls between non-updating named
functions in the same module with equivalent result types. It follows
`if` branches, `let` bodies and parentheses. For unrestricted or `*` results,
a final call in a comma expression can yield earlier items before continuing.
For example, `head(local:down(1000000))` only requests the first item from
this function.

```xquery
declare function local:down($n as xs:integer) as xs:integer* {
  if ($n eq 0) then () else ($n, local:down($n - 1))
};
head(local:down(1000000))
```

The evaluator limits a run to one million function body evaluations between
output items. Calls with no arguments, dynamic calls and calls with work
remaining after the result returns use ordinary nesting rules. Named calls
allow 128 nested levels and named updating calls allow 512. Exceeding a limit
returns `Unsupported`. Deferred arguments can still retain earlier bindings.
Functions see module globals and their parameters. They start without the
caller's focus or local bindings. Type annotations use the same conversions
as inline functions. Named references, partial application, arrow calls and
`function-lookup()` all use the same declarations.

Annotations on declarations, inline functions and function tests accept
expanded names and literal string or numeric arguments. The engine validates
reserved namespaces and honors `%public` and `%private` on declarations.
Inline functions reject visibility annotations with `XQST0125`.
Application-specific annotations have no execution or type-matching effect.

### Deferred output with fn:put

The [XQuery Update function](https://www.w3.org/TR/xquery-update-30/#func-put)
accepts a document or element, a URI string and an optional
`output:serialization-parameters` element. Relative references resolve
against the static base URI of the calling module. The two-argument form
and an empty third argument use the serializer defaults.

`fn:put` contributes a pending write and returns the empty sequence.
A later `doc()` in the same snapshot sees the original resources.
Serialization uses the updated node after validation. Errors discard
the batch. Unsupported node kinds raise `FOUP0001`, invalid destinations
raise `FOUP0002` and duplicate resolved URIs raise `XUDY0031`.
A transform cannot publish writes from its modify clause (`XUDY0037`).

The [host API](../README.md#stage-output-with-fnput) returns resolved
URIs and encoded bytes. Map destinations to explicitly authorized resources.
No filesystem or network access follows from a URI. Publishing outputs
and durably committing database files are separate host operations.

### Updating functions

Declare a named helper with `%updating` to add operations to the caller's
pending update list. Pass the target explicitly. The following query
returns a changed copy and leaves the stored document intact.

```xquery
declare %updating function local:retitle($book as element(), $title as xs:string) {
    replace value of node $book with $title
};
copy $b := /books/book[1]
modify local:retitle($b, "XML")
return $b
```

The legacy declaration `declare updating function local:retitle(...)`
has the same category as `declare %updating function`. The keyword can
appear before or after visibility annotations, as in
`declare %private updating function`. Use only one category per declaration.
Inline functions and function tests still use the annotation syntax.

Direct calls also work in library modules and top-level update plans.
Use `Query::plan_updates` for the latter. The strict update mode requires
an updating or vacuous body, such as `()`, and prohibits a declared return
type. Named declarations without a category annotation default to `%simple`.
A direct updating call in a simple operand raises `XUST0001`.

Inline functions infer their update category from the body unless marked
`%simple` or `%updating`. Closures capture lexical variables. Each invocation
uses the active update list, so one closure can modify several private
copies independently.

```xquery
let $name := "title"
let $rename := %updating function($n as element()) {
    rename node $n as $name
}
return copy $c := <book>XML</book>
       modify invoke updating $rename($c)
       return $c
```

The result is `<title>XML</title>`. Use the same syntax with named references,
partial applications and functions returned by `function-lookup()`. The final
argument list must contain no placeholders. Ordinary dynamic invocation of
an updating function raises `XUDY0038`.

Function tests can use either a wildcard or a typed signature such as
`%updating("required") function(element()) as item()*`.

| Function test | Accepted items |
| --- | --- |
| `function(*)`, `%simple function(*)`, `%updating("prohibited") function(*)` | Simple functions |
| `%updating function(*)`, `%updating("allowed") function(*)` | Simple and updating functions |
| `%updating("required") function(*)` | Updating functions |

Use `FunctionItem::is_updating()` in Rust to inspect an item. Use
`Query::plan_updates` for top-level updating calls and ordinary query
evaluation for a transform that returns a private copy.

### Library modules and imports

A library begins with `module namespace p = "urn:example";` after any
version declaration. Declare its functions and global variables in that
namespace and omit the query body. Declarations are public by default.
Use `declare %private function` or `declare %private variable` for helpers.
An importer can choose its own prefix. A library's prefixes, default
collation, base URI and private names stay local to that library.

Register trusted source text on a Rust `StaticContext` before compilation.

```rust
use yax_db::query::{DynamicContext, Language, StaticContext};

let mut sc = StaticContext::default();
sc.register_module(
    "urn:math", "https://example.org/lib/math.xqm",
    "module namespace m='urn:math';
     declare function m:double($x as xs:integer) { $x * 2 };",
).unwrap();
let query = sc.compile(Language::XQuery,
    "import module namespace calc='urn:math'; calc:double(21)").unwrap();
assert_eq!(query.evaluate_xml(&DynamicContext::default()).unwrap(), "42");
```

Registered sources take precedence over `at` hints. Register multiple
locations under one namespace to combine their public declarations.
Alternatively, install `StaticContext::set_module_resolver` to handle
explicit hints. It receives the target namespace and resolved absolute
URI and returns source text or an error message. Rust performs no implicit
file or network access. The [CLI](../README.md#import-an-xquery-library)
installs its own local resolver.

The [linker](../src/query/modules.rs) compiles each distinct location once
per query, up to 256 libraries. Only direct imports expose names. Libraries
can import each other, and each evaluation shares one set of globals per
library. Circular variable dependencies raise `XQDY0054`. Missing sources
and namespace mismatches raise `XQST0059`. The dynamic `load-xquery-module()`
function still uses exports supplied through `DynamicContext::bind_module`.

### Inline functions and partial application

An inline function captures the variables in scope when it is created.
Later bindings with the same name leave the captured value intact. The
function body starts with no context item, position or size. To use the
outer focus, bind it to a variable before creating the function.

```xpath
let $make := function($x as xs:integer) {
    function($y as xs:integer) as xs:integer { $x + $y }
}, $add5 := $make(5)
return $add5(7)
```

This returns `12`. Parameters and results default to `item()*`. Atomic
annotations apply atomization, untyped conversion and permitted promotions.
Duplicate parameters raise `XQST0039`. Nested inline calls and coercion wrappers share a limit of
64 levels. Closures share the compiled query and captured sequences, so
holding a closure can keep its bindings alive.

Use `?` for each argument to supply later. Fixed expressions start when
the partial function is created and keep its original focus. Calls share
the items pulled so far. Each placeholder accepts one sequence,
in left-to-right order. For example, `concat(?, '-', ?)('a', 'b')` returns
`a-b`. The same syntax works on a variable or another dynamic call.

Inline and partially applied functions are anonymous. `function-name()`
returns the empty sequence and Rust `FunctionItem::name()` returns `None`.
`function-arity()` reports the remaining argument count.

### Typed function tests and coercion

Use `instance of` or `treat as` to inspect a signature without invoking
the function. A matching function accepts every argument allowed by the
test and returns only values allowed by the test. For example,
`count#1 instance of function(xs:string*) as xs:decimal` is true because
`count` accepts any sequence and returns an integer. A failed `treat as`
raises `XPDY0050`.

An occurrence indicator after the return type applies to the result.
For a sequence of functions, parenthesize the complete type, as in
`(function() as xs:integer)+`.

Typed function parameters and return values use
[XPath function coercion](https://www.w3.org/TR/xpath-31/#id-function-coercion).
The wrapper preserves the original name and bindings. Arity is checked
immediately. Argument and result conversions occur when the wrapper runs.

```xpath
let $apply := function($f as function(xs:string) as xs:double) {
    $f('abc')
}
return $apply(string-length#1)
```

The result is an `xs:double` with value 3. A direct signature test for
`string-length#1` against that type returns false because its declared
result is `xs:integer`. Rust callers can test values with
`StaticContext::matches_type(&items, "function(xs:string) as xs:double")`.

### Higher-order functions

`function-lookup()` takes an expanded QName and an integer arity. It
returns a callable native function or the empty sequence. Use `xs:QName`
to resolve a prefix in the static context, or `fn:QName` to supply the
namespace URI explicitly. The returned function captures the lookup
context, including the focus for `position#0` and `last#0`. Lookup uses
the same registry as named references.

```xpath
let $upper := function-lookup(xs:QName('fn:upper-case'), 1)
return for-each(('red', 'blue'), $upper)
```

- `for-each` concatenates callback results in input order.
- `filter` keeps original items whose callback returns a single boolean
  true after function conversion. Numeric results raise `XPTY0004`.
- `for-each-pair` processes corresponding items up to the shorter length.
- `fold-left` calls the function with the accumulator then the item.
  `fold-right` visits items in reverse, passing the item then the accumulator.
  Both accept a sequence as the initial value and return it for empty input.

For example, `fold-left(1 to 3, 0, function($a,$b){$a - $b})` returns
`-6`. The same expression with `fold-right` returns `2`. Both folds
consume integer ranges directly in the requested direction. A fold can
stop early when an untyped inline callback tests only the accumulator
against an integer literal and the selected branch returns it unchanged.
This optimization applies only to ranges, so it cannot hide a later
input error.

### Native standard library

Direct calls, references and dynamic lookup share the
[signature registry](../src/query/functions/signatures.rs). The default
prefixes include `fn`, `xs`, `math`, `map` and `array`. Resolution uses
the expanded name and exact arity. For example, this returns 8.

```xpath
let $pow := function-lookup(xs:QName('math:pow'), 2)
return apply($pow, [2, 3])
```

Maps and arrays are callable. Map keys are atomic and array positions
start at one. Each value or member can hold a sequence, including the
empty sequence. For example, `[(), (1, 2)](2)` returns both integers.
Use `array {1 to 3}` for three members and `[1 to 3]` for a single member.
The native engine supports typed collection tests, sorting by callback,
folds, deep comparison and recursive array atomization. A typed map
accepts any atomic lookup key, so its function result must allow an empty
sequence for a missing key. Array functions require integer positions.

A `for` binding preserves the surrounding focus. Later bindings can use
earlier variables. For example, this expression returns 9.

```xpath
map:merge(for $i in 1 to 5 return map:entry($i, $i * $i))?3
```

Merges of string and integer keys use a temporary hash index. Other key
types switch the merge to XPath key comparison, including numeric promotion.
String lookup uses codepoint equality for strings, untyped atomic values and
their string-like schema equivalents. Maps with at least 16 entries build a
string index on demand. A single string-keyed put or removal on a large map
shares the original entries. Enumeration materializes the changes in order.
After 32 pending edits, the next update flattens the chain to bound lookup
and cleanup costs.

Use `StaticContext::set_base_uri` before compilation. A relative XQuery
`declare base-uri` resolves against the supplied URI. An invalid declaration
raises `XQST0046`. A relative declaration without a static base raises
`XPST0001`. At runtime, `resolve-uri()` retains its own dynamic error codes.

For `base-uri()`, the bound document URI takes precedence. Constructed trees
retain the creating query’s base, even when evaluated in another context.
Nested `xml:base` values apply from root to leaf. Malformed percent escapes
raise `FORG0001`. Other unresolvable values leave
the base unknown until an absolute URI establishes it again. Detached
attributes, text, comments, namespace nodes and processing instructions
have no base URI. Once attached, ordinary child nodes and attributes
inherit their parent’s base.
No resource function performs implicit network or filesystem access.

- Register snapshots with `bind_document` and lists of document URIs with
  `bind_collection`. Use an empty collection name for the default.
  An optional `set_document_resolver` callback handles unbound document URIs.
  The host controls access. Each evaluation caches successful lookups and
  errors so `doc-available()` and `doc()` agree and repeated reads share identity.
- Register UTF-8 text with `bind_text` for `unparsed-text` and `json-doc`.
  For unbound text URIs, `set_text_resolver` accepts a host callback.
  The host controls access and supplies UTF-8 text or a standard error.
  Use `bind_environment_variable` to expose selected names and
  `set_trace_handler` to receive trace output.
- Register precompiled exports with `bind_module`. The result of
  `load-xquery-module` contains functions indexed by QName and arity,
  plus variables indexed by QName. Module source compilation is pending.
- `bind_stylesheet` supplies a host callback for `transform`. The supported
  options are `stylesheet-location` and `source-node`. The callback returns
  one document under the `output` key. YAX-DB has no built-in XSLT compiler.

`parse-xml` and `parse-xml-fragment` consume Unicode strings. They check
XML 1.0 declarations and ignore the encoding hint because the input has
already been decoded. Fragments accept a text declaration and reject DTDs.
[Persistent imports](../README.md#import-xml) detect the byte encoding and
require a single root with no DTD.

`parse-xml` is non-validating. It skips external DTD subsets and accepts
a limited internal subset with single-level general entities. Parameter
entities and recursive expansion are unsupported. Each parse allows up
to 4,096 general entity references and 1 MiB of replacement text. External
general entities require an explicit `DynamicContext::set_xml_entity_resolver`
callback. The callback receives an absolute URI. Restrict allowed resources
and bound reads before returning any content. The engine also limits
the sum of cached external resource sizes to 1 MiB. Binding ordinary text
resources grants no entity access.

Serialization accepts a parameter map or a
serialization-parameters element. Methods include XML, XHTML, HTML, text,
JSON and adaptive. For example, `serialize((1,2), map{'item-separator':'|'})`
returns `1|2`. Parameters control declarations, document types, indentation,
CDATA, character maps, normalization and duplicate JSON names. Object keys are compared after decoding
JSON escapes. Duplicate policies apply separately to each nested object.

| Function | Default for `duplicates` | Other supported values |
| --- | --- | --- |
| `parse-json`, `json-doc` | `use-first` | `use-last`, `reject` |
| `json-to-xml` | `retain` | `use-first`, `reject` |

For example, `parse-json('{"k":1,"k":2}', map{'duplicates':'use-last'})?k`
returns 2. Rejecting a duplicate raises `FOJS0003`. Invalid policies raise
`FOJS0005`. Valid UTF-16 escape pairs decode to one scalar. Lone surrogates
in names or values become U+FFFD by default. With `escape` enabled they
retain their escape spelling. Duplicate detection follows this conversion.

The suite resolver reports malformed UTF-8 as `FOUT1200` when the encoding
is inferred. An explicit UTF-8 argument to `unparsed-text` or
`unparsed-text-lines` gives `FOUT1190`. Malformed JSON in decoded text
raises `FOJS0001`. JSON numbers use binary64 rounding in `parse-json`,
while `json-to-xml` retains number spellings such as `-0` and exponents.
JSON serialization normalizes names and string values before escaping
characters for the requested encoding. The `liberal` option accepts either
boolean value. Both use strict JSON syntax. With `validate: true()`, `json-to-xml` checks
the generated tree against the embedded function schema and rejects
duplicate keys by default.

`xml-to-json()` reads a document or element in the XPath functions namespace
directly from the node table. It preserves member order and returns an empty
sequence for empty input. The second argument can request indentation.

```xquery
let $doc := json-to-xml('{"items":[true,null,5]}')
return xml-to-json($doc/fn:map/fn:array, map{'indent':true()})
```

A selected subtree omits its enclosing map key. Numbers use the XPath
string representation of a finite `xs:double`. The converter preserves
valid escapes marked by `escaped` and `escaped-key`. It compares decoded
keys separately in each map, so `a` and `\u0061` denote the same key.
Invalid trees and duplicate keys raise `FOJS0006`. Invalid marked escapes
raise `FOJS0007` and an incorrectly typed `indent` raises `XPTY0004`.

Numeric pictures support grouping, decimal scaling, exponents, negative
subpictures and half-even rounding. Integer pictures include Unicode decimal
families, Roman and alphabetic forms, and ICU spellout. Gregorian date/time
pictures include ISO week fields, localized names, fractional seconds and
numeric, military and named time zones. Validated IDREFs participate in `idref()`.

Pass an IANA zone as the fifth argument to convert a zoned value using
ICU rules at that instant. For example, the following returns
`03:00 EDT -04:00` just after the spring transition.

```xquery
format-dateTime(xs:dateTime('2024-03-10T07:00:00Z'),
                '[H01]:[m] [ZN] [Z]', 'en', (), 'America/New_York')
```

A two-letter territory selects a short name for the supplied offset and
keeps the local time. Abbreviations depend on the installed ICU data.
Time-only values use the XML Schema reference date (1972-12-31).
Unknown zones leave the original offset intact, and unzoned values stay
unzoned. Prefixed calendar names resolve against the static namespaces.
Unsupported namespaced calendars fall back to Gregorian with a
`[Calendar: AD]` prefix. Unknown unqualified calendars raise `FOFD1340`.

### Decimal formats

XQuery declarations configure `format-number()` within their module.
The following query returns `1.234,50` and `−2.5`.

```xquery
declare namespace d = "urn:formats";
declare decimal-format d:money decimal-separator="," grouping-separator=".";
declare default decimal-format minus-sign="−";
format-number(1234.5, "#.##0,00", "d:money"), format-number(-2.5, "0.0")
```

Omit the third argument or pass `()` to select the default. A named format
starts with the standard symbols. Its name can be a QName or an EQName
such as `Q{urn:formats}money`. Function references and partial applications
retain their defining formats. A missing name raises `FODF1280` and an
invalid picture raises `FODF1310`.

The single-character properties are `decimal-separator`, `grouping-separator`,
`exponent-separator`, `zero-digit`, `digit`, `pattern-separator`, `minus-sign`,
`percent` and `per-mille`. The zero digit selects a Unicode decimal family.
`NaN` and `infinity` accept strings. Duplicate declarations and repeated
properties raise `XQST0111` and `XQST0114`. Invalid symbols and conflicting
active characters raise `XQST0097` and `XQST0098`.

For XPath or XQuery, call `StaticContext::set_decimal_format` before
compiling. Use `None` for the default or `Some("Q{urn:formats}money")`
for a named format. Supply property pairs such as
`&[("decimal-separator", ","), ("grouping-separator", ".")]`. Changes
apply to future compilations only.

### Map and array lookup

Use `?name` for a string key, `?1` for an integer key or one-based array
position, and `?($keys)` for computed keys. A missing map key returns the
empty sequence. An out-of-bounds array position raises `FOAY0001`.
Lookup applies to each input item in order and preserves repeated keys.

```xpath
let $people := [map{'name':'Ada', 'age':35}, map{'name':'Jo', 'age':17}]
return $people?*[?age ge 18]?name => upper-case()
```

This returns `ADA`. The wildcard `?*` selects all array members in order or
all map values in implementation-defined order. It expands one level.
Inside the predicate, `?age` is shorthand for `.?age`. Computed keys use
the surrounding focus. A bare `?` in a function argument list remains a
partial application placeholder.

### Locale-sensitive collations

Codepoint order remains the default. Pass a W3C Unicode Collation Algorithm
(UCA) URI to `compare`, `min`, `max`, `contains`, `starts-with`, `ends-with`,
`substring-before` or `substring-after`. These examples return zero and true.

```xpath
compare('résumé', 'Resume', 'http://www.w3.org/2013/collation/UCA?lang=fr;strength=primary')
contains('Chapter-001', 'ter-1', 'http://www.w3.org/2013/collation/UCA?numeric=yes')
```

Set a default with `StaticContext::set_default_collation` before compiling,
or declare one in an XQuery prolog. Each compiled query retains its default.
Use `default-collation()` to inspect the URI. An explicit function argument
overrides the default. `codepoint-equal` always compares exact strings.

```xquery
declare default collation "http://www.w3.org/2013/collation/UCA?lang=sv";
'ä' gt 'z'
```

[ICU4C](../src/query/icu.rs) supplies locale comparison and binary sort
keys through the same immutable collator. Compare `collation-key()` values
only within one collation and ICU data version. Regenerate any cached keys
after upgrades. Separate options with semicolons. Supported settings include
`lang`, `strength`, `caseFirst`, `caseLevel`, `numeric`, `backwards`,
`alternate` and `maxVariable`. Unknown options are ignored by default.
Use `fallback=no` to reject unsupported settings such as `reorder` or
`version` with `FOCH0002`. Unknown or duplicate XQuery default declarations
raise `XQST0038`. Relative collation URIs resolve against the static base URI.

Searches compare grapheme-aligned slices of the original text and keep
numeric runs intact in numeric mode. This approximates collation boundaries
for languages with multi-character contractions. Attribute equality uses
a scan when the collation can equate different byte strings.

### Sequence equality

`distinct-values()` atomizes nodes and keeps the first representative of
each value in input order, preserving its atomic type. For example,
`distinct-values((3, 1, 3.0, '3'))` returns `(3, 1, '3')`.

`deep-equal()` compares sequences in order. For untyped XML it compares
expanded names, unordered attributes and ordered element and text children.
Comments and processing instructions count when compared directly, but are
ignored as children. A node and its string value are different items.

Both functions treat NaNs as equal and use the default string collation
unless a final collation URI is supplied. Collations never change name matching.

### Type operators

Both language entry points share [sequence type matching](../src/query/types.rs).
Use `instance of` to check a sequence and `treat as` to require a match.
Neither converts the items. A failed `treat as` raises `XPDY0050`.
An item type alone requires exactly one item. Append `?` for zero or one,
`*` for zero or more, or `+` for one or more. Use `empty-sequence()` for
exactly zero items.

```xpath
/books/book instance of element(book)+
```

`cast as` atomizes the operand and uses the XML Schema conversion rules.
Array members are atomized recursively before the singleton check. An empty
array casts to the empty sequence when the target ends in `?`. Maps and
ordinary function items raise `FOTY0013` during atomization.
A target ending in `?` accepts empty input. `castable as` returns false for
conversion failures and propagates errors raised while evaluating the operand.

```xpath
/books/book[@price castable as xs:decimal]/@price ! (. cast as xs:decimal)
```

The engine resolves type names against the static namespaces. It recognizes
built-in atomic subtypes, node kinds, expanded names and untyped XML
annotations. Imported elements have type `xs:untyped` and attributes have
type `xs:untypedAtomic` by default. Validated nodes additionally support
declared element and attribute tests and named restrictions.

### XML Schema constructors

Both entry points predeclare `xs` for `http://www.w3.org/2001/XMLSchema`.
An alias bound to that URI works equally well. Constructors accept one
expression, atomize its result and propagate the empty sequence. More than
one input item raises `XPTY0004`. Use `Atomic::type_name()` for the
built-in type and `Atomic::string_value()` for its lexical representation.
Use `instance of` to test [user-defined simple types](xml-schema.md#named-simple-types-and-function-conversion).

- Numeric constructors include `xs:numeric`, float, double, decimal,
  integer and the signed, unsigned and sign-restricted integer types.
  Bounded types such as `xs:long` and `xs:unsignedLong` enforce their
  declared limits. Integer `idiv` truncates toward zero. Integer `div`
  returns a decimal subject to `rust_decimal` limits. Doubles use `f64`.
  ICU word formatting requires a magnitude that fits in `i64`.
- String, untyped atomic, boolean, URI, QName, binary, derived string and
  list constructors validate and normalize their input. QName prefixes
  resolve against the compiled namespace bindings. List constructors
  return a sequence of typed tokens.
- Calendar constructors validate dates, timezone offsets and end-of-day
  rollover. Dates use Chrono's supported range. Duration normalization
  uses signed 64-bit months and unsigned 64-bit second magnitudes. Year-month shifts clamp to
  the last valid day. Day-time shifts use decimal seconds and wrap times
  at midnight. Calendar subtraction and comparisons use explicit offsets
  or the implicit timezone (UTC by default). Set it with
  `ctx.set_implicit_timezone(330)?` for UTC+05:30. Arithmetic preserves
  timezone absence. Fractional precision is bounded by `rust_decimal`.
  Only matching duration subtypes support ordering and arithmetic.
  Equality compares months and elapsed seconds across duration types.
- XML Schema constructors create atomic values.

### Direct XML constructors

`Query::xquery` accepts elements, quoted attribute templates, comments and
processing instructions. In `<book id="{$id}">{$title}</book>`, both expressions
use the surrounding variable scope. Namespace declarations apply to the
whole start tag and its content. Use `{{` and `}}` for literal braces.
CDATA and character references preserve whitespace. The default boundary
policy strips whitespace between markup and expressions. Use
`declare boundary-space preserve;` to keep it.

In XQuery, a complete `<?target content?>` takes precedence over a less-than
comparison followed by a map lookup. Write `?a < ?b` with a space after
`<` to make the comparison unambiguous. Without a closing `?>`, `?a <?b`
still compares the two values. XPath always reads these as separate operators.

Each constructor builds a detached tree. Enclosed sequences stream into
the builder, but the finished tree occupies memory. Within one expression,
adjacent atomic values are separated by spaces. Adjacent text nodes merge.
Copied attributes must precede child content. Copied nodes have fresh
identities and no persistent references.

### Computed constructors

Use `Query::xquery` to build trees with names chosen at runtime.

```xquery
let $tag := "book", $title := "Dune"
return document {
  element { $tag } {
    attribute id { 7 },
    element title { $title },
    comment { "catalog" },
    processing-instruction status { "available" },
    text { "end" }
  }
}
```

Element and attribute names accept literal names, strings, untyped atomic
values and QNames. Use `Q{urn:books}book` to specify a URI directly. The
default element namespace does not apply to unprefixed attributes.
Attribute, comment, text and processing instruction content is atomized
and joined with spaces. `text { () }` returns an empty sequence, while
`text { "" }` creates a zero-length text node.

Document constructors allow multiple children and reject attributes.
Standalone attributes have no XDM parent.

### Computed namespace constructors

Use `namespace p { "urn:books" }` for a literal prefix or supply the prefix
as an expression. An empty sequence or empty string selects the default
namespace. The following query creates `<book xmlns:b="urn:books"/>`.

```xquery
declare variable $prefix := "b";
let $binding := namespace { $prefix } { "urn:books" }
return element book { $binding }
```

A standalone `namespace-node()` has its own identity, no parent and an
`xs:string` typed value. XML serialization requires an enclosing element.
Insert bindings before child content. Identical bindings coalesce. Conflicting
explicit bindings raise `XQDY0102`. The builder can change inferred prefixes
to preserve the expanded names of elements and attributes.

Computed bindings affect the resulting tree. Use `resolve-QName()` to read
them at runtime. To resolve literal names during compilation, use
`declare namespace b = "urn:books";` or `declare default element namespace
"urn:books";`. Initialized prolog variables can specify a sequence type
and use [forward references](#xquery-declarations-and-bindings). For declarations such as
`declare variable $n as xs:integer external := 10;`, a value supplied by
`DynamicContext::bind` overrides the default. An external declaration
without a default requires a host binding and raises `XPDY0002` if absent.

The in-memory builder uses tag 6 only for standalone namespace nodes.
Elements store bindings as declarations. Persistent snapshots still reject
tag 6 and require no migration.

### Copying namespaces

The XQuery prolog controls which optional bindings survive a copy. For
example, this query returns the prefixes `p` and `xml`.

```xquery
declare copy-namespaces no-preserve, inherit;
let $source := <book xmlns:s="urn:source"/>,
    $tree := <catalog xmlns:p="urn:parent">{$source}</catalog>
return in-scope-prefixes($tree/book)
```

| Mode | Keep source bindings | Inherit new parent bindings |
| --- | --- | --- |
| `preserve, inherit` (default) | Yes | Yes |
| `preserve, no-inherit` | Yes | No |
| `no-preserve, inherit` | No | Yes |
| `no-preserve, no-inherit` | No | No |

Bindings required by element and attribute names always survive. A local
binding shadows the same prefix on the parent. Literal children see
explicit declarations on enclosing tags. Prefixes inferred solely from
an enclosing name or attribute stay local to that element. For example,
in `declare namespace p="urn:p"; <p:r><child/></p:r>`, the child has no
binding for `p`. Writing `xmlns:p="urn:p"` on the parent makes it visible.

Use `declare namespace p="";` to remove a static prefix binding. A later
use of that prefix raises `XPST0081` unless a local declaration restores it.
An empty prefixed binding on a direct XML tag raises `XQST0085`. In a
path, `Q{urn:p}*` matches names in that URI regardless of prefix, and
`Q{}*` matches names without a namespace.

The copy policy applies when expressions insert
copies, including children of document nodes. Duplicate declarations raise
`XQST0055`.

Namespace lookup and detached subtree serialization respect these settings.
When serializing a whole tree, XML 1.0 cannot undeclare a non-default
prefix on a child. Reimporting that output can restore inherited prefixes.

### Chained XQuery bindings

In `Query::xquery`, combine `let` and `for` clauses before a single `return`.
Each `let` binds the whole sequence, including an empty sequence. Each
`for` iterates its input in order and normally skips the remaining clauses
for empty input. This query returns `11, 12, 21`.

```xquery
let $groups := (1, 2)
for $g in $groups
let $members := 1 to (3 - $g)
for $m in $members
return 10 * $g + $m
```

Comma-separated bindings and repeated clauses can be mixed. Each variable
enters scope after its initializer, so a new binding can use the previous
value of the same name. The parser nests the existing lazy operations.
The 64-level expression limit applies across the chain. A `where` clause
retains tuples whose condition has a true effective boolean value.

### Positional variables and empty inputs

Use `at $p` to capture the one-based input position. Each new input
sequence restarts the counter. Filtering and sorting retain the original
positions. A `for` binding leaves the context item, `position()` and
`last()` unchanged.

```xquery
for $group in /catalog/group
for $book as element(book)? allowing empty at $p in $group/book
return <entry group="{$group/@id}" position="{$p}">{$book/title}</entry>
```

A group without books produces one entry with position zero and an empty
`$book` binding. The declared type must accept that empty sequence or
evaluation raises `XPTY0004`. The item and position names must differ
(`XQST0089`). Both enter scope after the input expression.

### Count and window clauses

`count $rank` numbers incoming tuples from one. Place it after `where` to
number surviving tuples or after `order by` to rank sorted results.
Each `count` starts a new counter. A positional `for` variable restarts for
each input sequence, while a counter spans the whole tuple stream.

A tumbling window forms non-overlapping batches. With no explicit end,
each matching start closes the preceding window just before the new item.
This example returns `1, 6, 2, 15, 3, 7`.

```xquery
for tumbling window $batch in 1 to 7
  start at $i when $i mod 3 = 1
count $batchNumber
return ($batchNumber, sum($batch))
```

A sliding window checks every possible start, including those inside
earlier windows. This moving average returns `2, 3, 4`.

```xquery
for sliding window $w as xs:integer+ in 1 to 5
  start at $s when true()
  only end at $e when $e - $s = 2
return avg($w)
```

Sliding windows require an end condition. Without `only`, an unfinished
window closes at the last item. The boundary syntax is
`start $item at $pos previous $prev next $next when ...`, with each
variable optional. Absent neighbors bind to the empty sequence. End tests
can see the start variables. The window itself is available to subsequent
clauses. All window and boundary variable names must be distinct.

Windows stream in start order. The engine retains overlapping input and
limits each window to one million items. Long overlapping windows can
require quadratic work.

### XQuery output

The main module can set serialization parameters using the predefined
`output` prefix or any prefix bound to
`http://www.w3.org/2010/xslt-xquery-serialization`. Each parameter may
appear once. Library declarations raise `XQST0108`, unknown parameters
raise `XQST0109` and duplicate declarations raise `XQST0110`.

```xquery
declare option output:method "adaptive";
declare option output:item-separator " | ";
(1, [true(), ()], fn:count#1)
```

This yields `1 | [true(),()] | fn:count#1`. The item separator applies
only to the outer sequence. Adaptive output preserves nested sequences,
quotes strings, expands QNames and renders nodes as XML. HTML and XHTML
support HTML 4 and 5 rules for empty elements, document types, URI
attributes and content-type metadata. Set `output:html-version` explicitly
to select a version. HTML defaults to 4 and XHTML to 5.

`Query::evaluate` returns XDM items. Use `serialize_result` on existing
items, `evaluate_serialized` for a string or `evaluate_bytes` for encoded
output including a requested byte order mark. Supported encodings are
UTF-8, UTF-16 (including LE and BE), ASCII and ISO-8859-1. An explicit
XML method includes the declaration by default. The legacy `evaluate_xml`
entry point retains fragment defaults. The same renderer handles
`fn:serialize()` with its own parameters independently of the prolog.

`output:parameter-document` resolves against the module base URI. Bind
a document or text in the dynamic context or register a restricted
`set_parameter_resolver` callback. The text resolver is a fallback.
Direct declarations override document values. Specify character maps
in a parameter document or the options passed to `fn:serialize()`.

### Ordering XQuery results

`order by` sorts the variable bindings produced by preceding clauses.
The following query filters books, orders them by numeric price, then
breaks ties by title. Missing prices come last.

```xquery
for $book in /catalog/book
let $price := xs:decimal($book/@price)
where $book/@available = "yes"
stable order by $price descending empty least, $book/title ascending
return $book
```

Both `order by` and `stable order by` keep input order on ties. Each key
defaults to ascending order and the query's default collation. Supply
`collation "URI"` after a key's direction and empty modifier to override it.
Relative URIs use the static base URI. An unknown collation raises `XQST0076`.

Keys must atomize to at most one value. Untyped values sort as strings.
Multiple or incomparable values raise `XPTY0004`. With the default
`empty least`, ascending order puts empty keys first, then NaN, then
ordinary values. Use `declare default order empty greatest;` or an
individual `empty greatest` modifier to move both to the other end.
Descending order reverses the comparisons.

Each sort holds up to one million tuples and their keys in memory.
Later clauses see the sorted bindings. The final `return` expression
streams its results in tuple order.

### Grouping XQuery results

`group by` emits one tuple per distinct combination of keys. For example,
this query totals sales by region and counts the original sale nodes.

```xquery
for $sale in /sales/sale
let $amount := xs:decimal($sale/@amount)
group by $region := $sale/@region
order by $region
return <total region="{$region}" count="{count($sale)}">{sum($amount)}</total>
```

Use `group by $region` for a variable already bound in this FLWOR.
Computed keys can reference earlier keys in the same clause. Each key
must atomize to zero or one value. Empty keys group together, as do NaNs.
String comparisons use the default collation or a per-key `collation "URI"`.

Groups appear in first-seen order. Each grouping variable holds the first
representative key. Other variables bound by this FLWOR concatenate their
values in input order, preserving node identity. Outer bindings stay unchanged.
Each grouping stage holds up to one million input tuples in memory and reads
grouped member sequences on demand.

### Lazy sequences

`Query::evaluate_iter` returns an iterator of `Result<Item, Error>`. It
checks external bindings before yielding the first item. A dynamic error
ends iteration. A consumer such as `head((1, error()))` can finish before
requesting the error. `Query::evaluate` still returns a vector.

- Integer ranges store a starting value, direction and exact length.
  Slicing, reversal, counting and positional access require no traversal.
  Single-argument `sum`, `avg`, `min` and `max` use range endpoints.
  Range bindings can be read repeatedly and captured by closures.
- Comma expressions, `for`, simple maps, filters and direct higher-order
  calls can produce results incrementally. Quantifiers, `exists` and
  `empty` stop as soon as the answer is known.
- Sequence filters that compare `position()` with a single integer literal
  use a slice for equality and ordered comparisons in either operand order.
  For example, `(1, 2, error())[position() le 2]` returns `1, 2` without
  requesting the third item. An error encountered while advancing to a
  requested position still propagates. Dynamic operands and comparisons
  such as `position() != 2` use the general filter.
- A `let` binding captures its defining focus and variables. Evaluation
  starts on first use. Independent readers share the same producer, so
  repeated reads preserve node identity, trace effects and terminal errors.
  Closures can keep the binding alive after the original query returns.
- Inline functions, partial applications and references to streaming
  built-ins can pull arguments incrementally. Typed `*` and `+` conversions
  run item by item. Singleton contracts check for a second converted item.
  Unused untyped arguments can remain unevaluated.
- `string-join` and `codepoints-to-string` append atomized items directly to
  the result string. Memory for the result grows with its UTF-8 byte length.
  Bindings made of integer literals and literal ranges replay from bounds,
  including compatible `*` and `+` declarations. For example,
  `declare variable $v as xs:integer+ := (9, 65536 to 1114111);`
  allows both `codepoints-to-string($v)` and `count($v)` to read the same
  values without caching a million individual integers.
- `sum`, `avg`, `min` and `max` reduce computed inputs one item at a time.
  Numeric reductions retain floating-point totals or extrema alongside
  exact values so late type promotion can account for earlier inputs.
- General comparisons stop at the first matching pair. Comparing a scalar
  with a stream uses constant extra space. For two computed streams the
  evaluator retains both prefixes until one input ends. Memory scales with
  the shorter input and the worst case still compares every pair.
- A binding that the evaluator proves can be read at most once bypasses
  the replay cache. A single reference in a loop body, predicate or escaping
  closure may run repeatedly and therefore keeps replay available.
  See the [streaming benchmarks](benchmarks.md#streaming-query-execution).
- Collecting a lazy stream into a vector is limited to one million items.
  Sorting, path normalization, reversing a general stream, fold accumulators
  and built-ins that require complete inputs still buffer values. Expressions
  that may inspect `last()` can also require buffering. While a binding can
  be reread, its replay cache grows with the consumed prefix. Ranges retain
  only their endpoints and direction.

This query returns `2, 6, 2`. It generates only the first three doubled
values and reuses the first.

```xpath
let $values := (for $i in 1 to 100000000 return $i * 2)
return (head#1($values), $values[3], head($values))
```

### Native execution

Reuse a `DynamicContext` to share the snapshot's lazy name and attribute
value indexes. Named lookups use binary search to restrict postings to the
context subtree. A single exact attribute string predicate can start with
matching attribute positions and check the owner and path. A predicate
such as `//a[1]` retains the separate child lists for each parent.
Call `context.use_indexes(false)` to compare typed results against traversal.

The string API first tries specialized plans, then the shared evaluator.
Compilation and evaluation errors return directly as `QueryError::Native`,
including `Unsupported`. Reusable sessions retain their indexes after errors.

### Verification

See [QT conformance](qt-conformance.md) for full catalog runs and the
tracked XPath 3.1 baseline. The older single-file adapter remains available
for small context-free fixtures.

Run `cargo test --test query --test native_xpath --test qt3` for typed and differential checks
and a synthetic QT3 runner fixture. To run a local W3C QT3 test-set file,
set `QT3_SET` to its path and use the following command.

```sh
QT3_LANGUAGE=xpath cargo test --test qt3 external_set -- --ignored --nocapture
```

Choose `xquery` for the other entry point. Optionally set `QT3_CASES` to a
space-separated list of case names. The adapter accepts inline context-free
tests with a single boolean, empty, count or string-value assertion. It
reports skips for dependencies, environments, external queries and other
assertions. Selected expressions that fail compilation or evaluation fail
the test. A run with no eligible cases also fails. The fixture tests the
adapter only and provides no W3C conformance score.

## Why own the evaluator?

[The specialized fast path](../src/native.rs) recognizes common indexed
queries. [`Document::xpath()`](../src/xpath.rs) keeps an independent copy
of the native snapshot and evaluates each call as a one-shot query.
`Document::queries()` borrows the original snapshot and reuses indexes. Use the typed API to distinguish nodes
from strings and other atomic values.

A native evaluator can navigate mapped 32-byte records using parent
distances and contiguous subtree ranges. It can borrow stored strings,
reuse interned names and consult indexes without copying the whole tree.
XPath and XQuery can share expression evaluation, types, functions and
optimization. XQuery adds constructs such as XML constructors, full FLWOR
expressions, function declarations and modules.

The [10,000-item benchmarks](benchmarks.md#attribute-value-index) show
how repeated lookups benefit from index reuse. These measurements
cover specialized plans. Benchmark general expressions and peak memory
separately before projecting gains to other workloads.

## Costs and correctness risks

The [QT catalogs](qt-conformance.md) provide independent expected results.
Owning evaluation means taking responsibility for parsing, diagnostics,
type conversions, numeric precision, Unicode, collations, date arithmetic
and the standard function library. Building those features competes with
storage work. Publish a supported subset and expand it incrementally.

For example, `//book[1]` selects the first book child of each parent,
while `(//book)[1]` selects the first matching book in document order.
Moving the predicate across that boundary changes the result. Test reverse
axes, duplicate removal, namespace bindings, empty sequences, atomization,
effective boolean values and general versus value comparisons explicitly.

## Architecture

Use language-specific entry points and a shared expression grammar. Track
source spans through parsing and distinguish static errors from dynamic
errors. XQuery constructors require lexical modes for XML content and
enclosed expressions.

```text
XPath entry point       XQuery entry point
          \                /
       Lexer and expression parser
                   |
           Shared syntax tree
                   |
            Static analysis
                   |
     Logical plan and optimization
                   |
             Physical plan
                   |
               Evaluator
          /        |         \
    Node table   Indexes   Functions
```

Group these components under `src/query/`. Keep the lexer, parser, AST,
contexts, data model, axes and evaluator shared. Put standard functions
in `functions/` and XQuery-specific clauses, constructors, modules and
updates in `xquery/`. Introduce planning modules as optimizations mature.

### Start with the XPath and XQuery Data Model (XDM)

Represent a result as an ordered sequence of items. An item can be a node,
atomic value or function item, including maps and arrays. Start with
strings, untyped atomic values, booleans, integers, decimals, doubles and
qualified names. Track precision limits explicitly when promoting
integers to decimal or floating-point types.

- Identify a stored node by its immutable snapshot and PRE position during
  evaluation. Keep that snapshot alive while results borrow its data.
- Give constructed nodes their own tree identity and local positions.
  Copying a stored node into a constructor creates a distinct node.
- Use database-scoped stable references for persistent targets. Resolve
  them against the expected generation before applying an update.
- Keep the existing string API as a convenience layer over typed results.
  Serialize at the boundary so a query can distinguish a node from text.

The static context resolves names and functions. The dynamic context
carries variable bindings and the focus item, position and size. Preserve
these across nested expressions. Evaluate sequences lazily where ordering,
error behavior and context size permit.

## Example optimization

```xquery
for $book in /books/book
where $book/@isbn = "9781234567890"
return $book/title
```

An exact attribute-value lookup can find candidate attributes. Follow
their parent links, verify the full `/books/book` path, then select each
book's `title` children in document order. Use this plan only when the
index implements the required comparison and collation. Compare its results
with a scan, including duplicate ISBNs and books outside the target path.

Later optimizations can include constant folding, common subexpression
elimination, join selection and compiled plan caching. Keep cached plans
separate from snapshot-specific indexes and include relevant static
context, such as namespace bindings, in cache keys.

## Native engine quality gates

Apply these checks to changes in query evaluation, optimization and updates.

- **Conformance.** Run the affected [QT regression profiles](qt-conformance.md#2-run-and-compare)
  against pinned catalogs. Investigate lost passes, new crashes and changes
  in skipped cases. Document the reason for each baseline change.
- **Correctness.** Compare indexed and scan-only execution for item types,
  values, order, node identity and error codes. Add regression tests for
  fixes. Verify that reads leave snapshots unchanged and failed updates
  preserve the original generation and stable IDs.
- **Performance.** Compare [benchmarks](benchmarks.md) on the same inputs
  and build profile. Measure cold and reused queries, allocations and peak
  memory. Record material regressions and explain any accepted trade-offs.
- **API compatibility.** Run the same queries through owned `XPath` handles
  and borrowed sessions. Check typed results, serialized output and public
  diagnostics where applicable. Document intentional API or CLI changes
  with migration examples and run `cargo test --workspace --locked`.
