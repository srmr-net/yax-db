# XPath and XQuery conformance testing with QT3 and QT4

Build a shared conformance runner before expanding the query language further.
Start with a native XPath 3.1 baseline, use failures to prioritize development,
and keep separate results for XQuery and future 4.0 profiles. This will also
help determine when YAX-DB can retire its Xee fallback.

## Current state

The [existing adapter](../tests/qt3.rs) reads one XML test-set file and
evaluates inline XPath or XQuery expressions without a context document.
It supports five assertions covering booleans, empty sequences, counts and
basic string values. Its synthetic fixture passes. No external suite baseline
has been established.

Run the fixture with `cargo test --test qt3`. To try a local test set today,
point `QT3_SET` at a test-set XML file, not the catalog.

```sh
QT3_SET=/path/to/test-set.xml QT3_LANGUAGE=xpath \
  cargo test --test qt3 external_set -- --ignored --nocapture
```

Set `QT3_LANGUAGE=xquery` for XQuery. Optionally set `QT3_CASES` to a
space-separated list of case names.

The adapter skips dependencies, environments, external queries and
unsupported assertions. It stops on the first unexpected failure. It lacks
catalog discovery, version selection, expected error matching, persistent
reports and baseline comparison.

## 1. Obtain and pin both suites

| Suite | Coverage | Approximate size |
| --- | --- | ---: |
| [W3C QT3](https://github.com/w3c/qt3tests) | XPath and XQuery through 3.1 | 30,000 tests |
| [QT4CG QT4](https://github.com/qt4cg/qt4tests) | Earlier versions and proposed 4.0 features | 40,000 tests |

QT4 began as a fork of QT3. It retains earlier tests, adjusts expectations
where results have changed and adds coverage for proposed 4.0 features.
Both suites describe dependencies, environments and expected results in XML.

For local exploration, clone the suites from the repository root.

```sh
git clone https://github.com/w3c/qt3tests.git tests/suites/qt3
git clone https://github.com/qt4cg/qt4tests.git tests/suites/qt4
```

For reproducible project builds, prefer [optional Git submodules](qt-submodules.md) at those
paths, pinned to reviewed commits. Choose either standalone clones or
submodules. Ordinary `cargo test` runs should work without either checkout.
Record suite revisions in every report and review suite upgrades separately
from engine changes.

## 2. Create a dedicated runner

Make the runner a Rust workspace member so its reporting and test
dependencies stay out of the database library. The proposed layout is

```text
tools/qt-runner/
├── Cargo.toml
└── src/
    ├── main.rs
    ├── catalog.rs
    ├── test_set.rs
    ├── dependency.rs
    ├── environment.rs
    ├── assertion.rs
    ├── runner.rs
    ├── report.rs
    └── baseline.rs

tests/
├── suites/
│   ├── qt3/
│   └── qt4/
└── baselines/
    ├── xpath-31.json
    ├── xquery-31.json
    ├── xpath-40.json
    └── xquery-40.json
```

These commands illustrate the proposed interface. They are not implemented yet.

```sh
cargo run -p qt-runner -- --suite qt3 --language xpath31
cargo run -p qt-runner -- --suite qt3 --language xquery31
cargo run -p qt-runner -- --set fn-count
cargo run -p qt-runner -- --case fn-count-1
cargo run -p qt-runner -- --suite qt4 --language xquery40
cargo run -p qt-runner -- --compare-baseline
```

## 3. Discover and execute cases

Use `quick-xml` to read suite metadata independently of the evaluator under
test. For each run, follow these steps.

1. Read `catalog.xml` and discover the referenced test sets.
2. Load cases and resolve relative paths against the files that declare them.
3. Evaluate dependencies at both set and case level.
4. Construct the required static and dynamic contexts.
5. Load the inline expression or external query file.
6. Execute the query using the selected native language profile.
7. Check the result or error against the expected assertions.
8. Record the outcome and continue with the next case.

Distinguish malformed metadata and missing fixtures from query failures.
Report unknown case filters and runs that execute no eligible tests.

## 4. Implement assertion handling

A value assertion might look like this.

```xml
<test-case name="example-count">
  <test>count((1, 2, 3))</test>
  <result><assert-eq>3</assert-eq></result>
</test-case>
```

An expected error is also a successful outcome when the code matches.

```xml
<test-case name="example-division">
  <test>1 div 0</test>
  <result><error code="FOAR0001"/></result>
</test-case>
```

| Assertion | What to check |
| --- | --- |
| `assert` | Evaluate an assertion expression against the result |
| `assert-eq` | Value equality |
| `assert-deep-eq` | Deep sequence and node equality |
| `assert-type` | XDM sequence type |
| `assert-count` | Sequence cardinality |
| `assert-empty` | Empty sequence |
| `assert-true`, `assert-false` | Boolean value |
| `assert-string-value` | String representation and requested normalization |
| `assert-xml` | XML result comparison |
| `assert-permutation` | Order-independent comparison preserving multiplicity |
| `error` | Expected error code |
| `all-of`, `any-of`, `not` | Recursive combinations of assertions |

Use [typed XDM results](query-engine.md#current-typed-subset) to preserve
types, sequence order and node identity. Implement independent checks where
practical. A defect in the evaluator's equality implementation could otherwise
make an incorrect result appear correct.

## 5. Introduce standard error codes

Keep source locations and readable messages. Add standard error identities
so the runner can distinguish expected failures from unrelated errors.

| Code | Meaning |
| --- | --- |
| `XPST0003` | Syntax error |
| `XPST0008` | Unresolved variable or other static name |
| `XPST0017` | Unknown function or incorrect arity |
| `XPST0081` | Undeclared namespace prefix |
| `XPDY0002` | Required dynamic context is absent |
| `XPTY0004` | Type mismatch |
| `FOAR0001` | Division by zero |
| `FOAR0002` | Numeric overflow or underflow |
| `FORG0001` | Invalid lexical value for conversion |
| `FORG0006` | Invalid effective boolean value |

A proposed error representation is shown below. The Rust snippets in this
note are design sketches.

```rust
pub struct QueryError {
    pub code: ErrorCode,
    pub phase: ErrorPhase,
    pub message: String,
    pub span: SourceSpan,
}

pub enum ErrorPhase {
    Static,
    Dynamic,
    Serialization,
}
```

Keep unsupported features distinct from standard syntax or type errors.
An unimplemented feature must not accidentally pass a negative test.

## 6. Separate language and version

Use an explicit profile in the static context. Select the suite revision
independently of the language version because QT4 also contains older tests.

```rust
pub enum Language {
    XPath,
    XQuery,
}

pub enum Version {
    V31,
    V40,
}

pub struct LanguageProfile {
    pub language: Language,
    pub version: Version,
    pub features: FeatureSet,
}
```

The intended API would let callers select a profile explicitly.

```rust
let current = StaticContext::new(LanguageProfile::xquery31());
let future = StaticContext::new(LanguageProfile::xquery40());
```

Share the lexer, parser, AST, optimizer and evaluator. Gate grammar rules,
function signatures and semantic changes by profile. Include the profile
in compiled-query cache keys. Keep 3.1 regressions visible when enabling
4.0 features, including cases where 3.1 must reject newer syntax.

## 7. Resolve dependencies and environments

Handle context documents, external variables, namespaces, collections,
base URIs, collations, time zones, schemas and optional language features.
Resolve references to named environments and apply case-specific settings.

The engine and runner should share a description of available capabilities.
For example, an initial model could include the following fields.

```rust
pub struct Capabilities {
    pub schema_aware: bool,
    pub higher_order_functions: bool,
    pub maps: bool,
    pub arrays: bool,
    pub modules: bool,
    pub serialization: bool,
    pub update_facility: bool,
}
```

Separate requirements of the selected profile from implementation status.
A required feature that is missing counts as unsupported. An excluded
optional feature or a different language version makes a case inapplicable.
If the runner cannot interpret a dependency, record a harness skip.

## 8. Report results and regressions

The following numbers are illustrative. They are not YAX-DB measurements.

```text
YAX-DB XPath 3.1 Conformance
Discovered                 30,000
Not applicable              8,000
Applicable                 22,000

Passed                      6,400
Failed                      1,250
Unsupported engine         10,300
Unsupported harness         4,000
Timeouts                       50
Crashes                         0

Applicable pass rate        29.09%
Regressions                     0
New passes                    124
```

| Outcome | Meaning |
| --- | --- |
| PASS | Correct result or expected error |
| FAIL | Incorrect result, missing error or unexpected error |
| UNSUPPORTED | Applicable engine feature is missing |
| HARNESS-SKIP | Runner cannot set up or check the case |
| NOT-APPLICABLE | Case is outside the selected language or optional profile |
| TIMEOUT | Execution exceeded its time limit |
| CRASH | Worker terminated unexpectedly |

Report passes divided by applicable cases. Keep skipped and unsupported
counts visible. Store per-case JSON results with engine and suite revisions,
language profile, execution mode, elapsed time and diagnostic details.
Compare like-for-like runs and flag previously passing cases that fail,
skip or disappear.

## 9. Verify storage and execution modes

| Mode | Purpose |
| --- | --- |
| Native with indexes disabled | Reference traversal |
| Native with indexes enabled | Verify optimization correctness |
| Native on memory-mapped snapshots | Check storage independence |
| Xee | Differential comparison on the shared subset |
| Native XQuery | Verify semantics shared with XPath |

Use the typed API for native measurements. The string API can fall back to
Xee, which would obscure gaps in YAX-DB's own implementation. Treat official
expected results as authoritative when engines disagree.

## 10. Implementation order

1. **Establish a baseline.** Pin both suites, introduce language profiles,
   discover catalogs, select version dependencies, load external queries
   and collect JSON outcomes across failures. Start with native XPath 3.1.
2. **Improve correctness measurement.** Add standard error codes, type and
   equality assertions, compound assertions, context documents, namespace
   bindings and external variables.
3. **Automate regression testing.** Add bounded parallelism, isolated
   workers, timeouts, baseline comparison, CI checks and indexed versus
   unindexed differential runs.
4. **Expand to 4.0.** Add version-aware function registration and grammar,
   maintain separate XPath and XQuery 4.0 baselines and track specification
   changes against pinned suite revisions.

## References

- [W3C QT3 test suite](https://github.com/w3c/qt3tests)
- [QT4CG QT4 test suite](https://github.com/qt4cg/qt4tests)
- [QT4CG specifications](https://qt4cg.org/)
- [W3C XPath 3.1](https://www.w3.org/TR/xpath-31/)
- [W3C XQuery 3.1](https://www.w3.org/TR/xquery-31/)
