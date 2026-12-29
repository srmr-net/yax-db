# XPath and XQuery conformance testing with QT3 and QT4

The [Rust runner](../tools/qt-runner/src/main.rs) uses the native typed
evaluator. [Tracked baselines](#2-run-and-compare) cover XPath and XQuery
3.1 on both pinned catalogs. See the [XSLT runner guide](xslt-conformance.md)
for stylesheet tests and the separate XSLT inventory.
The separate XQuery Update profile uses QT4 only. Version 4.0 evaluation is
still planned.

See the [QT3 coverage audit](qt3-audit.md) for every skipped, unsupported or rejected 3.1 case and the results of diagnostic runs.

## XQuery Update 3.0

The `xquf30` profile runs the 45 `upd/` sets in the pinned QT4 catalog,
including converted XQUTS cases. It uses XQuery 3.1 syntax and accepts
XQUF 1.0+ and 3.0+ dependencies. The [tracked baseline](../tests/baselines/qt4-xquf-30.json)
contains 1,510 cases. Two fall outside the selected versions. Of the 1,508
in scope, 1,472 passed (97.61%), 6 failed and 30 were skipped. No cases remain rejected or unsupported at runtime.

An earlier run gained 21 passes covering mixed stored and constructed targets, updating
return clauses, recursion, revalidation declarations and literal node
assertions. The runner checks empty unprefixed element literals and text
literals independently, preserving node kind, expanded names and content.

Adding `transform with` gained 186 passes over the
initial baseline of 998, including all 102 previously failing or rejected
cases in the 105-case `upd-TransformWith` set.

All 31 `upd-FunctionDeclaration` cases pass. Legacy declarations and
dispatch by linked expression class added 26 passes. Source-free execution
added 61 passes, including all 58 remaining `upd-AdditionalTyping` cases.

Namespace propagation and conflict timing added eight passes. All 25
`upd-TryCatchExpression` cases pass. The six `upd-propagateNamespace`
assertions still fail strict XML comparison. Their queries preserve single
spaces between elements while their expected XML contains indented line
breaks. Comparing the trees without whitespace-only text nodes confirmed
the same names and namespace values in all six cases. The baseline retains
the strict results.

All 13 `upd-fn-put` cases and both updating function references pass.
The runner binds decoded XML outputs to case-local document URIs after the
step completes. Subsequent queries and assertions can read them with
`doc()`. Rust tests also cover non-XML output methods.

Each case starts from fresh fixtures. Within the update profile the
compiled expression class determines execution, including when a converted
case omits `update="true"` on a call to an updating function.
Simple and vacuous steps evaluate normally. Intermediate values are
discarded after evaluation, and errors propagate to the case assertions.
The final step supplies the result.

Each updating step reads the original state of all mutable fixtures.
The runner validates the complete update list before rebinding changed
documents by variable, document URI and context item. Untouched documents
keep their identity. With one mutable source and no explicit focus, the
runner uses that document as the context item. With several sources, use
`role="."` to select the focus. All 12 multi-document cases pass.

The runner checks query errors during compilation, planning and application.
It imports XML fixtures through the shared byte reader. Storage publication
and crash recovery have separate Rust tests.

```sh
cargo test --locked -p qt-runner --test baseline qt4_xquf30_baseline -- --ignored
cargo run --locked -p qt-runner -- --suite qt4 --language xquf30 --report target/xquf.json
```

The regression test compares indexed execution with the baseline and
checks every case against scan-only execution. The report lists individual
errors and skip reasons. Each step can update constructed trees alongside
mutable sources. Private roots are discarded after the step.

Strict, lax and skip revalidation added 65 passes. Two previously passing
tests now skip because they require strict or lax mode to be unavailable.
The net gain is 63 passes. All applicable
revalidation tests pass. The six remaining failures concern XML comparisons.
The runner skips 27 static typing cases and three cases requiring a
supported revalidation mode to be absent. Duplicate revalidation
declarations raise `XUST0003`. See [update validation](xml-schema.md#xquery-update-revalidation).

## Schema-aware environments

The runner loads local XSD 1.0 fixtures before binding sources, even when a
source precedes its schema. Global environments resolve files relative to the
catalog. Local and inline environments use the test set directory. A supplied
schema URI must match the target namespace. The runner resolves explicit
XQuery schema locations inside the canonical suite root and skips unavailable
hints when another succeeds. It links multipart schema hints together and
resolves nested imports and includes relative to each XSD inside the same
suite root. It never fetches schemas from the network.
The XPath functions namespace has an embedded schema for analyzed strings
and validated JSON trees.

The runner materializes schema defaults, strips ignorable whitespace in
element-only content and validates the resulting document before binding.
Strict validation requires a declared root. Lax validation checks known
declarations and permits undeclared elements. Omitted validation and
`validation="skip"` leave the source untyped. The focus, external variables,
`doc()` and collections retain validated nodes. Parameters, schema imports
and type assertions use the environment's registry.

Missing fixtures, unsupported schemas and invalid sources are setup skips.
They cannot satisfy expected query errors. The [XSD subset](xml-schema.md)
limits coverage. Updated trees carry snapshot-local annotations into subsequent steps.
XML sources, collections, `doc()` and staged `fn:put()` documents use the
[streaming XML importer](../README.md#import-xml). Local schemas and
external XML expectations use the same decoder. Text and JSON resources
retain their own encoding rules.

The schema-aware validation sets pass all 85 in-scope QT3 cases and all 90
in-scope QT4 cases. The runner also validates the catalog itself. The pinned
QT4 `app-CatalogCheck/Catalog014` reports one missing coverage declaration.
In `fn/json-to-xml.xml`, `json-to-xml-045a` requires `XQ40+` but neither
the case nor its set supplies `covers-40`. This is a raw failure. It has
no registered correction to the expected result.

## Current state

At `4110dc0`, streaming string construction and tail-call optimization added
three XPath and nine XQuery passes per catalog. Neither 3.1 profile reported
an `UNSUPPORTED` result. All five profiles retained every previous pass,
and indexed and scan-only diagnostics matched case by case.

At `9c5129e`, the [audit fixes](qt3-audit.md) added 107 XPath and 122 XQuery
passes on QT3, and 106 XPath and 121 XQuery passes on QT4. No profile lost
a pass. Indexed and scan-only results matched, including diagnostics.
The QT4 Update baseline was unchanged.

| XPath 3.1 outcome | QT3 | QT4 |
| --- | ---: | ---: |
| Test sets | 428 | 787 |
| Discovered cases | 31,821 | 50,891 |
| Excluded by specification version | 9,341 | 27,659 |
| In scope | 22,480 | 23,232 |
| Passed | 21,986 | 21,982 |
| Compilation rejected | 0 | 3 |
| Unverified or skipped | 493 | 1,241 |
| Unsupported during evaluation | 0 | 0 |
| Explicit mismatches | 1 | 6 |
| Passes / in scope | 97.80% | 94.62% |

At `108afe0`, each XPath catalog gained 27 passes over the reports from
`537a5d2`. Fifteen former compile rejections, nine skips and three mismatches
now pass in each suite. No passes were lost. Indexed and scan-only outcomes
and diagnostics matched for every case. The subsequent name-test and
parser changes added two more
XPath passes per catalog.

These are development measurements. The denominator includes unsupported
language features and incomplete harness support. The percentages do not
establish W3C conformance. Both suites overlap, so keep their counts separate.

### XQuery 3.1 checkpoint

Both full catalogs completed with the standard release runner. Indexed and
scan-only reports matched case by case, including diagnostics. No cases
timed out or panicked.

| Catalog | In scope | Passed | Rejected | Skipped | Unsupported | Mismatches |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| QT3 | 31,549 | 30,962 (98.14%) | 0 | 586 | 0 | 1 |
| QT4 | 33,108 | 31,084 (93.89%) | 0 | 2,016 | 0 | 8 |

The `prod-DirectConstructor` set passes all 91 QT3 and 93 QT4 cases.
For `Constr-pi-content-9`, the XQuery lexer recognizes the complete
processing instruction, so the adjacent lookup and constructor raise
`XPST0003`. See [direct XML constructors](query-engine.md#direct-xml-constructors).

The QT4 `prod-Predicate` set passes all 186 in-scope XPath cases and all
226 in-scope XQuery cases. In `predicate-530`, the positional filter now
stops after the first item, leaving the later division by zero unevaluated.

Schema composition and multipart location hints added seven XQuery passes
per catalog in `prod-SchemaImport`, with no regressions in any profile.

Identity constraints, derivation checks and XML fixture decoding added
47 QT3 and 49 QT4 XQuery passes, plus two XPath passes per catalog.
The Update profile retained all 1,472 passes.

Broader XSD support added 282 QT3 and 292 QT4 XQuery passes, plus six
XPath passes per catalog. The additional cases cover groups, wildcards,
restrictions, typed constructors, map keys and ID references.

Earlier schema-aware query changes added 178 QT3 and 181 QT4 XQuery passes
and 60 XPath passes per catalog. These include user-defined constructors,
union tests, typed function conversion, validated JSON, schema imports and
type preservation during construction. No previous passes were lost.

### Earlier milestones

Environment parameters, expression assertions and more precise static errors
added 652 QT3 and 603 QT4 XQuery passes. XPath gained 508 and
462 passes respectively. The runner now checks QName permutations in
`group-015` and distinguishes invalid schema tests from missing declarations.
All previously passing cases still pass. Three collection mismatches now
pass in each XQuery catalog. Unverified XQuery error codes fell from 173
to 17 on QT3 and from 182 to 17 on QT4.

The builder collapses XML whitespace in `xml:id` on import and construction.
This fixes `fn-doc-37` in both languages. The parser also checks schema import
syntax, namespace bindings and location URIs before resolving registered schemas.

Seven QT4 cases use syntax outside the selected 3.1 language. The runner
keeps their original outcomes. [Regression tests](../tests/xquery_language.rs)
check equivalent operations in 3.1 syntax.

- `map-merge-420` and `map-merge-421` use bare map constructors in both
  profiles. The 3.1 forms use `map{...}` and reject the invalid duplicate policy.
- `xqhof43` and `xqhof44` use the 4.0 `fn(...){...}` shorthand. With
  `function(...){...}`, arity lookup leaves the function body unevaluated.
- `hof-907`, `cbcl-div-014` and `cbcl-div-016` include XQuery declarations
  in XPath tests. XPath inline functions reproduce the expected errors.

[Grammar and binding fixes](query-engine.md#xquery-declarations-and-bindings)
added 172 QT3 and 181 QT4 XQuery passes, including all six previous
variable declaration and default-value mismatches in each catalog.
XPath gained 48 passes in each catalog. No previous passes were lost.
All six previously rejected QT3 examples of `id`, `idref` and
`element-with-id` now pass. They use `validate lax` with `xml:id` and
explicit schema types on descendant elements. At that checkpoint no QT3 XQuery cases were
rejected at compilation.

[String constructors and pragmas](query-engine.md#string-constructors-and-pragmas),
annotations, ordering and construction modes, and context items added
319 QT3 and 325 QT4 XQuery passes. The assertion changes added two XPath
passes in each catalog. No previous passes were lost. Across the seven
focused XQuery sets, QT3 passed 287 cases and QT4 passed 293. Both skipped
only `contextDecl-056` and `contextDecl-057`, which require a schema.

[XQuery output declarations](query-engine.md#xquery-output) and serialization
assertions added 361 QT3 passes and 365 QT4 passes without losing a pass.
All HTML cases pass (64 QT3, 65 QT4), as do all 49 XHTML cases in each
catalog. Each adaptive set passes 88 cases and skips one XSD 1.1 dependency.
The two cases requiring serialization to be disabled are excluded from
the 37 passes in each `prod-OptionDecl.serialization` set.

All 41 in-scope `prod-DecimalFormatDecl` cases pass in each catalog.
Decimal formats and QT environment support added 504 XPath and 628 XQuery
passes on QT3, plus 35 XPath and 90 XQuery passes on QT4. Most of the
difference comes from QT3's shared specification examples environment.
In XQuery, `numberformat63` exceeds the numeric literal range and
`numberformat121` and `numberformat122` reach the call nesting limit.

The XML-to-JSON checkpoint added 106 XPath passes in each catalog,
162 XQuery passes on QT3 and 164 on QT4. All 82 in-scope XPath
`fn-xml-to-json` cases pass in each catalog. XQuery passes 137 QT3 and
139 QT4 cases. Each skips four schema imports and three XML 1.1 cases.
The gains include 24 `fn-parse-json` cases in each profile. The parser
accepts the `liberal` option and enables no nonstandard syntax.

Date and time formatting gained 17 QT3 and 14 QT4 XQuery passes.
Eight previously skipped `olson-timezone` cases also pass in each XPath
catalog. The runner ignores surrounding XML whitespace in expectations
for element sequences while retaining whitespace inside and between elements.
The only remaining formatting mismatch is QT3 `format-date-011`, whose
week-of-month expectation was corrected in QT4.

The control-flow and document-root changes added 292 passes on QT3
and 295 on QT4 over the JSON checkpoint. Neither catalog lost a pass.
The XQuery 3.1 control-flow sets have no mismatches or compilation
rejections. Counts exclude cases outside the selected language profile.

| Test set | QT3 passes | QT4 passes | Skipped per catalog |
| --- | ---: | ---: | ---: |
| `prod-SwitchExpr` | 27 | 30 | 0 |
| `prod-TypeswitchExpr` | 67 | 67 | 5 |
| `prod-TryCatchExpr` | 172 | 172 | 1 |

Five typeswitch cases require schema imports. The remaining try/catch
case uses `validate`. The catalog's copy module now runs its typeswitch,
exercising the document-root requirement for ID and IDREF lookups.

All 318 in-scope `misc-JsonTestSuite` cases pass in each catalog. QT4 has
one additional case outside the 3.1 profile. Fixing the decoding error for
malformed UTF-8 recovered 13 cases in each catalog. Decoding URI paths
once before opening local resources recovered the QT3 filename containing
`#`. The runner still checks canonical paths against the suite root.

Base URI, namespace and related parser changes added 114 QT3 passes and
116 QT4 passes over the previous indexed reports. All 38 base URI declaration
cases pass in each suite. All in-scope namespace declaration and copy cases
pass (44 and 36 in QT3, 48 and 57 in QT4). The runner now uses the test-set
filename in the base URI for inline expressions and the query file for
external expressions. Explicit environment overrides still take priority.

All 82 in-scope `fn-base-uri` cases now pass in both catalogs, including
`K2-BaseURIFunc-21`. Two QT4 expectations still need review.

- QT4 `default_namespace-025` expects `##any` to match elements across
  namespaces. The 3.1 engine treats the declaration as a literal URI.
- QT4 `fn-namespace-uri-for-prefix-24` wraps a missing binding in
  `fn:string()` and expects an empty sequence. The lookup returns an empty
  sequence and the wrapper converts it to one empty string.

The earlier ordering and map changes gained six passes per catalog over `108afe0`
with no losses. All four `functx-functx-get-matches` cases and
`fold-left-009` passed eight consecutive runs of their containing sets
in each mode and catalog. The final atomic path step now preserves its
input focus, including repeated nodes. Node results use tree creation
order and preorder within each tree.

`op-same-key/same-key-023` builds 421,875 string keys and tests lookup,
removal and replacement for each key. This case previously exceeded a
60-second limit in all four runs. It now passes in all four and took
3.41 seconds in a standalone QT3 release run on the local i3-8100.

### XPath progress

The first QT3 run passed 1,299 cases. Restricting text merging to siblings
raised the initial baseline to 1,318. Standard error checks and schema
constructors added 3,656 passes without losing any. Temporal operators and general
comparison conversions added another 1,144 passes with no regressions.
The expanded core library added 2,768 passes. Regular expressions and
quantified expressions added 1,514 more without losing any previous passes.
Locale-sensitive collations and catalog support added 134 QT3 passes
and 143 QT4 passes without regressions. Conditional expressions and syntax
checks added 37 passes in each suite. Type operators and conversion fixes
added 3,215 QT3 passes and 3,257 QT4 passes with no lost passes.
`distinct-values()` and `deep-equal()` added 278 QT3 passes and 286 QT4
passes without regressions. Indexed and scan-only QT3 reports
matched case by case. At that checkpoint, three unsupported QT3 evaluations
exceeded the materialized range limit.

The [local regexml patch](../vendor/regexml/PATCHES.md) resolves QT4
`fn-matches-70` and `fn-matches-72`. Multiline `$` stops before a final LF.
A failed repetition preserves the last successful capture. A group that
never participates matches the empty string when referenced (`fn-matches-71`).
Indexed and scan-only runs agree in both catalogs.

The runner now attempts cases marked `higherOrderFunctions` and checks
`function(*)` assertions. Named function references, dynamic calls and
URI-qualified names added 315 passes in each suite without losing passes.
Inline functions, closures, partial application, sequential `let` bindings
and numeric promotion in assertions added 76 QT3 passes and 75 QT4 passes
without regressions. Typed function tests, coercion and typed `assert-type`
checks added 13 QT3 passes and 18 QT4 passes. The runner uses the native
sequence type parser for function signatures and checks primitive types
independently.

Higher-order sequence functions, dynamic lookup and `fn:QName` added
493 QT3 passes and 491 QT4 passes with no lost passes. That checkpoint
identified 180 missing signatures in QT3 and 163 in QT4.

The [native library expansion](query-engine.md#native-standard-library)
and runner support for collection types and bound resources added 3,810
QT3 passes and 3,908 QT4 passes. Neither suite lost a pass. Indexed and
scan-only reports matched case by case. The `fn-function-lookup` sets have
no rejections or mismatches. QT3 now passes 652 and skips 14 in scope.
QT4 passes 650 and skips 16.

Of the previous explicit mismatches, 275 now pass in QT3 and 258 in QT4.
Seven cases in each suite originally reached unverified assertions.
[Integration tests](../tests/standard_library.rs) check those scenarios
separately. At that checkpoint, numeric formatting, serialization and locale sort
keys accounted for many mismatches. At that checkpoint, four QT4 folds exceeded the materialized range limit.

[Map and array lookup](query-engine.md#map-and-array-lookup), arrow calls
and key comparison fixes added 192 QT3 passes and 205 QT4 passes without
losing any. The runner now checks literal nested maps, arrays and sequences
for `assert-deep-eq` and preserves multiplicity for `assert-permutation`.
The parser rejects obsolete `??` syntax with `XPST0003`.

All in-scope `prod-Lookup` and `prod-UnaryLookup` cases pass (133 in QT3,
134 in QT4). The assertion and syntax changes added 116 QT3 passes and
126 QT4 passes overall. Neither suite lost a pass. Indexed and scan-only
reports matched case by case. Those checks exposed issues with unused
namespace declarations and duplicate JSON keys. Duplicate handling is now fixed.

The collection checkpoint added 655 QT3 passes and 699 QT4 passes. Every
one of the 133 previously skipped map and array function cases requiring
`assert` passed in each suite. The `map-*`, `array-*`, `prod-Map*` and
`prod-Array*` sets passed all 515 in-scope QT3 cases. QT4 passed 549 and
skipped `map-merge-420` and `map-merge-421`, which use bare map constructors
outside the 3.1 grammar. The runner also exposed three serialization
mismatches in both suites and twelve QT3 range cases beyond `i64`.

Standard functions and runner improvements added 499 QT3 passes and 526
QT4 passes without losing any. All executed serialization cases pass (92
QT3, 103 QT4), with 31 skipped in each suite. The runner also exercises
localized pictures, typed atomic parameters and relative resource URIs.

One calendar expectation differs between suites. QT3 `format-date-011`
assigns 2006-01-30 to week 5 of January. The corrected QT4 case assigns
it to week 1 of February. YAX-DB follows the Thursday of the ISO week,
2006-02-02, and leaves the QT3 mismatch visible.

JSON surrogate handling, query-time XML parsing and XML assertions added
173 QT3 passes and 175 QT4 passes. No previous passes were lost. Indexed
and scan-only case reports agree. All 17 in-scope `fn-parse-xml` tests pass
in both suites. All 155 previously skipped QT3 XML assertions pass, as
do 158 of 159 in QT4. The remaining QT4 case, `analyzeString-041`, includes
indentation text without requesting normalization. The runner preserves
that mismatch. A separate regression test verifies both sibling groups
against the compact XML.

Arbitrary-precision integers and integer assertion support added 15 QT3
passes and eight QT4 passes. All twelve QT3 cases in the `RangeExpr-409`
and `RangeExpr-411` groups now pass. The runner checks parenthesized
integer sums and differences independently, including QT4's expected
value for `-9223372036854775808`.

[Lazy sequences](query-engine.md#lazy-sequences) added six QT3 passes
and 16 QT4 passes. Both directions of `fold-*-022` and `fold-*-023`
now pass over 100 million integers. The evaluator checks lexical scope
before pulling the first item, so short-circuiting cannot hide an
unbound variable.

Streaming aggregates and general comparisons added four QT4 passes.
`RangeExpr-408i`, `RangeExpr-408j`, `RangeExpr-410i` and `RangeExpr-410j`
compare scalar integers with reversed ranges of 100 billion items.
The evaluator uses the endpoints directly.

## 1. Populate the pinned suites

Follow the [submodule guide](qt-submodules.md). Ordinary workspace tests
run without the suites. Use the recorded revisions for comparisons.

```sh
git submodule update --init tests/suites/qt3 tests/suites/qt4
git submodule status
```

The measurements above use [QT3 revision 201a6e4](https://github.com/w3c/qt3tests/tree/201a6e466940cdfc727f4babfedcde5332b9f578)
and [QT4 revision 1910303](https://github.com/qt4cg/qt4tests/tree/1910303e0aaab9d378022125a47a9434392a2d1e).
The runner checks for local changes in the selected suite.

## 2. Run and compare

Each indexed 3.1 baseline records
the suite revision, language, ordered case digest and per-case outcomes.

| Pinned suite | XPath 3.1 | XQuery 3.1 |
| --- | --- | --- |
| QT3 | [21,986 passes](../tests/baselines/xpath-31.json) | [30,962 passes](../tests/baselines/xquery-31.json) |
| QT4 | [21,982 passes](../tests/baselines/qt4-xpath-31.json) | [31,084 passes](../tests/baselines/qt4-xquery-31.json) |

Run the [CI check](../.github/workflows/qt-regression.yml) from the repository
root after initializing both submodules. The larger stack accommodates
deeply nested catalog expressions. Reduce the test thread count to limit
concurrent runner processes.

```sh
ulimit -s 65536
cargo test --release --locked -p qt-runner --test baseline -- --include-ignored --test-threads=4

# Run only QT3 XQuery, including the scan comparison
cargo test --release --locked -p qt-runner --test baseline native_xquery31_baseline -- --ignored

# Inspect one case or compare an indexed profile directly
cargo run --release --locked -p qt-runner -- --set fn-true --case fn-true-1
cargo run --release --locked -p qt-runner -- --suite qt4 --language xquery31 \
  --compare-baseline tests/baselines/qt4-xquery-31.json --report target/qt4-xquery.json
```

The indexed comparison fails on a lost pass, a new panic or a different
catalog configuration. New passes cannot offset lost passes. Existing
non-passing cases can change status without failing the comparison, except
when a registered correction stops matching.
The integration tests then compare scan-only outcomes and diagnostics
against the indexed run for every case. Reports land in
`target/qt-regression/`. CI retains them on failure. Ordinary workspace
tests validate snapshot structure and counts without running the catalogs.

### Known test-suite defects

The [registry](../tools/qt-runner/src/defects.rs) records the suite, affected
Git revision, full case ID, published and corrected tokens, rationale and
upstream commit. Only normalized `assert-string-value` assertions with one
unambiguous token replacement are supported. The runner checks the entire
result against the corrected expectation without evaluating the query twice.

For example, inspect the QT3 calendar discrepancy with

```sh
cargo run --release --locked -p qt-runner -- --suite qt3 --language xpath31 \
  --set fn-format-date --case format-date-011 --report target/calendar.json
```

The report retains the raw `FAIL` in `cases`, `counts` and the baseline row.
Pass rates use those raw results. `failure_summary` splits raw failures into
`implementation` and `known_defects`. Other statuses keep their own counts.
The `defects` object records the review state for each registered case run.

| State | Action |
| --- | --- |
| `KNOWN_DEFECT` | The corrected result matched. A focused run succeeds. |
| `CORRECTION_NOT_MET` | Inspect the engine result. The run fails even if the baseline already recorded a failure. |
| `UPSTREAM_CORRECTED` | The catalog now contains the correction. Remove the obsolete entry after review. |
| `REVIEW_REQUIRED` | The pinned revision or assertion changed. Review the upstream change before updating the registry. |

The last two states apply no exception. Normal catalog comparisons and
exit rules apply. To register another defect, add a reviewed entry and a
test covering a nearby incorrect result. Keep the suite checkout unchanged.

### Refreshing a baseline

First run the comparison and review the changed case IDs. Generate a
candidate outside the tracked directory and inspect its diff before
replacing the matching file. For example, to update QT3 XPath, run

```sh
cargo run --release --locked -p qt-runner -- --suite qt3 --language xpath31 \
  --write-baseline target/xpath-31.json --report target/qt3-xpath-candidate.json
git diff --no-index tests/baselines/xpath-31.json target/xpath-31.json
```

A difference gives `git diff --no-index` exit status 1. After review, copy
the candidate into place and rerun the checks. When updating a submodule,
regenerate all profiles for that catalog together. Keep the full
reports under `target/` and commit only the compact snapshots.

Each baseline stores one character per case in catalog order within its
set. The codes are P (pass), F (failure), R (compile rejection), N (out of
scope), S (skip), U (unsupported evaluation) and C (caught panic). Reports add a `cases` object keyed
by `set/case`, including diagnostics. A source digest covers engine and
runner files alongside the base Git revision.

The runner handles inline and external UTF-8 queries, specification
dependencies, UCA fallback features, supported collation URIs, namespace
bindings, named and inline environments, XML context documents and
document variables. After loading documents, it evaluates each parameter's
`select` as XPath in declaration order. Parameters may contain sequences,
use qualified names and reference earlier bindings. The runner checks any
declared `as` type before binding the value. Missing selections and invalid
parameter values leave the case unverified. Collections can contain
documents or the results of catalog queries, including atomic values and
JSON maps. Mixed source and query collections are skipped. A `context-item` selection
runs as XPath after parameter binding and must
return exactly one item. The runner also checks named element types and
literal entity text in string expectations. The default base
is a virtual URI under `https://suite.invalid/` for the test set directory.
A catalog base URI overrides it and `UNDEFINED` clears it. An explicit text
binding takes precedence over suite files. The runner checks canonical file
paths against the suite root and never fetches external URIs. The same
suite-local resolver supplies unbound XML documents to `doc()` and
`doc-available()` and provides XML general entities. Explicitly bound
documents take precedence.

The [XML assertion checker](../tools/qt-runner/src/assertions/xml.rs)
compares inline and file-backed expected fragments against the serialized
result. It resolves expanded names, sorts attributes, merges adjacent text
and checks child order, comments and processing instructions. Prefixes
matter unless `ignore-prefixes` is true. Text whitespace is significant
unless the assertion requests normalization. Invalid expected fragments
and missing files remain unverified.

For serialization assertions the runner serializes the evaluated sequence
once with the main module's output parameters. It compares exact text or
applies XPath regex flags. Only errors from this step can satisfy
`assert-serialization-error`. Other assertions retain the original XDM items.

The runner checks literals and integer ranges independently. For other
`assert-eq` and `assert-deep-eq` expectations it uses native XPath value
equality or `deep-equal`. These checks share the engine under test.
`assert-permutation` consumes each matching item once. It accepts computed
atomic sequences, including QNames and NaNs, plus literal maps and arrays.
For `assert`, the runner binds the original XDM sequence to
`$result` and evaluates the assertion as native XPath in the case environment.
A false effective boolean value fails the assertion. An unsupported expression,
evaluation error or undefined effective boolean value leaves it unverified.
An assertion error cannot satisfy an expected error on the test expression. Errors without verifiable standard codes cannot earn
passes. Unknown dependencies and unsupported environments are skipped.
Process isolation and timeouts are still pending. Run trusted suites only.

The remaining sections describe the design and longer-term work.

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
| `assert-serialization` | Inline or file-backed serialized text |
| `serialization-matches` | XPath regex and flags applied to serialized text |
| `assert-serialization-error` | Serialization error code or wildcard |
| `assert-permutation` | Order-independent comparison preserving multiplicity |
| `error` | Expected error code |
| `all-of`, `any-of`, `not` | Recursive combinations of assertions |

Use [typed XDM results](query-engine.md#current-typed-subset) to preserve
types, sequence order and node identity. Implement independent checks where
practical. A defect in the evaluator's equality implementation could otherwise
make an incorrect result appear correct.

## 5. Standard error codes

Native errors expose a code, phase, location and diagnostic message.
The runner compares the local error name with an expected code or wildcard,
including alternatives inside `any-of`. A wrong code fails the case.
`Unsupported` never satisfies an expected error, even with a wildcard.

| Code | Meaning |
| --- | --- |
| `XPST0003` | Syntax error |
| `XPST0008` | Unresolved variable or other static name |
| `XPST0017` | Unknown function or incorrect arity |
| `XPST0081` | Undeclared namespace prefix |
| `XPDY0002` | Required dynamic context is absent |
| `XPTY0004` | Type mismatch |
| `XPTY0117` | Implicit conversion of an untyped value to a namespace-sensitive type |
| `FOAR0001` | Division by zero |
| `FOAR0002` | Numeric overflow or underflow |
| `FORG0001` | Invalid lexical value for conversion |
| `FORG0006` | Invalid effective boolean value |
| `XPTY0019`, `XPTY0020` | Invalid path input or axis context |
| `FOCA0001`, `FOCA0002`, `FOCA0003` | Invalid or out-of-range numeric conversion |
| `FODT0001`, `FODT0002` | Calendar or duration overflow |
| `FONS0004` | Unbound prefix in a QName value |
| `XQST0039` | Duplicate parameter name |
| `XQST0070` | Reserved namespace URI in an expanded name |
| `FOTY0013`, `FOTY0014`, `FOTY0015` | Function item used in atomization, string conversion or deep equality |
| `FOER0000` | Explicit zero-argument `error()` |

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
| Native XQuery | Verify semantics shared with XPath |

Use the typed API to check item types, node identity and errors. Compare
indexed and scan-only reports against the catalog's expected results.

## 10. Implementation order

1. **Maintain the baseline.** Review new passes and investigate regressions
   on the pinned suites before accepting baseline changes.
2. **Improve correctness measurement.** Expand type and
   equality assertions, compound assertions, context documents, namespace
   bindings and external variables.
3. **Improve isolation.** Add isolated workers and per-case timeouts
   to the existing regression checks.
4. **Expand to 4.0.** Add version-aware function registration and grammar,
   maintain separate XPath and XQuery 4.0 baselines and track specification
   changes against pinned suite revisions.

## References

- [W3C QT3 test suite](https://github.com/w3c/qt3tests)
- [QT4CG QT4 test suite](https://github.com/qt4cg/qt4tests)
- [QT4CG specifications](https://qt4cg.org/)
- [W3C XPath 3.1](https://www.w3.org/TR/xpath-31/)
- [W3C XQuery 3.1](https://www.w3.org/TR/xquery-31/)
