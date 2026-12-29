# XSLT 3.0 conformance runner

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
`aspiring` set. There is no native XSLT pass rate yet.

| Status | Cases | Meaning |
| --- | ---: | --- |
| NA | 1,120 | Specification dependency excludes XSLT 3.0 |
| SKIP | 6,475 | Unmet feature, unmodelled dependency or unavailable fixture |
| UNSUPPORTED | 7,006 | Eligible cases awaiting the native stylesheet compiler |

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
