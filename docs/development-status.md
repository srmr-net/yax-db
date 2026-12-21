# YAX-DB development status

The shared XPath and XQuery engine now supports [map and array lookup](query-engine.md#map-and-array-lookup)
and arrow calls. The next collection work is typed map subtyping and
verification of skipped assertions. See the [roadmap](../TODO.md) for
longer-term plans and the [README](../README.md) for public APIs and CLI examples.

## Implementation decisions

- **Storage.** Each [snapshot](snapshot-format.md) contains one XML document
  in preorder, with 32-byte little-endian records. Names are interned.
  Values up to 15 UTF-8 bytes fit inline. Longer values use the blob store.
  Import uses `quick-xml`. Readers can load owned data or map an immutable file.
- **Identity and edits.** Use PRE positions within a snapshot and UUID-scoped
  node IDs across generations. Rust commits validate a batch and rebuild
  the entire snapshot. CLI edits require an explicit generation. The
  [commit protocol](transaction-design.md) rechecks the base under an
  exclusive lock, syncs and validates the candidate, renames it and syncs
  the directory. Reconcile uncertain outcomes before retrying.
- **Queries.** XPath and XQuery share the [typed engine](query-engine.md)
  in `src/query/`. Use `Document::query_typed` or `Query::evaluate` to
  exercise native execution. The string API and CLI try specialized plans,
  then the shared engine, then Xee. Keep Xee available for fallback and
  differential testing. Never count fallback results as native passes.
- **Errors.** Preserve the standard error code, phase and location.
  Use `Unsupported` for implementation gaps. It cannot satisfy an expected
  error in the conformance runner.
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

## Known limitations

- Typed maps can fail function subtype checks. The remaining map type
  mismatch is `MapTest-054` in QT3 and `MapType-054` in QT4. Map key
  searches are linear. Updates copy collection entries.
- Formatting pictures, JSON options and serialization parameters have
  partial coverage. ICU locale comparisons work, but `collation-key()`
  cannot produce locale sort keys. Stored trees omit unused namespace
  declarations. XML parsing disables DTDs.
- Sequences are materialized. Ranges stop at one million items, which
  blocks four QT4 folds over 100 million items. Integer and decimal
  precision are bounded. Calendar operations use Chrono's date range
  and default to UTC when no implicit timezone is configured.
- Native XQuery supports sequential `let` bindings and shared expressions.
  Direct XML constructors, full FLWOR, module compilation and XQuery
  Update remain pending. Native XSLT 3.0 and version 4.0 language support
  are on the roadmap.
- Editing remains experimental. Storage assumes cooperating processes on
  a local Linux filesystem. Process termination tests cover creation and
  replacement. Physical power-loss testing remains deferred.

## Conformance checkpoint

Both catalogs ran under the native XPath 3.1 profile. Indexed and scan-only
reports matched case by case. The catalogs overlap, so report them separately.

| Catalog | In scope | Passed | Rejected | Skipped | Unsupported at runtime | Mismatches |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| QT3 | 22,480 | 18,963 (84.35%) | 422 | 2,827 | 167 | 101 |
| QT4 | 23,232 | 19,385 (83.44%) | 414 | 3,127 | 190 | 116 |

The lookup and arrow changes added 192 QT3 passes and 205 QT4 passes
without losing previous passes. Across `prod-Lookup` and `prod-UnaryLookup`,
each catalog passed 99 cases with zero rejections or mismatches. QT3
skipped 34 and QT4 skipped 35.

The [tracked QT3 baseline](../tests/baselines/xpath-31.json) still records
1,318 passes. The checkpoint gained 17,645 with no lost passes. A green
baseline check alone can miss regressions among those gains. Compare
per-case reports before and after changes. Review any baseline refresh
separately. The [runner guide](qt-conformance.md) explains the outcome
categories and suite revisions.

## Immediate next steps

1. Fix typed map subtyping in [types.rs](../src/query/types.rs). Check that
   a function accepting `function(xs:anyAtomicType) as item()*` can accept
   a `map(xs:integer, xs:string)`. Run both catalog cases named above.
2. Extend [runner assertions](../tools/qt-runner/src/assertions.rs) for
   `assert-deep-eq`, `assert` and `assert-permutation`. These account for
   196 QT3 skips across the map, array and lookup test sets.
3. Prioritize `fn:serialize` and `fn:format-number` (35 and 19 QT3
   mismatches), then locale keys, JSON and XML parsing. Compare per-case
   results after each change.
4. Build shared XML construction for XQuery and XSLT. Start with direct
   constructors and enclosed expressions, then add FLWOR and establish
   an independent XSLT 3.0 baseline.

## Resume development

The last workspace run passed 167 tests with two ignored.
`recovery_rejects_unexpected_temporary_entries` failed once during a parallel
run and passed on serial and parallel reruns. The cause remains unknown.
If it recurs, capture the failing assertion and compare with a serial run.

Run from the repository root. The [suite submodules](qt-submodules.md)
are optional for ordinary workspace tests. Use pinned revisions for comparisons.

```sh
cargo test --locked --test standard_library lookup
cargo test --workspace --locked
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings

git submodule update --init tests/suites/qt3 tests/suites/qt4
cargo run --locked -p qt-runner -- --compare-baseline tests/baselines/xpath-31.json --report target/qt3-before.json
cargo run --locked -p qt-runner -- --scan --report target/qt3-scan.json
cargo run --locked -p qt-runner -- --suite qt4 --report target/qt4-before.json
cargo run --locked -p qt-runner -- --suite qt4 --scan --report target/qt4-scan.json
```

After editing, rerun both indexed commands using `-after.json` filenames.
Compare the `cases` objects by test ID within each catalog. Repeat the scan
runs to check index parity. Update this handoff when the
checkpoint, constraints or recommended next task changes.
