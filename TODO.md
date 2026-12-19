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
- [x] Select `quick-xml` for streaming import and `xee-xpath` for XPath evaluation.
- [x] Reject DTDs and custom entities. Limit nesting to 1,024 elements.
- [x] Import events into the table and finalize subtree sizes on close. Test mixed content, namespaces, malformed input, and multibyte text.
- [x] Build an Xee document from stored nodes and compare XPath results against the source XML. Preserve namespaces and document order.

## 2. Save and reopen a database

- [x] Specify a versioned little-endian file format for records, names, and blobs. Validate tags, ranges, and UTF-8 before exposing records.
- [x] Test reopening the milestone fixture, truncated files, and corrupt references.
- [x] Map immutable snapshots read-only and validate records without rebuilding the table.
- [x] Add CLI commands for import, query, and XML export. Test semantic round trips.

## 3. Measure and extend

- [ ] Benchmark import throughput, bytes per node, inline hit rate, and query latency on text-heavy and attribute-heavy XML.
- [ ] Compare name indexes with sequential scans and verify identical results.
- [ ] Extend path queries with descendants, attributes, and predicates.
- [ ] Design stable ID allocation, atomic updates, and recovery before enabling edits.
