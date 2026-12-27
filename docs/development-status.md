# YAX-DB development status

Use `Query::xquery` in Rust to filter, group and sort stored XML nodes
and construct XML results. The [XQuery CLI](../README.md#xquery-cli) accepts
inline expressions, files and stdin. The `query` command runs XPath.
See the [roadmap](../TODO.md#xquery) and [public API examples](../README.md#experimental-typed-queries).

## Implementation decisions

- **Storage.** Each [snapshot](snapshot-format.md) contains one XML document
  in preorder, with 32-byte little-endian records. Names are interned.
  Values up to 15 UTF-8 bytes fit inline. Longer values use the blob store.
  Import uses `quick-xml` and accepts UTF-8 and US-ASCII XML 1.0.
  Readers can load owned data or map an immutable file.
- **XML Schema.** The [registry](xml-schema.md) compiles a subset of XSD
  and checks instance values, facets, content models, attributes and ID
  references. Use `SchemaRegistry::validate` for checked annotations or
  `annotate` for declaration lookup alone. Revalidate after edits or reopen.
  [Validated query nodes](xml-schema.md#query-integration) retain their typed
  values during navigation. XQuery imports host-registered XSD sources and
  validates fresh copies in strict, lax or named-type mode. Schema-dependent
  QT environments and automatic update revalidation remain pending.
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
  Construction modes operate on untyped nodes.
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
  handlers remain pending. Native XSLT 3.0 and
  version 4.0 language support remain on the roadmap.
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

The [update profile](qt-conformance.md#xquery-update-30) passes 1,384 of
1,508 in-scope cases. All 31 declaration tests pass with support for
both `declare updating function` and `declare %updating function`. Dispatching update-enabled steps by expression class
resolved 55 unexpected `XUST0002` errors and two skipped cases. All 105 `upd-TransformWith` cases pass. The operator
shares private copy construction and update application with
`copy ... modify ... return`. Its body sees the copy at position 1 of 1.

### XQuery 3.1 on QT3 and QT4

The [full runs](qt-conformance.md#xquery-31-checkpoint) passed
29,725 of 31,549 QT3 cases and 29,822 of 33,108 QT4 cases. Indexed and
scan-only reports matched exactly. All 318 in-scope JSONTestSuite cases
pass in each catalog. URI, namespace and related parser changes
added 114 QT3 passes and 116 QT4 passes. All in-scope base URI declaration,
namespace declaration, copy-namespace and `fn-base-uri` cases pass.
Two QT4 namespace expectations remain under
review in the [runner guide](qt-conformance.md#xquery-31-checkpoint).

### Focused QT3 XQuery results

Six focused QT3 XQuery 3.1 sets (`prod-DirAttributeList`, `prod-DirectConstructor`,
`prod-DirElemConstructor`, `prod-DirElemContent` and its `.namespace` and
`.whitespace` variants) had 592 passes, seven rejections, 42 skips and zero
mismatches across 642 in-scope cases. One case, `Constr-cont-document-3`,
hit the one-million-item materialization limit during type checking.

The seven QT3 computed constructor sets (`prod-CompElemConstructor` and its
`Attr`, `Doc`, `Text`, `Comment`, `PI` and `Namespace` counterparts) had
401 passes, 17 rejections, 36 skips and zero mismatches across 454 in-scope
cases. The namespace set alone had 34 passes, eight rejections and two skips.

All four modes passed both `nscons-031` through `nscons-034` and
`Constr-cont-nsmode-1` through `Constr-cont-nsmode-4`. All 36 cases in
`prod-CopyNamespacesDecl` and all 32 in `prod-EmptyOrderDecl` passed.

The QT3 `prod-ModuleImport` set had **104 passes, eight skips and no
mismatches** in 112 in-scope cases. Seven skips require schema support.
The catalog references a missing `module-urisi1-lib.xq` fixture for
`module-URIs-4`.

All **155 in-scope `prod-FunctionDecl` cases passed**. The other function
sets had no mismatches. `prod-FunctionCall` passed 94 of 127 in scope,
`prod-NamedFunctionRef` passed 552 of 556 and `prod-InlineFunctionExpr`
passed 36 of 36. The remaining cases were skipped.

The eleven FLWOR sets below had no mismatches. The counts exclude one
out-of-scope `prod-LetClause` case and three `prod-WhereClause` cases.

| QT3 set | In scope | Passed | Rejected | Skipped |
| --- | ---: | ---: | ---: | ---: |
| `prod-ForClause` | 189 | 178 | 0 | 11 |
| `prod-LetClause` | 88 | 88 | 0 | 0 |
| `prod-PositionalVar` | 34 | 34 | 0 | 0 |
| `prod-AllowingEmpty` | 19 | 19 | 0 | 0 |
| `prod-OrderByClause` | 205 | 139 | 0 | 66 |
| `prod-GroupByClause` | 36 | 36 | 0 | 0 |
| `prod-WhereClause` | 82 | 82 | 0 | 0 |
| `prod-CountClause` | 13 | 13 | 0 | 0 |
| `prod-WindowClause` | 135 | 116 | 0 | 19 |
| `prod-FLWORExpr` | 21 | 0 | 0 | 21 |
| `prod-FLWORExpr.static-typing` | 28 | 0 | 0 | 28 |
| **Total** | **850** | **705** | **0** | **145** |

The 19 window skips and all 21 `prod-FLWORExpr` skips require schema
support. The static typing set requires the optional static typing feature.

The ordering skips cover 62 cases using a strictly validated source
and four requiring schema imports.
The QName permutation in `group-015` and the local function in `group-020` both pass.

### XPath 3.1 on QT3 and QT4

Both catalogs ran under the native XPath 3.1 profile. Indexed and scan-only
reports matched case by case. The catalogs overlap, so report them separately.

| Catalog | In scope | Passed | Rejected | Skipped | Unsupported at runtime | Mismatches |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| QT3 | 22,480 | 21,635 (96.24%) | 4 | 825 | 15 | 1 |
| QT4 | 23,232 | 21,632 (93.11%) | 7 | 1,572 | 14 | 7 |

Streaming comparisons gained four QT4 passes with no lost passes in either
catalog. `RangeExpr-408i`, `408j`, `410i` and `410j` exercise reversed ranges
of 100 billion integers. The [runner guide](qt-conformance.md#current-state)
records earlier milestones for functions, collections and XML assertions.

Both catalogs gained 27 passes at `108afe0` compared with `537a5d2`,
including `K-XQueryComment-20`, `K-FunctionCallExpr-7` and
`K-FunctionCallExpr-8`. Both suites now pass `K-ErrorFunc-4a` and
`CastableAs664`. The only remaining explicit QT3 mismatch in either
language is `format-date-011`. QT4 corrects the week number for
2006-01-30 and passes with the current implementation.

The [four regression baselines](qt-conformance.md#2-run-and-compare)
cover both languages on the pinned QT3 and QT4 revisions at `80cc2ed`.
The QT3 XPath refresh retained all 1,318 original passes and added 20,317.
CI checks for lost passes and new panics, then compares each indexed result
and diagnostic with the scan-only run. Review baseline changes separately.

## Immediate next steps

1. Investigate QT4 `analyzeString-041` and `predicate-530` in both languages.
2. Add isolated conformance workers and per-case timeouts.
3. Review the two QT4 namespace expectations and the processing instruction
   ambiguity in `Constr-pi-content-9`.
4. Investigate bounded replay storage and faster comparisons between large
   computed inputs. Retain the benchmark as a regression check.

## Resume development

The latest serial workspace run passed **328 tests with two ignored**.
Formatting and Clippy passed. Earlier parallel runs exposed intermittent
recovery test failures.

`recovery_rejects_unexpected_temporary_entries` failed once during a parallel
run. A later parallel run failed the temporary file cleanup assertion in
`recovery_requires_valid_live_file_and_exclusive_access`. Both passed
on serial and parallel reruns. The cause remains unknown.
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
