# YAX-DB development status

The shared XPath and XQuery engine now supports [map and array lookup](query-engine.md#map-and-array-lookup)
and arrow calls, typed collection subtyping and simple `for … return`
expressions. See the [roadmap](../TODO.md) for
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
- **Standard functions.** ICU4C supplies locale comparisons, sort keys,
  spellout and date names. Install the [build dependencies](../README.md#build-requirements).
  [Serialization](query-engine.md#native-standard-library) accepts maps and
  XML parameters. Namespace declarations persist separately from node records.

## Known limitations

- Integer-key merges use a temporary hash index. Ordinary map lookups and
  mixed-key merges still scan entries. Updates copy collection entries.
- Named decimal formats, place-based timezone conversion, schema-aware
  serialization, complete HTML output rules and liberal JSON options
  remain open. Stored imports reject DTDs. Query-time `parse-xml` permits
  limited non-recursive general entities. External entities require an
  explicit resolver. Existing snapshots need
  reimport to recover namespace declarations discarded at import.
- Integers use `i64` with automatic promotion to `BigInt`. Decimal precision
  remains bounded. [Lazy sequences](query-engine.md#lazy-sequences)
  stream through `Query::evaluate_iter`, closures, dynamic calls, aggregates
  and general comparisons. Integer ranges support endpoint comparisons.
  Single-use bindings skip memoization when the evaluator can prove
  the value cannot be reread.
  Collecting a lazy stream is limited to one million items.
  Calendar operations use Chrono's date range
  and default to UTC when no implicit timezone is configured.
- Native XQuery supports sequential `let` and simple `for` bindings.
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
| QT3 | 22,480 | 20,427 (90.87%) | 106 | 1,927 | 14 | 6 |
| QT4 | 23,232 | 20,939 (90.13%) | 110 | 2,162 | 14 | 7 |

All in-scope `prod-Lookup` and `prod-UnaryLookup` cases pass (133 in QT3,
134 in QT4). The runner checks literal collections independently and
evaluates XPath assertions with the original sequence bound to `$result`.
All 133 previously skipped map and array assertions pass in each catalog.
The collection sets pass 515 of 515 QT3 cases and 549 of 551 QT4 cases.
Two QT4 cases use bare map constructors outside XPath 3.1.

All 17 in-scope `fn-parse-xml` cases pass in each suite. The runner now
checks XML fragments and file-backed assertions. All 155 previously
skipped QT3 XML assertions pass. QT4 retains one whitespace mismatch.

The [tracked QT3 baseline](../tests/baselines/xpath-31.json) still records
1,318 passes. The checkpoint gained 19,109 with no lost passes. A green
baseline check alone can miss regressions among those gains. Compare
per-case reports before and after changes. Review any baseline refresh
separately. The [runner guide](qt-conformance.md) explains the outcome
categories and suite revisions.

## Immediate next steps

1. Extend JSON parsing options and exercise named decimal formats.
   Keep external entity resolution disabled for untrusted XML.
2. Extend the runner to check serialization assertions. Keep schema-dependent
   environments separate from untyped tests. Review QT4 `analyzeString-041`
   against the expected whitespace rules in the pinned catalog.
3. Investigate bounded replay storage for repeated sequence reads and
   faster comparisons between two large computed inputs. Use the
   [streaming benchmark](benchmarks.md#streaming-query-execution) to track memory.
4. Build shared XML construction for XQuery and XSLT. Start with direct
   constructors and enclosed expressions, then add FLWOR and establish
   an independent XSLT 3.0 baseline.

## Resume development

The last serial and parallel workspace runs each passed 191 tests with two ignored.
`recovery_rejects_unexpected_temporary_entries` failed once during a parallel
run. A later parallel run failed the temporary file cleanup assertion in
`recovery_requires_valid_live_file_and_exclusive_access`. Both passed
on serial and parallel reruns. The cause remains unknown.
If it recurs, capture the failing assertion and compare with a serial run.

Run from the repository root. The [suite submodules](qt-submodules.md)
are optional for ordinary workspace tests. Use pinned revisions for comparisons.

```sh
cargo test --locked --test standard_library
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
