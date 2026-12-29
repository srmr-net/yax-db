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
in scope, **1,869 passed (13.86%)**. Indexed and scan-only runs produced identical
case outcomes and diagnostics.

| Status | Cases | Interpretation |
| --- | ---: | --- |
| PASS | 1,869 | 1,600 result assertions and expected errors during compilation (117), transformation (138) and serialization (14) |
| FAIL | 324 | 266 unexpected compiler errors, 13 unexpected dynamic errors and 45 result mismatches |
| UNSUPPORTED | 5,249 | Missing language features or unsupported catalog setup |
| SKIP | 6,039 | Dependency or resource gates |
| NA | 1,120 | Outside the XSLT 3.0 profile |

The native profile declares `XPath_3.1` and `serialization`. It loads file or inline XML, resolves
named environments and entry points, and passes trees, raw sequences
or serialized strings to assertions according to catalog output settings. Named templates can run without a context item. Initial
selections currently require a singleton node. Unsupported features and
fixture errors cannot satisfy expected-error assertions.

The runner evaluates catalog parameter expressions in their namespace context.
It supplies atomic static values before compilation, then binds stylesheet,
initial template and tunnel parameters separately. The XSLT catalog defaults
`assert-string-value` to whitespace normalization. Explicit
`normalize-space="false"` preserves whitespace.

[Principal output support](xslt-design.md#principal-output) added 378 passes,
retained every previous pass and exposed 52 failures in previously gated
cases. One previous failure now passes. The `output` set has 172 passes,
47 unsupported cases, six skips and seven out of scope. Three separate
`character-map` cases still fail (009, 017 and 026). The largest unsupported
groups are `xsl:choose` (1,053), `xsl:for-each` (658) and catalog packages (326).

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
