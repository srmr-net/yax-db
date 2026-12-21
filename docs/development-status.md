# YAX-DB development status

The native engine supports [higher-order sequence functions and dynamic lookup](query-engine.md#higher-order-functions) in XPath and XQuery.
See the [roadmap](../TODO.md) for
the wider backlog and the [README](../README.md) for public APIs and CLI
examples.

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
- **Standard functions.** The [native library](query-engine.md#native-standard-library)
  covers the previously missing catalog signatures. Maps and arrays are
  callable. Resource access requires explicit host bindings.

## Known limitations

- The host supplies compiled module exports and stylesheet callbacks.
  Formatting, JSON options and serialization parameters have partial coverage.
  Locale-sensitive comparison is available but ICU sort keys are pending.

- Calendar operations use Chrono's date range. Fractional seconds use
  bounded decimal precision. The implicit timezone defaults to UTC.
  Integer and decimal precision are bounded. Sequences are materialized and ranges stop at one million items.
- Native XQuery supports a shared expression subset and sequential
  `let` bindings. Direct XML constructors, full FLWOR, modules and updates are pending.
  Both catalogs below were run in XPath 3.1 mode. Version 4.0 is future work.
- Editing remains experimental. Process termination tests cover creation
  and replacement. Physical power-loss testing on isolated hardware is
  deferred. Storage assumes cooperating processes on a local Linux filesystem.

## Conformance checkpoint

| Catalog | In scope | Passed | Rejected | Skipped | Unsupported at runtime | Mismatches |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| QT3 | 22,480 | 18,771 (83.50%) | 617 | 2,829 | 162 | 101 |
| QT4 | 23,232 | 19,180 (82.56%) | 623 | 3,130 | 185 | 114 |

The [tracked QT3 baseline](../tests/baselines/xpath-31.json) still records
1,318 passes. The checkpoint gained 17,453 with no lost passes. A green
baseline check alone can miss regressions among those gains. Compare
per-case reports before and after changes. Review any baseline refresh
separately. The [runner guide](qt-conformance.md) explains the outcome
categories and suite revisions.

## Immediate next steps

1. Address formatting, serialization and locale collation key [mismatches](qt-conformance.md#current-state).
2. Extend QT assertions and dependency coverage. Compare native indexed
   and scan-only outcomes against the same catalog.
3. Track oversized QT3 ranges and the four 100-million-item QT4 folds when introducing lazy evaluation.

## Resume development

Run from the repository root. The [suite submodules](qt-submodules.md)
are optional for ordinary workspace tests. Use pinned revisions for comparisons.

```sh
cargo test --workspace --locked
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings

git submodule update --init tests/suites/qt3 tests/suites/qt4
cargo run --locked -p qt-runner -- --compare-baseline tests/baselines/xpath-31.json --report target/qt3-before.json
cargo run --locked -p qt-runner -- --scan --report target/qt3-scan.json
```

After editing, rerun the indexed command with `--report target/qt3-after.json`.
Compare the `cases` objects by test ID. Update this handoff when the
checkpoint, constraints or recommended next task changes.
