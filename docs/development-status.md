# YAX-DB development status

Use `Query::xquery` in Rust to filter, group and sort stored XML nodes
and construct XML results. The [XQuery CLI](../README.md#xquery-cli) accepts
inline expressions, files and stdin. The `query` command runs XPath.
See the [roadmap](../TODO.md#xquery) and [public API examples](../README.md#experimental-typed-queries).

## Implementation decisions

- **Storage.** Each [snapshot](snapshot-format.md) contains one XML document
  in preorder, with 32-byte little-endian records. Names are interned.
  Values up to 15 UTF-8 bytes fit inline. Longer values use the blob store.
  The [XML importer](../README.md#import-xml) streams UTF-8, UTF-16LE,
  UTF-16BE, US-ASCII and ISO-8859-1 through `quick-xml`.
  Readers can load owned data or map an immutable file.
- **XML Schema.** The [registry](xml-schema.md) compiles a subset of XSD
  and checks instance values, facets, content models, attributes and ID
  references, keys, uniqueness and key references. Use `SchemaRegistry::validate` for checked annotations or
  `annotate` for declaration lookup alone.
  [Validated query nodes](xml-schema.md#query-integration) retain their typed
  values during navigation. XQuery imports host-registered XSD sources and
  validates fresh copies in strict, lax or named-type mode. The [QT runner](qt-conformance.md#schema-aware-environments)
  validates sources against local fixtures. Updates support [strict, lax and skip
  revalidation](xml-schema.md#xquery-update-revalidation). Skip mode preserves
  unaffected annotations. Strict and lax modes check each marked tree before
  publication and before staging output. Use
  `SchemaRegistry::validated_document` for a typed snapshot. Owned and
  mapped reads restore the annotations without loading the schema.
- **Identity and edits.** Use PRE positions within a snapshot and UUID-scoped
  node IDs across generations. Rust commits validate a batch and rebuild
  the entire snapshot. CLI edits require an explicit generation. The
  [commit protocol](transaction-design.md) rechecks the base under an
  exclusive lock, syncs and validates the candidate, renames it and syncs
  the directory. Reconcile uncertain outcomes before retrying.
- **Queries.** XPath and XQuery share the [typed engine](query-engine.md)
  in `src/query/`. Use `Document::query_typed` or `Query::evaluate` to
  exercise native execution. The XPath string API and `query` command try specialized plans,
  then the shared engine. Both report native errors directly. `Document::xpath()`
  owns a detached native copy. Use `Document::queries()` for borrowed,
  indexed sessions. Tests compare specialized plans with scan-only evaluation.
- **Streaming.** Use `Query::evaluate_iter` to pull items on demand.
  [Lazy bindings](query-engine.md#lazy-sequences) capture lexical scope and
  focus. Readers share values and terminal errors. The engine skips caching
  when it can prove a binding has at most one read. Closures and dynamic
  calls support incremental argument and result conversion.
- **Reductions and comparisons.** `sum`, `avg`, `min` and `max` consume
  computed sequences incrementally and account for late numeric promotion.
  General comparisons stop at the first matching pair. Integer ranges
  support endpoint comparisons even after reversal.
- **JSON conversion.** `xml-to-json()` walks the stored or constructed
  node table iteratively. It checks duplicate keys within each map after
  decoding escapes and preserves the spelling of marked escapes in output.
- **Decimal formats.** The [static context](query-engine.md#decimal-formats)
  stores default and named formats per module. QT environments use the
  same property validation as XQuery declarations.
- **Numbers.** Integers promote from `i64` to `BigInt` when needed.
  Bounded XML Schema subtypes still enforce their declared limits.
- **Errors.** Preserve the standard error code, phase and location.
  Use `Unsupported` for implementation gaps. It cannot satisfy an expected
  error in the conformance runner. XQuery [control flow](query-engine.md#xquery-control-flow)
  supports `switch`, `typeswitch` and `try/catch`. Protected results are buffered
  so a late failure discards partial output.
- **Function items.** Named references, direct calls and `function-lookup()`
  share the [signature registry](../src/query/functions/signatures.rs).
  Inline functions capture lexical bindings. Partial application, typed
  function tests and coercion use the same invocation machinery.
- **Collections.** Maps and arrays are callable and hold sequence-valued
  entries. Postfix and unary lookup support names, one-based positions,
  computed keys and wildcards. In `$people?*[?age ge 18]?name`, the
  predicate uses each person's map as its context item. Computed keys use
  the surrounding focus. Arrow calls pass the left sequence as argument one.
- **Host resources.** Set the base URI before compilation. Bind documents,
  collections, UTF-8 text and environment variables explicitly on
  `DynamicContext`. The host supplies compiled module exports and stylesheet
  callbacks for [resource functions](query-engine.md#native-standard-library).
- **Standard functions.** ICU4C supplies locale comparisons, sort keys,
  spellout and date names. Install the [build dependencies](../README.md#build-requirements).
  [Serialization](query-engine.md#native-standard-library) accepts maps and
  XML parameters. Namespace declarations persist separately from node records.

### XQuery execution

- **CLI.** `xquery` opens a snapshot with `Document::open` and evaluates
  against its document node. `Query::evaluate_bytes` buffers the complete
  result using [XQuery output declarations](query-engine.md#xquery-output)
  and the same renderer as `fn:serialize()`. The [CLI tests](../tests/cli.rs) compare
  constructed output with Rust evaluation on an immutable memory map.
- **[Context and modes](query-engine.md#context-items-and-modes).** Main and
  library modules share a type-checked initial item. Globals used by its
  initializer retain node identity. Unordered mode keeps stable order.
  Construction preserves typed subtrees by default. Use `strip` for untyped
  copies. Schema imports expose constructors, casts and pure union tests.
  The [schema compiler](xml-schema.md#schema-composition) links imports,
  includes and redefinitions through registered sources and the host resolver.
- **[String constructors and pragmas](query-engine.md#string-constructors-and-pragmas).**
  Interpolations reuse streamed XML simple content. Unknown pragmas run
  their fallback expression. Extension annotations are syntax-checked.
- **[Declared functions](query-engine.md#declared-xquery-functions).** Resolve
  expanded names and arities after parsing the prolog. Direct calls and
  named references share the typed closure evaluator. Each evaluation gets
  its own global bindings. Named calls allow 128 levels of nesting for ordinary functions and 512 for updating functions.
- **[Library modules](query-engine.md#library-modules-and-imports).** The
  compiler resolves source locations once and links public exports by
  expanded name and arity. Each evaluation shares globals across imports.
  Rust uses registered sources or a host resolver. The CLI resolves local
  files under the main query directory or the working directory for stdin
  and inline queries.
- **Bindings.** [Chained `for` and `let` clauses](query-engine.md#chained-xquery-bindings)
  preserve lexical scope. `where` filters tuples. A [positional variable](query-engine.md#positional-variables-and-empty-inputs)
  starts at one for each input sequence and takes zero for the tuple
  retained by `allowing empty`.
- **[Count and windows](query-engine.md#count-and-window-clauses).** Each
  `count` numbers its incoming tuple stream. Tumbling and sliding windows
  restart per tuple. The [window cursor](../src/query/lazy/window.rs)
  retains overlapping input and emits results in start order. Each window
  is limited to one million items. Long overlaps can take quadratic time.
- **Grouping and ordering.** [FLWOR execution](../src/query/lazy/flwor.rs)
  buffers up to one million input tuples per `group by` or
  [`order by`](query-engine.md#ordering-xquery-results) stage. Groups appear
  in first-seen order. Each key retains its first atomized value or the
  empty sequence. Other variables from the same FLWOR concatenate lazily
  in tuple order, preserving node identity. Outer bindings stay unchanged.
  Later clauses consume the resulting tuples and `return` streams results.
- **[Variable bindings](query-engine.md#xquery-declarations-and-bindings).**
  Main and library modules share lazy global resolution. Forward references
  preserve node identity. Each evaluation supplies its own external values.
  Typed quantified expressions check only the items they visit.
- **Construction.** [Direct](query-engine.md#direct-xml-constructors) and
  [computed constructors](query-engine.md#computed-constructors) support
  XML output, including [computed namespaces](query-engine.md#computed-namespace-constructors).
  The prolog supports static namespace declarations, initialized variables
  and all four [namespace copy modes](query-engine.md#copying-namespaces).

## Known limitations

- Integer-key merges use a temporary hash index. Ordinary map lookups and
  mixed-key merges still scan entries. Updates copy collection entries.
- Schema-aware serialization and nonstandard JSON syntax extensions
  remain open. Stored imports reject DTDs. Query-time `parse-xml` permits
  limited non-recursive general entities. External entities require an
  explicit resolver. Existing snapshots need
  reimport to recover namespace declarations discarded at import.
- Collecting a lazy stream into a vector is limited to one million items.
  Sorting, path normalization and reversing general streams still buffer
  inputs. Repeated reads can retain the entire consumed prefix. Comparing
  two computed streams can take quadratic time and space proportional
  to the shorter input.
- Decimal precision remains bounded by `rust_decimal`. Calendar operations
  use Chrono's date range and default to UTC without an implicit timezone.
  Date and time pictures use ICU for geographic zones and short names.
  Time-only conversions use the reference date 1972-12-31.
- The linker allows up to 256 libraries. Schema imports and custom annotation
  handlers remain pending.
- The [native XSLT 3.0 compiler](xslt-design.md#running-the-initial-implementation)
  runs 2.0 and 3.0 stylesheets on owned and mapped documents. It supports
  [variables and parameters](xslt-design.md#variables-and-parameters), including
  per-run global bindings, tunnel parameters and atomic static values.
  [Conditional inclusion and shadow attributes](xslt-design.md#conditional-inclusion-and-shadow-attributes)
  run during module loading, before excluded code can resolve resources or
  register declarations.
  [Principal output](xslt-design.md#principal-output) supports named and
  unnamed `xsl:output` definitions, raw sequences and encoded serialization.
  [Messages and assertions](xslt-design.md#messages-and-assertions) retain
  diagnostic XML on both success and failure. Set `Options::enable_assertions`
  per run. [Error handling](xslt-design.md#error-handling) supports ordered
  handlers, XDM error values, module and instruction locations, rethrows
  and both rollback settings. Global initialization failures propagate.
  Non-streaming `xsl:source-document` uses host-bound XML resources.
  [Secondary results](xslt-design.md#secondary-results) are available through
  `transform_results`, keyed by absolute URI with per-document serialization.
  The caller controls publication. External document read/write conflict
  detection remains pending.
  [Sorting and grouping](xslt-design.md#sorting-and-grouping) support
  multiple sort keys, composite groups and group-aware XPath expressions.
  [String analysis](xslt-design.md#analyzing-strings) supports dynamic patterns,
  zero-length matches and scoped captures. It buffers substrings for `last()`.
  [Stateful iteration](xslt-design.md#stateful-iteration) supports typed
  parameters, simultaneous updates, early exits and completion without focus.
  Unsorted loops pull items lazily when possible. The [streaming reader](xslt-design.md#streaming-xml-input)
  supports filtered child records, root template dispatch, all four grouping forms,
  iteration and explicit source readers. `transform_reader_into` writes
  incremental XML. Check `streams_input` before reading to avoid tree fallback.
  Use `compile_streaming` for [XPath posture and sweep checks](xslt-design.md#xpath-classification),
  including declared parameter types for stylesheet function calls. Event reductions,
  aggregate forks and nested record-local dispatch have reader plans.
  [Incremental XPath plans](xslt-design.md#incremental-xpath-plans) cover
  general comparisons with literals, scalar calls around aggregates,
  dynamic sequence windows, dynamic element wrappers and nested set operations.
  [Streamed deep equality](xslt-design.md#streamed-deep-equality)
  compares incoming records with a fixed sequence in either argument
  order and checks the final length at end of input.
  [Dynamic XML construction](xslt-design.md#dynamic-xml-construction)
  supports a single source-dependent header field. Joined attributes
  retain their value across records until the start tag can be written.
  [Streamed sets](xslt-design.md#streamed-set-operations) combine
  constructed and source nodes before positional filtering. Ancestor
  name and attribute sets retain shared element headers until EOF.
  [Descendant selections](xslt-design.md#descendant-selections) retain
  each outermost matching subtree, including overlapping matches.
  [Array constructors](xslt-design.md#array-constructors) support one
  source-dependent operand. Consumers that require an intact array retain
  its members until the end of input.
  [Conditional execution](xslt-design.md#conditional-execution) supports
  selecting a reader plan before traversal and evaluating eligible tests
  from start events, filtered node sequences or aggregate results.
  Completed conditional selections can drive loops and template dispatch.
  [Conditional content construction](xslt-design.md#conditional-content-construction)
  evaluates empty and non-empty branches across records and filters
  populated items before testing sibling output.
  [Streamed grouping](xslt-design.md#streamed-grouping) supports nested
  groups and filtered boundary patterns. Adjacent and pattern groups
  release completed groups unless sorting or `last()` needs all groups.
  Non-adjacent
  `group-by` keeps group members until the end of input.
  The [streaming regression baseline](xslt-conformance.md#streaming-regression-baseline)
  tracks 8,423 passes, including 1,178 through the reader and 78 expected
  static errors on streaming cases. CI checks the execution category of
  each passing streaming case.
  [Copying and XML construction](xslt-design.md#copying-and-xml-construction)
  support shallow and deep copies, dynamic names and namespace fixup.
  [Schema-aware construction](xslt-design.md#schema-aware-construction)
  supports inline and host-resolved schemas, typed results, defaults and
  document identity checks. Typed match patterns share XPath schema tests.
  XSD supports simple restrictions of emptiable mixed content.
  [Stylesheet modules](xslt-design.md#stylesheet-modules-and-import-precedence)
  support includes, imports, precedence, `xsl:apply-imports` and `xsl:next-match`.
  [Stylesheet functions](xslt-design.md#stylesheet-functions) support typed
  arguments and results, mutual recursion, higher-order calls and caching.
  [Keys](xslt-design.md#keys-and-document-lookup) support per-document indexes,
  composite values, collations, subtree lookups and key-based match patterns.
  [Whitespace rules](xslt-design.md#source-whitespace) apply before key
  construction and template dispatch, including on streamed records.
  [Decimal formats](xslt-design.md#decimal-formats) resolve named and default
  symbols per property across imports and share them with `format-number()`.
  [Numbering](xslt-design.md#numbering) supports all three levels, explicit
  values, dynamic formatting and Unicode numbering series.
  [Map constructors](xslt-design.md#map-constructors) preserve sequence values
  and node identity and reject duplicate keys using XPath map semantics.
  [Conditional output](xslt-design.md#conditional-output) supports
  `xsl:on-empty`, `xsl:on-non-empty` and `xsl:where-populated`, including
  arrays and maps. Filtering materializes the enclosed sequence.
  [Accumulators](xslt-design.md#accumulators) cache typed start and end values
  per transformation and tree. Modes and document reads control applicability.
  Reader execution carries scalar state across records for named element rules.
  [Merging](xslt-design.md#merging) supports named sources, composite keys,
  optional sorting, URI and item anchors, and nested merge groups. It
  streams presorted URI inputs through `transform_merge_readers_into`. Other runs materialize.
  [Dynamic evaluation](xslt-design.md#dynamic-xpath-evaluation) isolates the
  target focus and variables, supports public functions and inherited decimal
  formats, and can be disabled per transformation with `Options::disable_evaluation`.
  [Packages](xslt-design.md#packages-and-component-visibility) use a host-supplied
  library, version ranges, scoped names, visibility rules and overrides.
  Output definitions, whitespace and accumulators still need full isolation.
  The [native baseline](xslt-conformance.md#run-the-native-compiler) records 7,167 passes
  and 367 failures. `fn:transform()` integration and version 4.0 remain pending.
- Editing remains experimental. Storage assumes cooperating processes on
  a local Linux filesystem. Process termination tests cover creation and
  replacement. Physical power-loss testing remains deferred.

## XQuery Update planning

[`Query::plan_updates`](../README.md#plan-and-commit-xquery-updates) evaluates
`insert node(s)`, `delete node(s)`, `replace node`, `replace value of node`
and `rename node`. The parser accepts updates in sequences, FLWOR returns,
conditional branches, switch cases and try/catch bodies. A caught error
discards the protected branch's pending updates. Strict mode rejects
updates inside simple operands and mixtures of updates and non-vacuous
values. The typed `UpdateExpr` API remains available for precomputed actions.

[Updating functions](query-engine.md#updating-functions) share the caller's
pending update list. After resolving forward calls and library imports,
the linker infers the category of unannotated inline functions. Partial
application and function coercion preserve the category. Use
`invoke updating $f($node)` for an updating function item. Ordinary dynamic
invocation raises `XUDY0038`.

`Query::apply_constructed_updates` collects constructed roots by identity
and returns them in first-target order after applying all updates. A caught
error discards new roots and pending changes from the protected branch.
Stored targets still require a snapshot-bound plan.

`Query::apply_document_updates` evaluates one pending update list against
multiple bound documents with distinct database UUIDs. It returns validated
in-memory replacements in input order and `None` for untouched documents.
The QT4 runner uses `Query::apply_updates_with_puts` to stage mutable
fixtures and [deferred output](query-engine.md#deferred-output-with-fnput)
together. Hosts control publication. Durable transactions still cover
a single database file.

In a snapshot-bound plan, all selectors see the same original document. Each target uses a stable
`NodeRef`. Lists can merge only within the same live document instance.
A conflicting rename, node replacement or value replacement leaves the
receiving list intact. See `tests/query_updates.rs` for examples.

[Copy-modify-return](../README.md#transform-a-private-copy) runs in ordinary
Rust and CLI queries. Sequential copy bindings create distinct XDM trees.
The private update list accepts only these trees, then rebuilds them before
streaming the return expression. Both the initial copies and rebuilt trees
can be resident at once. Copy sources must be simple and
the modify clause must be updating or vacuous. The return clause determines
the expression class. An updating return contributes to the outer pending
list. In-memory batches can stage private trees alongside bound documents.
Persistent plans remain restricted to their original snapshot.

`PendingUpdateList::apply()` builds a private candidate with the original
database UUID. The shared transform engine resolves insertion positions,
replacement and deletion against the original tree. It checks namespace
conflicts and final expanded attribute names. Storage validates document
shape, XML content and depth, then exposes the candidate with a rebuilt
ID index. See [update application](transaction-design.md#xquery-update-application).
`PendingUpdateList::commit(path)` and CLI `update --generation` use the
same locked writer and recovery protocol as edit batches. Empty plans
still check the base. Process termination tests cover both writer paths.

## Streaming benchmark

At `108afe0`, the [release benchmarks](benchmarks.md#native-xpath-checkpoint-at-108afe0)
measured 7.81 MiB peak RSS for a single-use binding at 500,000 items and
7.85 MiB at two million. Reading the binding twice used 114.56 MiB at
two million. These are medians over three runs.

## Conformance checkpoint

### XQuery Update 3.0 on QT4

The [update profile](qt-conformance.md#xquery-update-30) passes 1,472 of
1,508 in-scope cases. All 31 declaration tests pass with support for
both `declare updating function` and `declare %updating function`. Dispatching update-enabled steps by expression class
resolved 55 unexpected `XUST0002` errors and two skipped cases. All 105 `upd-TransformWith` cases pass. The operator
shares private copy construction and update application with
`copy ... modify ... return`. Its body sees the copy at position 1 of 1.

### XQuery 3.1 on QT3 and QT4

The [full runs](qt-conformance.md#xquery-31-checkpoint) passed
30,962 of 31,549 QT3 cases and 31,084 of 33,108 QT4 cases. Indexed and
scan-only reports matched exactly. All 318 in-scope JSONTestSuite cases
pass in each catalog. URI, namespace and related parser changes
added 114 QT3 passes and 116 QT4 passes. All in-scope base URI declaration,
namespace declaration, copy-namespace and `fn-base-uri` cases pass.
Two QT4 namespace expectations remain under
review in the [runner guide](qt-conformance.md#xquery-31-checkpoint).

### Focused QT3 XQuery results

The table groups the six direct constructor sets and the seven computed
constructor sets. Counts exclude out-of-scope cases.

| QT3 set or group | In scope | Passed | Rejected | Skipped | Unsupported | Mismatches |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Direct constructors | 642 | 641 | 0 | 1 | 0 | 0 |
| Computed constructors | 454 | 454 | 0 | 0 | 0 | 0 |
| `prod-CopyNamespacesDecl` | 36 | 36 | 0 | 0 | 0 | 0 |
| `prod-ModuleImport` | 112 | 109 | 0 | 3 | 0 | 0 |
| `prod-FunctionDecl` | 155 | 155 | 0 | 0 | 0 | 0 |
| `prod-FunctionCall` | 127 | 121 | 0 | 6 | 0 | 0 |
| `prod-NamedFunctionRef` | 556 | 556 | 0 | 0 | 0 | 0 |
| `prod-InlineFunctionExpr` | 36 | 36 | 0 | 0 | 0 | 0 |
| `prod-SchemaImport` | 138 | 66 | 0 | 72 | 0 | 0 |
| `prod-ValidateExpr` | 85 | 66 | 0 | 19 | 0 | 0 |
| `prod-CastExpr.schema` | 130 | 77 | 0 | 53 | 0 | 0 |
| `fn-json-to-xml` | 91 | 83 | 0 | 8 | 0 | 0 |
| `fn-deep-equal` | 263 | 263 | 0 | 0 | 0 | 0 |

All 205 ordering and 135 window cases pass. Counts exclude out-of-scope cases.

| QT3 set | In scope | Passed | Mismatches | Skipped |
| --- | ---: | ---: | ---: | ---: |
| `prod-ForClause` | 189 | 189 | 0 | 0 |
| `prod-LetClause` | 88 | 88 | 0 | 0 |
| `prod-PositionalVar` | 34 | 34 | 0 | 0 |
| `prod-AllowingEmpty` | 19 | 19 | 0 | 0 |
| `prod-OrderByClause` | 205 | 205 | 0 | 0 |
| `prod-GroupByClause` | 36 | 36 | 0 | 0 |
| `prod-WhereClause` | 82 | 82 | 0 | 0 |
| `prod-CountClause` | 13 | 13 | 0 | 0 |
| `prod-WindowClause` | 135 | 135 | 0 | 0 |
| `prod-FLWORExpr` | 21 | 21 | 0 | 0 |
| `prod-FLWORExpr.static-typing` | 28 | 0 | 0 | 28 |
| **Total** | 850 | 822 | 0 | 28 |

The QName permutation in `group-015` and the local function in `group-020` both pass.

### XPath 3.1 on QT3 and QT4

Both catalogs ran under the native XPath 3.1 profile. Indexed and scan-only
reports matched case by case. The catalogs overlap, so report them separately.

| Catalog | In scope | Passed | Rejected | Skipped | Unsupported at runtime | Mismatches |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| QT3 | 22,480 | 21,986 (97.80%) | 0 | 493 | 0 | 1 |
| QT4 | 23,232 | 21,982 (94.62%) | 3 | 1,241 | 0 | 6 |

Streaming comparisons gained four QT4 passes with no lost passes in either
catalog. `RangeExpr-408i`, `408j`, `410i` and `410j` exercise reversed ranges
of 100 billion integers. The [runner guide](qt-conformance.md#current-state)
records earlier milestones for functions, collections and XML assertions.

Both catalogs gained 27 passes at `108afe0` compared with `537a5d2`,
including `K-XQueryComment-20`, `K-FunctionCallExpr-7` and
`K-FunctionCallExpr-8`. Both suites now pass `K-ErrorFunc-4a` and
`CastableAs664`. One QT3 mismatch shared by both languages is `format-date-011`. QT4 corrects the week number for
2006-01-30 and passes with the current implementation.

The [four regression baselines](qt-conformance.md#2-run-and-compare)
cover both languages on the pinned QT3 and QT4 revisions.
The QT3 XPath refresh retained all 1,318 original passes and added 20,317.
CI checks for lost passes and new panics, then compares each indexed result
and diagnostic with the scan-only run. Review baseline changes separately.

## Immediate next steps

See the [QT3 coverage audit](qt3-audit.md) for prioritized runner and engine fixes.

1. Review the whitespace expectation in QT4 `analyzeString-041` for both languages.
2. Add isolated conformance workers and per-case timeouts.
3. Review the two QT4 namespace expectations.
4. Investigate bounded replay storage and faster comparisons between large
   computed inputs. Retain the benchmark as a regression check.

## Resume development

The latest workspace run passed **492 tests with eight ignored**.
Formatting and Clippy passed. Earlier parallel runs exposed intermittent
recovery test failures.

`recovery_rejects_unexpected_temporary_entries` failed once during a parallel
run. A later parallel run failed the temporary file cleanup assertion in
`recovery_requires_valid_live_file_and_exclusive_access`. Both passed
on serial and parallel reruns. The cleanup assertion at `managed/tests.rs:371`
recurred during schema update testing and passed both reruns. The cause remains unknown.
If it recurs, capture the failing assertion and compare with a serial run.

Run from the repository root. The [suite submodules](qt-submodules.md)
are optional for ordinary workspace tests. Use pinned revisions for comparisons.

```sh
cargo test --locked --test cli --test xquery_constructors --test xquery_flwor --test xquery_functions --test xquery_modules --test xquery_language --test lazy_sequences --test standard_library
cargo test --workspace --locked -- --test-threads=1
cargo bench --locked -p yax-db --bench streaming
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings

git submodule update --init tests/suites/qt3 tests/suites/qt4
ulimit -s 65536
cargo test --release --locked -p qt-runner --test baseline -- --include-ignored --test-threads=4
for set in ModuleImport FunctionDecl FunctionCall NamedFunctionRef InlineFunctionExpr \
           ForClause LetClause PositionalVar AllowingEmpty OrderByClause GroupByClause \
           WhereClause CountClause WindowClause FLWORExpr FLWORExpr.static-typing; do
  cargo run --locked -p qt-runner -- --language xquery31 --set "prod-$set" \
    --report "target/xquery-$set-before.json"
done

cargo run --locked -p qt-runner -- --compare-baseline tests/baselines/xpath-31.json --report target/qt3-before.json
cargo run --locked -p qt-runner -- --scan --report target/qt3-scan.json
cargo run --locked -p qt-runner -- --suite qt4 --report target/qt4-before.json
cargo run --locked -p qt-runner -- --suite qt4 --scan --report target/qt4-scan.json
```

After editing, rerun the affected sets and profiles with `-after.json` filenames.
Compare the `cases` objects by test ID within each catalog. Repeat the scan
runs to check index parity. Update this handoff when the
checkpoint, constraints or recommended next task changes.
