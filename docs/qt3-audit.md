# QT3 coverage audit

At engine commit `a24d405a` and QT3 revision `201a6e466940cdfc727f4babfedcde5332b9f578`, **764 distinct tests** account for **1,320** skipped, unsupported or rejected results. The [case ledger](qt3-audit.csv) includes every affected test in both 3.1 profiles.

| Profile | SKIP | UNSUPPORTED | REJECTED | Total |
| --- | ---: | ---: | ---: | ---: |
| XPath | 584 | 15 | 4 | 603 |
| XQuery | 695 | 22 | 0 | 717 |

Both profiles flagged 556 tests. Another 47 were flagged only in XPath and 161 only in XQuery. Of those 208, the other profile reported `NA` for 207 and passed `K-XQueryComment-8` in XQuery. The single raw failure per profile, [format-date-011](qt-conformance.md), is outside this audit.

## Recommended order

1. **Correct environment setup.** Since the audit, [execute.rs](../tools/qt-runner/src/execute.rs) recognizes both `#UNDEFINED` and `UNDEFINED`. All 11 cases passed in both 3.1 profiles on QT3 and QT4 with indexed and scan execution. The ledger retains the original results. Defer parsing URI-only sources until requested so `fn-doc-28` can observe `FODC0002`. Keep context and variable sources eager where required.
2. **Text resources resolved.** The UTF-8-only probe passed 36 of 57 cases per profile. The runner now binds bytes with their declared encoding and defers decoding until access. All 57 cases passed in both 3.1 profiles on QT3 and QT4 with indexed and scan execution. The additional 21 cover 12 UTF-16 calls, four ISO-8859-1 calls, three illegal-character checks and two uses of malformed XML as text.
3. **Collection and static import gates reviewed.** The [runner](../tools/qt-runner/src/catalog.rs) recognizes nonempty, stable collections. This enabled 15 XPath and 19 XQuery passes per catalog. `collection-004` and `collection-008` remain excluded because they require unstable collections. XQuery also gained all 13 static import passes. For `XQST0093a`, a [library module](https://www.w3.org/TR/xquery-31/#id-module-declaration) may reuse its own prefix for the same target namespace. Linking now imports sibling exports without reimporting local declarations. Dynamic module loading remains a separate capability.
4. **Fix unconditional engine gaps.** All four XPath root comparisons now pass in QT3 and QT4. XPath treats `<` after a lone `/` as a comparison, while XQuery retains its constructor syntax rules. All 22 audited JSON cases now pass in XQuery and all 20 applicable cases pass in XPath. The [JSON parser](../src/query/functions/data/json.rs) invokes typed fallback functions for keys and values before duplicate selection. It ignores options outside the called function’s definition, including `spec` and non-XML uses of `validate`. Continue with numeric and lexer error codes. A generic unsupported error becomes a skip when the assertion requires a specific error. Include these skips in regression tests.
5. **Keep optional modes explicit.** Select consistent XML, XSD and Unicode versions. The four XSD 1.1 probe failures concern casts or castability to `gYear` and `gYearMonth`. Passing isolated examples cannot establish whole-version support. Keep DTD and network access restricted.

## Findings by primary blocker

Each test appears once. Profile columns show **probe passes / affected results**. A dash means no affected result. The probes changed runner behavior only. They do not change the tracked conformance scores.

| Ledger group | Tests | XPath | XQuery | Follow-up |
| --- | ---: | ---: | ---: | --- |
| Transform | 127 | 11/124 | 11/127 | Bind stylesheets and implement transform options for the requested XSLT versions. |
| Dynamic modules | 90 | 6/73 | 6/90 | Resolve module bindings and options. Reconcile 14 cases with both positive and negative feature declarations. |
| XSD 1.1 | 85 | 59/63 | 75/85 | Check year semantics and six remaining XQuery setup skips. |
| Static typing | 76 | 7/47 | 32/76 | Separate positive static analysis requirements from the negative dependency. |
| Text resources | 57 | 36/57 | 36/57 | Defer decoding and check the requested URI in the ledger. |
| XML 1.0 | 37 | 17/28 | 26/37 | Declare the supported edition and inspect residual errors before enabling. |
| XSD 1.0 | 37 | 2/19 | 16/37 | Separate legacy lexical and type rules from 1.1 expectations. |
| Namespace axis | 37 | 0/37 | — | Implement namespace nodes and serialization errors. Includes one ungated skip. |
| XML 1.1 | 33 | 0/15 | 1/33 | Gate character, name and serialization rules on actual version support. |
| DTD gate | 32 | 0/27 | 0/32 | All 32 hit disabled DTD processing after bypass. Test ID typing in isolation. |
| Collections | 21 | 17/17 | 21/21 | Verify sequence collection support and stability independently. |
| DTD source | 16 | 0/14 | 0/16 | Inspect the 16 additional DTD fixtures, including default namespaces and IDREFs. |
| JSON fallback | 15 | 0/13 | 0/15 | Invoke callbacks for keys and values and validate function signatures. |
| Static imports | 13 | — | 12/13 | Check namespace scope across cyclic module imports. |
| Base URI | 11 | 11/11 | 11/11 | Recognize the catalog sentinel for an absent URI. |
| Numbering | 7 | 1/7 | 1/7 | Advertise individual numbering sequences only after verifying output. |
| Numeric errors | 7 | 0/7 | 0/7 | Return a valid result or the permitted FOAR0002 or FOCA0006. |
| Normalization | 7 | 5/7 | 5/7 | Check NFD, NFKD and NFKC separately from FULLY-NORMALIZED. |
| Call depth | 5 | — | 0/5 | Resolved after the audit. Tail-call optimization enabled Axes089, numberformat121/122 and random generator 21/22 on both catalogs. |
| Compatibility | 5 | 0/5 | — | Keep XPath 1.0 compatibility mode separate from default evaluation. |
| Unicode version | 5 | 0/2 | 0/5 | Match character tables to the requested Unicode release. |
| JSON spec | 5 | 0/5 | 0/5 | Check treatment of the unrecognized RFC4627 option against the 3.1 assertions. |
| Materialization | 4 | 0/3 | 0/4 | Resolved after the audit. All four pass in XQuery and all three applicable cases pass in XPath on both catalogs. |
| XML editions | 4 | — | 2/4 | Distinguish fourth-edition exclusions from fifth-edition name rules. |
| Excluded | 4 | — | 2/4 | Keep negative typedData and serialization requirements excluded while enabled. |
| Root comparison | 4 | 0/4 | — | Parse the root slash before less-than in PathExpr-5p, 7p, 8p and 9p. |
| Negative years | 2 | 2/2 | 2/2 | Verify the supported year range before advertising it. |
| Language | 2 | 0/2 | 0/2 | Check fallback behavior for xib. |
| Calendar | 2 | 0/2 | 0/2 | Check fallback behavior for CB. |
| CLDR | 2 | 2/2 | 2/2 | Verify the numbering data used by format-integer. |
| JSON validate | 2 | 0/2 | 0/2 | Check option applicability to parse-json and json-doc. |
| HTTP | 2 | 1/2 | 1/2 | Use controlled fixtures and keep routine runs offline. |
| Decimal precision | 2 | 0/1 | 0/2 | Preserve distinct decimal map keys beyond current precision. |
| Lexer | 2 | 0/2 | 0/1 | Report XPST0003 for invalid tokens in the applicable language. |
| Directory | 1 | 0/1 | 0/1 | Define a sandboxed directory collection policy. |
| Default language | 1 | 0/1 | 0/1 | Provide a fr-CA default-language environment. |
| Invalid source | 1 | 0/1 | 0/1 | Surface the invalid XML name during doc() evaluation. |
| Module fixture | 1 | — | 0/1 | Verify the apparent filename typo in module-URIs-4 upstream. |

The [module-URIs-4 declaration](../tests/suites/qt3/prod/ModuleImport.xml#L124) names `module-urisi1-lib.xq`. The checkout contains `module-uris1-lib.xq`. Setup stops before the query can test namespace identity and the expected `XQST0059`. Treat this as a suspected fixture defect pending upstream confirmation.

## Evidence and reproduction

Run from the repository root with the pinned submodule initialized.

```sh
for language in xpath31 xquery31
do
    cargo run --release --locked -p qt-runner -- --suite qt3 \
        --language "$language" --report "target/qt3-$language.json"
done
```

Repeat with `--scan` and separate filenames. Both modes agreed case by case across all 31,821 entries per profile. Report source hashes matched the checkout and per-set counts matched the tracked baselines. Select the union of keys with the three audited statuses in either report. Use `set_file` relative to `tests/suites/qt3` and the case name after the slash to find the exact query and expected result. The ledger lists non-spec dependencies in set then case order. `!` marks a negative dependency. Assertion names and error codes summarize alternatives without preserving nesting.

The probe columns record a separate diagnostic run in a disposable runner copy. Restrict each profile to its own selected keys, bypass eligibility, retain assertion checking and include source parse errors in setup diagnostics. For the 68 base URI and text cases per profile, also recognize `#UNDEFINED` and resolve fixture bytes on demand with strict UTF-8 decoding and `FOUT1200` on invalid bytes. Blank probe statuses indicate an unselected profile. Diagnostic text escapes line breaks and NULs.

| Probe | PASS | FAIL | SKIP | UNSUPPORTED | REJECTED |
| --- | ---: | ---: | ---: | ---: | ---: |
| XPath | 177 | 248 | 88 | 51 | 39 |
| XQuery | 262 | 279 | 104 | 66 | 6 |

Some probes pass through expected errors or run under incompatible feature assumptions. Review the declared prerequisites before promoting any result. The stock runner reproduces the official columns only.
