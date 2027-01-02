# YAX-DB roadmap

## 1. Import and query one XML document in memory

First milestone: import `<books><book id="7">Rust</book></books>` and
return `Rust` for `/books/book/text()` in an integration test.

- [x] Enforce the 32-byte record size at compile time.
- [x] Encode inline values and external spans for text, attributes, and comments.
- [x] Add document, element, and processing instruction records. Define root distance, subtree size, attribute ordering, and overflow handling.
- [x] Build a preorder node table with checked parent, child, and sibling traversal. Test empty elements and nested siblings.
- [x] Intern names by namespace URI and local name. Preserve prefixes for serialization.
- [x] Store values over 15 bytes in a byte buffer. Check offsets and lengths on every read.
- [x] Use `quick-xml` for streaming import and the native engine for XPath evaluation.
- [x] Reject DTDs and custom entities. Limit nesting to 1,024 elements.
- [x] Import events into the table and finalize subtree sizes on close. Test mixed content, namespaces, malformed input, and multibyte text.
- [x] Check XPath results against expected values from the source XML. Preserve namespaces and document order.

### Improve XML character encoding support

- [x] Detect byte order marks and XML encoding declarations. Stream UTF-16LE, UTF-16BE and ISO-8859-1 input into UTF-8 storage.
- [x] Reject malformed input and conflicting encoding declarations. Test non-ASCII round trips with the existing serializer and distinguish ISO-8859-1 from Windows-1252.
- [x] Route QT fixtures through the encoding-aware importer and remove the runner’s separate Latin-1 decoder.

## 2. Save and reopen a database

- [x] Specify a versioned little-endian file format for records, names, and blobs. Validate tags, ranges, and UTF-8 before exposing records.
- [x] Test reopening the milestone fixture, truncated files, and corrupt references.
- [x] Map immutable snapshots read-only and validate records without rebuilding the table.
- [x] Add CLI commands for import, query, and XML export. Test semantic round trips.

## 3. Measure and extend

- [x] Benchmark import throughput, bytes per node, inline hit rate, and query latency on text-heavy and attribute-heavy XML.
- [x] Compare name indexes with sequential scans and verify identical results.
- [x] Extend path queries with descendants, attributes, and predicates.
- [x] Index exact attribute values lazily for reusable XPath sessions.
- [x] Design [stable IDs, atomic updates, and recovery](docs/transaction-design.md).

## 4. Prepare writable snapshots

- [x] Add snapshot integrity checks and stable ID resolution.
- [x] Implement [private batch validation and snapshot rebuilding](docs/transaction-design.md#private-batch-preparation) with stable IDs.
- [x] Add shared reader locks, exclusive writer locks, conflict checks, and durable replacement.
- [x] Test process death during creation and replacement and clean up abandoned candidates.
- [x] Exercise automated recovery gates on Btrfs, including both readers, model-based edits, writer races and I/O failures.
- [x] Expose experimental Rust batch commits with typed errors.
- [x] Add CLI edit commands using stable references and explicit base generations.

## 5. Build a shared native XPath 3.1 and XQuery 3.1 engine

Follow the [query engine design](docs/query-engine.md). Compare indexed and scan-only execution.

### Shared foundations

- [x] Define initial XDM sequences, atomic types, stored and constructed node identity, and typed results. Preserve the string query API.
- [x] Build a shared lexer, expression parser and AST with language-specific entry points and source diagnostics.
- [x] Implement namespace and dynamic contexts, variable bindings, focus, atomization and basic conversions.
- [x] Add expected-result tests and a [QT3 test-set adapter](docs/query-engine.md#verification) with skip reporting.
- [x] Track [XPath and XQuery 3.1 baselines](docs/qt-conformance.md#2-run-and-compare) for QT3 and QT4 and check indexed and scan-only results in CI.
- [x] Implement structured native XPath errors, XML Schema constructor functions and QT error-code matching.
- [x] Implement native calendar and duration arithmetic and comparisons.
- [x] Evaluate QT XPath `assert` expressions against typed `$result` values, including maps and arrays.
- [x] Compare inline and file-backed QT XML result assertions structurally.
- [x] Bind QT environment parameters and check XPath equality expressions and QName permutations.
- [x] Check serialized strings, regular expressions and serialization errors in the QT runner.
- [x] Compile [XML Schema declarations](docs/xml-schema.md), resolve built-in and user-defined types and annotate stored nodes without changing record size.
- [x] Validate instance values, facets, content models and attribute uses against registered schemas.
- [x] Expose validated types and values through XPath atomization and schema tests.
- [x] Implement XQuery `import schema` and `validate` with explicit schema resolution.
- [x] Support schema-dependent QT environments for the implemented XSD subset.
- [x] Implement [update type propagation](docs/xml-schema.md#xquery-update-revalidation) for validated sources.
- [x] Preserve types during schema-aware construction and support user-defined casts and constructors.
- [x] Support XSD model and attribute groups, complex and simple content restrictions and namespace wildcards.
- [x] Check derivations for supported XSD components and enforce key, keyref and unique constraints.
- [x] Persist validated types and atomic values in owned and mapped snapshots.
- [x] Check unique particle attribution across groups, extensions and substitution members.
- [x] Link XSD imports and includes through host-controlled schema resolution.
- [x] Support XSD component redefinition with `xs:redefine`.
- [ ] Add isolated workers and per-case timeouts to the QT runner.

### Native XPath

- [x] Share name and attribute value indexes across specialized plans and typed evaluation. Compare indexed results with scans.
- [x] Implement twelve non-namespace axes, node tests, wildcards, namespaces and predicates. Test ordering and duplicate removal.
- [x] Add arithmetic, boolean, comparison, string concatenation, range, node set and simple map operators.
- [x] Support arbitrary-precision integers in XPath and XQuery, including casts, arithmetic, ranges and map keys.
- [x] Stream large ranges into folds without materializing every item.
- [x] Expand numeric, aggregate, string, sequence and cardinality functions.
- [x] Add conditional expressions with lazy branch evaluation.
- [x] Implement [type operators](docs/query-engine.md#type-operators) and sequence type matching.
- [x] Implement XPath regex functions, navigable analysis results and quantified expressions.
- [x] Resolve QT4 regex cases `fn-matches-70` and `fn-matches-72` ([details](docs/qt-conformance.md#current-state)).
- [x] Support [locale-sensitive collations](docs/query-engine.md#locale-sensitive-collations) and static defaults.
- [x] Extend core functions with distinct values and deep equality.
- [x] Support named function items, dynamic calls, `function-name()` and `function-arity()`.
- [x] Add inline functions with lexical closures and partial function application.
- [x] Implement typed function tests and function coercion.
- [x] Implement `function-lookup()`, `for-each()`, `filter()`, `fold-left()`, `fold-right()` and `for-each-pair()`.
- [x] Cover the [catalog lookup signatures](docs/qt-conformance.md#current-state) in the native fn, math, map and array libraries.
- [x] Support typed map and array subtyping, simple `for … return` bindings and integer-key map merges.
- [x] Handle lone JSON surrogates, preserve numeric spelling in XML and support bounded entities in `parse-xml`.
- [x] Implement `xml-to-json()` for stored and constructed nodes, including indentation, escape validation and duplicate keys.
- [x] Apply JSON duplicate-key policies in `parse-json`, `json-doc` and `json-to-xml`.
- [x] Add serialization parameters and XML, HTML, XHTML, JSON, text and adaptive output.
- [x] Share serialization between `fn:serialize()` and XQuery `declare option output:*` declarations.
- [x] Extend numeric and Gregorian date/time pictures and generate ICU locale sort keys.
- [x] Preserve namespace declarations and resolve resource URIs and inherited XML bases.
- [x] Support [named and default decimal formats](docs/query-engine.md#decimal-formats) in queries and QT environments.
- [ ] Add remaining HTML rules and nonstandard JSON syntax extensions.
- [x] Support postfix and unary [lookup operators](docs/query-engine.md#map-and-array-lookup) for maps and arrays.

### XQuery

- [x] Resolve forward global references, external defaults and typed quantified bindings.
- [x] Accept named function references and map and array constructors in path steps.
- [x] Parse version and encoding declarations and namespace-qualified extension options.

- [x] Support interpolated string constructors, extension expressions and pragma fallback bodies.
- [x] Validate annotations on functions, variables and function tests, including visibility rules.
- [x] Support ordering expressions and ordering, construction and context item declarations.

- [x] Implement `switch`, `typeswitch` and `try/catch` with scoped error variables.
- [x] Support direct XML constructors with enclosed expressions.
- [x] Add computed element, attribute, document, text, comment and processing instruction constructors and run their QT3 sets.
- [x] Represent namespace nodes in XDM and implement computed namespace constructors.
- [x] Implement `declare copy-namespaces` preservation and inheritance modes.
- [x] Chain XQuery `let` and `for` clauses with lexical scope and lazy evaluation.
- [x] Filter FLWOR tuples with `where` and support stable, multi-key `order by`.
- [x] Support positional `for` variables, per-item type checks and `allowing empty`.
- [x] Implement FLWOR `group by` and grouped variable bindings.
- [x] Add `count`, tumbling windows and sliding windows with typed bindings and boundary variables.
- [x] Expose the supported subset through Rust and the CLI. Test XML construction from stored documents.
- [x] Add typed user-defined functions, arity overloading, recursion and named references.
- [x] Link XQuery library modules, imports, public and private exports and recursive dependencies.
- [ ] Extend aggregation support.
- [x] Classify typed update expressions and plan snapshot-bound pending updates with conflict checks.
- [x] Parse and plan insert, delete, rename, replace and replace-value expressions.
- [x] Evaluate copy-modify-return expressions on private XDM trees.
- [x] Link and evaluate named `declare %updating function` and legacy `declare updating function` calls.
- [x] Support updating inline functions, function tests and dynamic updating invocation.
- [x] Apply ordered pending updates, validate final trees, fix namespaces and assign stable IDs.
- [x] Publish XQuery updates through the atomic writer with generation checks and crash recovery.
- [x] Establish a [QT4 XQuery Update baseline](docs/qt-conformance.md#xquery-update-30) and compare indexed and scan-only execution.
- [x] Implement `transform with` and verify the `upd-TransformWith` set.
- [x] Apply source-free updates to constructed trees and run the corresponding QT4 cases.
- [x] Support multiple mutable documents in the update runner.
- [x] Stage `fn:put()` outputs with URI conflict checks, serialization parameters and host-controlled publication.
- [x] Support skip revalidation, updating transform returns and mixed private and stored targets in memory.
- [ ] Resolve the six whitespace differences in the QT4 namespace propagation fixtures with the catalog maintainers.
- [x] Implement strict and lax update revalidation.
- [ ] Evaluate optional static typing support for XQuery Update.

### Native XSLT 3.0 and future 4.0 support

See the [native XSLT design](docs/xslt-design.md) for architecture and acceptance criteria.

- [ ] Share XPath evaluation, XDM types, XML construction and serialization with XQuery.
- [x] Pin the W3C XSLT 3.0 suite and record the [runner inventory baseline](docs/xslt-conformance.md).
- [x] Connect the native stylesheet compiler to the runner and record a separate [execution baseline](docs/xslt-conformance.md#run-the-native-compiler).
- [x] Compile XSLT 2.0 and 3.0 stylesheets under the 3.0 processor with core patterns, template priorities, modes, `xsl:apply-templates` and `xsl:value-of`.
- [x] Link [stylesheet modules](docs/xslt-design.md#stylesheet-modules-and-import-precedence) with include expansion, import precedence, `xsl:apply-imports` and `xsl:next-match`.
- [x] Implement [node copying and dynamic XML construction](docs/xslt-design.md#copying-and-xml-construction), including namespace fixup and copy modes.
- [x] Add [attribute sets and namespace aliases](docs/xslt-design.md#attribute-sets-and-namespace-aliases) and [schema-aware construction](docs/xslt-design.md#schema-aware-construction).
- [x] Add typed and schema declaration patterns, mixed-content restrictions and import precedence for sets, aliases and schemas.
- [ ] Extend pattern grammar, support schema discovery without a location and investigate remaining imported attribute-set mismatches.
- [ ] Run compiled stylesheets directly against stored and memory-mapped documents through `fn:transform()`. Compare indexed and scan-only results.
- [x] Add [variables and parameters](docs/xslt-design.md#variables-and-parameters), including template arguments, tunnel parameters and atomic static values.
- [x] Implement [conditional inclusion and shadow attributes](docs/xslt-design.md#conditional-inclusion-and-shadow-attributes) across stylesheet modules.
- [ ] Extend static bindings to non-atomic values.
- [x] Compile [`xsl:output`](docs/xslt-design.md#principal-output), character maps and named definitions. Deliver principal sequences, strings and encoded bytes.
- [x] Implement [control flow and iteration](docs/xslt-design.md#control-flow-and-iteration) with `xsl:if`, `xsl:choose` and `xsl:for-each`.
- [x] Add [sorting and grouping](docs/xslt-design.md#sorting-and-grouping) with group-aware XPath expressions.
- [x] Stream eligible XPath loops and [XML child records](docs/xslt-design.md#streaming-xml-input), including adjacent groups. Compare peak input memory.
- [x] Stream eligible template dispatch, iteration, host-bound `xsl:source-document` and incremental XML result delivery.
- [x] Track a separate [streaming regression baseline](docs/xslt-conformance.md#streaming-regression-baseline) with reader and expected-error checks in CI.
- [x] Add opt-in static streamability checks, event reductions, aggregate forks, snapshots and a strict streaming catalog profile.
- [x] Classify [XPath streamability](docs/xslt-design.md#xpath-classification) for paths, filters, bindings, operators, maps, arrays and typed stylesheet calls.
- [x] Add [incremental XPath plans](docs/xslt-design.md#incremental-xpath-plans) for comparisons, aggregate wrappers, windows and fixed sequence members.
- [x] Stream [deep-equal()](docs/xslt-design.md#streamed-deep-equality) with one source-dependent argument and shared XPath equality rules.
- [x] Extend [streamed grouping](docs/xslt-design.md#streamed-grouping) to filtered patterns, nested grouping, group sorting and group counts.
- [x] Stream eligible grouping, dynamic XML wrappers, attribute sets and nested XPath set operations.
- [x] Stream nested sequence windows with dynamic bounds, positional filters and simple maps.
- [x] Stream either sequence operand of `insert-before()` with a dynamic position.
- [x] Extend streaming conditions to filtered node tests, aggregate comparisons, simple maps, loops and template dispatch.
- [x] Add [conditional execution](docs/xslt-design.md#conditional-execution) for streaming `xsl:if`, `xsl:choose` and XPath `if`.
- [x] Stream [square and curly array constructors](docs/xslt-design.md#array-constructors), lookup, flattening and size.
- [x] Stream [descendant selections](docs/xslt-design.md#descendant-selections) and eligible crawling projections over nested elements.
- [x] Stream [conditional content construction](docs/xslt-design.md#conditional-content-construction) with `xsl:on-empty`, `xsl:on-non-empty` and `xsl:where-populated`.
- [x] Stream [dynamic XML construction](docs/xslt-design.md#dynamic-xml-construction) with computed names, namespaces and cross-record attribute values.
- [x] Extend [streamed set operations](docs/xslt-design.md#streamed-set-operations) to nested mixed operands, positional filters, maps and ancestor projections.
- [ ] Extend reader plans to positional descendant predicates and multiple consuming branches. Complete XSLT instruction analysis, general event-driven dispatch and fork buffering before enabling streaming by default.
- [x] Implement [stylesheet functions](docs/xslt-design.md#stylesheet-functions), typed calls, recursion, references, lookup, caching and import precedence.
- [ ] Optimize tail calls and extend streamability checks for stylesheet functions.
- [x] Implement [`xsl:key` and `key()`](docs/xslt-design.md#keys-and-document-lookup), including composite keys, subtree selection and pattern matching.
- [ ] Support `document()` and stylesheet data elements for cross-document key lookups.
- [x] Implement [source whitespace rules](docs/xslt-design.md#source-whitespace) with `xsl:strip-space`, `xsl:preserve-space`, `xml:space` and schema-aware stripping.
- [x] Support [`xsl:decimal-format`](docs/xslt-design.md#decimal-formats) with named and default formats, import precedence and symbol validation.
- [x] Implement [`xsl:number`](docs/xslt-design.md#numbering) with all three levels, explicit values, patterns and formatting.
- [x] Collect [secondary result documents](docs/xslt-design.md#secondary-results) with per-output serialization, URI resolution and duplicate destination checks.
- [x] Implement [`xsl:message` and `xsl:assert`](docs/xslt-design.md#messages-and-assertions), per-run diagnostics and native catalog assertions.
- [x] Implement [map constructors](docs/xslt-design.md#map-constructors) with `xsl:map` and `xsl:map-entry`.
- [x] Implement [dynamic XPath evaluation](docs/xslt-design.md#dynamic-xpath-evaluation) with isolated parameters, public functions and a per-run fallback policy.
- [x] Implement [`xsl:try` and `xsl:catch`](docs/xslt-design.md#error-handling) with source locations, error values, global error propagation and both rollback settings.
- [ ] Track external document reads and reject conflicting result destinations with `XTDE1500`.
- [x] Implement [conditional output](docs/xslt-design.md#conditional-output) with `xsl:on-empty`, `xsl:on-non-empty` and `xsl:where-populated`.
- [x] Implement [stateful iteration](docs/xslt-design.md#stateful-iteration) with `xsl:iterate`, `xsl:next-iteration`, `xsl:break` and `xsl:on-completion`.
- [x] Implement [string analysis](docs/xslt-design.md#analyzing-strings) with `xsl:analyze-string`, both substring branches and `regex-group()`.
- [x] Implement [merging](docs/xslt-design.md#merging) with `xsl:merge`, `current-merge-group()` and `current-merge-key()`.
- [x] Implement [accumulators](docs/xslt-design.md#accumulators) with typed rules, before and after lookups, source applicability and cycle detection.
- [x] Link [XSLT packages](docs/xslt-design.md#packages-and-component-visibility) with version selection, component visibility, overrides and catalog fixtures.
- [ ] Complete package-local output, whitespace and accumulator handling, template signature checks and package-relative resource resolution.
- [x] Carry scalar accumulators between records and merge presorted URI readers incrementally.
- [ ] Expand streaming to general accumulator patterns, merge-source accumulators and additional serialization methods.
- [ ] Introduce XSLT 4.0 features behind version checks and track conformance separately from 3.0.

### Optimize and verify native execution

- [ ] Add logical and physical plans, predicate pushdown and index selection. Compare optimized results with scans.
- [x] Add [lazy sequences](docs/query-engine.md#lazy-sequences) and a pull iterator for typed results.
- [x] Extend streaming to non-range bindings and dynamic function arguments.
- [x] Stream aggregates and general comparisons over computed sequences.
- [x] Avoid caching provably single-use bindings and [benchmark throughput and peak memory](docs/benchmarks.md#streaming-query-execution).
- [ ] Introduce compiled plan caching. Add CLI commands to explain plans and profile execution.
- [ ] Benchmark cold and reused queries, allocations and peak memory across workloads.
- [x] Report native errors directly in the XPath string API and CLI.
- [x] Replace `Document::xpath()` with an owned native snapshot. Use native evaluation throughout tests and benchmarks.
- [ ] Verify conformance, correctness, performance and API compatibility against the [native engine quality gates](docs/query-engine.md#native-engine-quality-gates).

## 6. Longer-term milestones

- [ ] Support multiple documents per database.
- [ ] Apply incremental updates without rebuilding the entire snapshot.
- [ ] Add full-text indexing and search.
- [ ] Design a client/server protocol with concurrent sessions.

## Deferred verification

- [ ] Verify [power-loss recovery](docs/transaction-design.md#release-gates) on isolated hardware before declaring edits production-ready.
