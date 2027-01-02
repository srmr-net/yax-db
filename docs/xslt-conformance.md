# XSLT 3.0 conformance runner

## Run the native compiler

Initialize the suite with `git submodule update --init tests/suites/xslt30`.
Run the [native execution baseline](../tests/baselines/xslt-30-native.json)
from the repository root.

```sh
cargo run --locked -p qt-runner -- --suite xslt30 --xslt-native \
  --compare-baseline tests/baselines/xslt-30-native.json \
  --report target/xslt-native.json
```

The native baseline at `fddf1cf92008` covers all 14,601 cases. Of the 13,481
in scope, **7,167 passed (53.16%)**. Indexed and scan-only runs produced identical
case outcomes and diagnostics.

| Status | Cases | Interpretation |
| --- | ---: | --- |
| PASS | 7,167 | 5,690 result assertions and expected errors during compilation (588), transformation (868) and serialization (21) |
| FAIL | 367 | 227 unexpected compiler errors, 23 unexpected dynamic errors and 117 result mismatches |
| UNSUPPORTED | 642 | Missing language features or unsupported catalog setup |
| SKIP | 5,305 | Dependency or resource gates |
| NA | 1,120 | Outside the XSLT 3.0 profile |

The native profile declares `XPath_3.1`, `dynamic_evaluation`, `schema_aware` and `serialization`. It loads file or inline XML, resolves
named environments and entry points, and passes trees, raw sequences
or serialized strings to assertions according to catalog output settings. Named templates can run without a context item. Initial
selections currently require a singleton node. Unsupported features and
fixture errors cannot satisfy expected-error assertions.

The runner evaluates catalog parameter expressions in their namespace context.
It supplies atomic static values before compilation, then binds stylesheet,
initial template and tunnel parameters separately. The XSLT catalog defaults
`assert-string-value` to whitespace normalization. Explicit
`normalize-space="false"` preserves whitespace.

The `format-number` set has 59 passes and no failures. Nine cases are
feature-gated, four target XSLT 2.0 only and two use unsupported stylesheet
versions. The error set also checks [decimal format](xslt-design.md#decimal-formats)
placement, conflicting declarations, zero digits and symbol collisions.

All 45 `message` and 10 `assert` cases pass. The runner honors the catalog's
`enable_assertions` setting, including case-level overrides. It evaluates
`assert-message` against each captured document, including messages emitted
before termination. The [diagnostics API](xslt-design.md#messages-and-assertions)
also accepts explicit XML and text resources for diagnostic expressions.

The runner loads principal and secondary [packages](xslt-design.md#packages-and-component-visibility)
from the test and its environment. It reads each library name and version
from the package XML. The `package`, `package-version`, `use-package`,
`accept`, `expose`, `override` and `declared-modes` sets have 246 passes,
18 failures and 58 unsupported cases. All 14 declared-mode cases pass.

The [accumulator](xslt-design.md#accumulators) set has 50 passes,
3 failures, 14 unsupported cases and 40 skips. Separate sets cover
copied nodes, merge snapshots, applicability and mode conflicts.

An explicit catalog entry point takes priority. With a supplied source and
no explicit entry point, the runner applies templates to that source. This
establishes a current template rule for `xsl:next-match`. Without a source,
the runner can invoke the named `xsl:initial-template`. The host resolver
allows local XML and XSL fixtures within the catalog root.

The [conditional output](xslt-design.md#conditional-output) sets pass
72 of 72 `on-empty`, 12 of 14 `on-non-empty` and 26 of 27 `where-populated`
cases. The three remaining failures stay in the raw baseline.

- `on-non-empty-004` and `-005` copy an indented source element. The copied
  tabs and newlines are absent from the expected XML.
- `coco-100` depends on the XSLT `document()` function to load its stylesheet.

All eight [shadow attribute](xslt-design.md#conditional-inclusion-and-shadow-attributes)
cases and all 98 runnable `use-when` cases pass. Three cases target XSLT 2.0
only. The remaining case, `use-when-0136`, uses a DTD to include an external
entity. The runner keeps DTD processing disabled.

All 55 runnable [dynamic evaluation](xslt-design.md#dynamic-xpath-evaluation)
cases pass. The runner skips `evaluate-046` for streaming and `evaluate-048`
for higher-order functions. File-backed principal sources retain their URI
when whitespace rules rebuild the source tree.

All 37 runnable [error handling](xslt-design.md#error-handling) cases in
`try` pass, including `try-027`. Five cases target XSLT 2.0 only.
The runner passes the principal stylesheet filename
to the compiler for location assertions.

All 53 applicable [string analysis](xslt-design.md#analyzing-strings) cases
pass. Five cases target XSLT 2.0 only. The runner binds the initial source
under its declared URI and resolves relative XML fixtures for `doc()`
inside the pinned catalog. Explicit document bindings take precedence.

All 44 [stateful iteration](xslt-design.md#stateful-iteration) cases in
`iterate` pass. They cover typed parameters, implicit continuation,
absent focus on completion, nested exits and transfers through try/catch.
The 35 `si-iterate` cases still require the streaming profile.

[Map constructors](xslt-design.md#map-constructors) pass 46 cases in the
`maps` set with no failures. A non-atomic static variable blocks
`maps-014`. Two cases require higher-order functions.
`maps-017` requests JSON output but uses a document-rooted assertion against
a parentless element, so the runner skips it.

For [secondary results](xslt-design.md#secondary-results), the runner resolves
`assert-result-document` against the base output URI and checks the captured
XDM sequence or its serialization. It writes no stylesheet output files.

The [merge](xslt-design.md#merging) set has 57 passes. The runner skips
28 streaming cases. Another 20 need catalog collections, schema assertions
or template visibility. The one failure, `merge-097`, calls
`uri-collection()` with a directory glob that the host has not bound
(`FODC0002`).

The `result-document` set has 138 passes and no failures. Four cases are
feature-gated, 11 target XSLT 2.0 only and `result-document-1136` needs
the XPath namespace axis in its assertion.
The separate `current-output-uri` set has eleven passes and two failures
involving foreign top-level data and variable-rooted patterns.
`error-1500a` still needs read/write conflict detection.
`mode-1802` needs an external document for its initial selection.

The `number` set has 266 passes and no failures. Simplified stylesheets
(0810 and 0811) remain unsupported. Backwards
compatibility (0814 and 0815) and DTD processing (4501) remain disabled.
The native runner checks optional numbering series against their supported
ranges. Arbitrary integer formatting does not imply unlimited decimal
arithmetic in other test sets.

The `strip-space` set passes all 28 applicable cases. Case 009 requires
XSD 1.1 and case 019 targets older XSLT versions. The separate
`xpath-default-namespace-0108`, `-0201` and `-0202` cases differ from their expected
XML only by a leading newline explicitly emitted by `xsl:text`. All three
remain recorded as failures.

The `key` set has 87 passes, five failures, one unsupported case and six
skips. Cases `key-021`, `key-044` and `key-045` require external documents. Cases
`key-043` and `key-066` read foreign top-level data with `document('')`.

The `function` set has 77 passes, five failures,
22 skips and six cases outside the profile. Case `function-0302b` still fails its
`element-available()` assertion. Two failures use foreign top-level stylesheet elements.
The `next-match` set has 39 passes, one unsupported case and no failures.
The `import-schema` set has 174 passes and seven failures. The `validation`
set has 44 passes and two failures. The runner skips `validation-0201`
because its expected output file `schvalid001.out` is unavailable.

The runner validates strict and lax source documents against catalog
schemas and evaluates result assertions with the stylesheet's schema registry.

The [XML reader](xslt-design.md#streaming-xml-input) handles eligible
record paths, iteration, all four grouping forms, dynamic XML construction,
nested set operations, scalar accumulators and presorted merges. Streaming is opt-in.
`cargo test --test xslt stream` checks incremental output against tree
execution, early delivery, input errors and write failures. The native
catalog baseline measures tree execution.

The largest unsupported groups are template return types (104),
catalog source configurations (60) and stylesheet versions (43).

## Streaming regression baseline

The [streaming baseline](../tests/baselines/xslt-30-streaming.json) uses the
same pinned catalog as the native baseline with the added `streaming`
feature. It covers 14,601 cases, including ordinary non-streaming tests.
Of 13,481 in scope, 8,078 passed (59.92%), 550 failed, 2,367 were
unsupported and 2,486 were skipped. Compare the indexed run with

```sh
cargo run --locked -p qt-runner -- --suite xslt30 --xslt-native \
  --xslt-feature streaming \
  --compare-baseline tests/baselines/xslt-30-streaming.json \
  --report target/xslt-streaming.json
```

The experimental profile checks the selected entry and declared streamable
modes. Streaming cases must have an incremental plan. Inspect `streamed`
in the case details to distinguish reader execution from static errors.
Of 2,819 additional cases, 840 passed result assertions, three passed with
expected dynamic errors and 68 passed with expected static errors.
Another 183 failed and 1,725 were unsupported. No case
stopped at unclassified XPath streamability. The main remaining blocker
is missing incremental input plans (1,043 cases). Another 147 cases need
XSLT instruction classification.

Format 2 adds `streaming.passes`, keyed by catalog case ID, and
`streaming.counts`. The runner distinguishes `reader`, `reader_error`,
`serialization_error` and `static_error`. A lost pass, a new crash or a
changed execution category for an existing pass fails comparison. New
passes are reported for review. Comparisons work without `--report`.

The QT regression workflow runs the streaming gate alongside the inventory
and native gates. To run just the streaming checks locally, use

```sh
ulimit -s 65536
cargo test --release --locked -p qt-runner --test baseline \
  xslt30_streaming -- --include-ignored
```

To refresh the snapshot, replace `--compare-baseline` with
`--write-baseline` and write to a temporary path. Review the per-case
changes before replacing the tracked file. A scan-only run has a different
configuration. Compare its report with the indexed report by case ID,
including the streaming categories.

## Inspect individual cases

Inspect the report's `xslt` entries for the last phase and diagnostics. Run a
single case or check scan-only execution with these commands.

```sh
cargo run --locked -p qt-runner -- --suite xslt30 --xslt-native --set mode --case mode-1405
cargo run --locked -p qt-runner -- --suite xslt30 --xslt-native --scan --report target/xslt-scan.json
```

An unbaselined run exits unsuccessfully on case failures. CI compares the
indexed profile and rejects lost passes or new crashes. To refresh the
snapshot, replace `--compare-baseline` and its path with
`--write-baseline target/xslt-native-candidate.json`. Review per-case changes
before replacing the tracked file. Scan, inventory and external configurations
cannot be compared against the native indexed snapshot.

## Check the pinned catalog

Run from the repository root.

```sh
git submodule update --init tests/suites/xslt30
cargo run --locked -p qt-runner -- --suite xslt30 \
  --compare-baseline tests/baselines/xslt-30.json \
  --report target/xslt-inventory.json
```

The default run inventories the suite without executing stylesheets. At
`fddf1cf92008` it covers 14,601 cases across 234 sets, including the empty
`aspiring` set. Use `--xslt-native` for execution.

| Status | Cases | Meaning |
| --- | ---: | --- |
| NA | 1,120 | Specification dependency excludes XSLT 3.0 |
| SKIP | 6,475 | Unmet feature, unmodelled dependency or unavailable fixture |
| UNSUPPORTED | 7,006 | Eligible cases with no processor selected |

Use `--set copy-of --case copy-of-001` without baseline comparison to inspect
one case. The report keys `cases` and `xslt` share the same set/case IDs.
They record outcomes, reasons, environment names, principal stylesheets,
entry points, dependencies and assertion kinds.

CI compares the catalog revision, ordered IDs, configuration, status rows
and reason counts. After a deliberate suite update, use
`--write-baseline target/xslt-candidate.json` instead of `--compare-baseline`.
Review the diff and update the snapshot test before replacing the tracked
inventory. Keep execution baselines separate.

## Execute with a trusted adapter

```sh
cargo run --locked -p qt-runner -- --suite xslt30 \
  --set xpath-compat --case xpath-compat-0301 \
  --xslt-processor ./my-adapter --xslt-feature backwards_compatibility
```

Supply an executable implementing the protocol below. Repeat
`--xslt-feature NAME` for each supported catalog feature. All default to
absent. Both set and case dependencies apply, including negative requirements.
Other implementation-specific dependencies remain skipped.

The runner starts one process per eligible case. The adapter owns resource
isolation, timeouts and output capture. Run only trusted code. Disable network
access and capture secondary outputs in memory. The runner checks direct
fixture paths against the suite root but cannot sandbox the child.

## JSON protocol version 1

Read one JSON object from standard input through EOF. The request contains
`version`, `case`, absolute suite `root`, set `directory`, `set_file`, `scan`,
`features`, resolved `environment` or null, `test`, `dependencies` and a
`serialization` flag. Catalog elements have `name`, an `attributes` object,
`text` and ordered `children`. Resolve fixture paths relative to `directory`.
Use the original set file when lexical XML or inherited namespaces matter.

Write one JSON object to standard output and exit successfully. Send
diagnostics to standard error. For example, a successful response for the
compatibility case above is

```json
{"xml":"<out>15</out>"}
```

- Supply one principal value using `xml` (a document), `string` or
  `"empty":true`. Other XDM values require a future protocol extension.
- Supply `serialized` or `serialization_error` for serialization checks.
  A serialization-only response is sufficient for output-only assertions.
- Return `{"error":"XTTE0510"}` for a transformation error or
  `{"unsupported":"packages"}` for an unavailable capability.
- Optional `documents` maps catalog URIs to result objects. Optional
  `messages` contains an array of result objects.

The runner checks expected errors, XML, serialization, XPath assertions,
messages, secondary documents and composite assertions. XPath sees the
principal value as `$result` and a singleton as the context item.
Unsupported assertions such as warnings are skipped. Malformed responses
and nonzero process exits fail the case.
