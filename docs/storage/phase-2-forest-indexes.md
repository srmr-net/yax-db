# Phase 2 — Forest Indexes & Predicate Pushdown

**Status — planned (post-Phase 1).**
**Prerequisite:** [Phase 1 — Embedded Multi-Document Forest](phase-1-embedded-forest.md) (`SnapshotView`, immutable `.stand` files, MVCC `DocId`s, and compaction).

## 1. Objective & Scope

Make cross-document XPath, XQuery, and XSLT queries over `100,000`–`10,000,000+` documents run in milliseconds instead of linear scans, **without risking any conformance regressions** on QT3, QT4, or XSLT 3.0.

### Core architectural invariant: Zero-False-Negative Candidate Filtering
Forest indexes **never replace exact XPath/XQuery evaluation**—they act strictly as a sound candidate filter:
1. A query planner extracts a conservative `IndexQuery` from the AST (`collection()`, path steps, value equalities, typed range predicates, full-text clauses).
2. `SnapshotView::index_filter(&IndexQuery)` intersects per-stand postings bitmaps (`RoaringBitmap<u32>` / `RoaringTreemap`) across all stands + `MemStand`, returning only live `DocId`s that **may** match (zero false negatives; false positives allowed).
3. `yax-db`'s existing mmap `Node32` + per-document `NameIndex` evaluator runs exact XPath/XQuery/XSLT semantics on only those candidate documents.

This keeps the optimizer simple, guarantees 100% conformance on tricky edge cases (type promotion, EBV, NaN, timezones, collations, namespace boundaries), and makes indexed-vs-scan differential testing trivial.

---

## 2. Index Families

Every stand embeds its own immutable index section (`index_offset` reserved in the Phase 1 `.stand` header), and `MemStand` maintains lightweight in-memory equivalents for uncommitted/unflushed writes.

### 2.1 Universal Structural & Term Index (enabled by default)
Built automatically as each document is ingested into a stand:
- **Collection postings:** `collection_tag -> RoaringBitmap<LocalDocIdx>`
- **URI prefix index:** Sorted URI table / FST supporting fast `uri-collection('/orders/2026/')` range scans.
- **Name postings:** `(NodeKind, ExpandedName) -> RoaringBitmap<LocalDocIdx>` (elements and attributes by `{uri}local`).
- **Path-hash postings:** 64-bit hashes of normalized element/attribute parent-child paths (e.g. `hash(order / item / @sku)` and suffix hashes `hash(item / @sku)`), dramatically pruning documents that contain the right tag names in the wrong structural hierarchy.
- **Exact leaf value postings (optional/configurable length cap, e.g. ≤ 256 bytes):**
  - `AttrValue(QName, raw_string) -> RoaringBitmap<LocalDocIdx>`
  - `ElemText(QName, raw_string) -> RoaringBitmap<LocalDocIdx>` (for leaf elements with single text content)
  - Note: Also reserves a namespace for Phase 3 **RBAC permission postings** (`perm:read:<role_id> -> RoaringBitmap<LocalDocIdx>`).

### 2.2 Typed Range Indexes (opt-in per database schema/config)
Leverages `src/atomic` (`Atomic`, `Decimal`, `BigInt`, `temporal::Calendar`) and `src/query/collation.rs` (`Collation::key`):
- Declared via an `IndexSpec`:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct RangeIndexSpec {
      pub name: String,
      /// Element or attribute QName (or simple path `a/b/@c`).
      pub target: IndexTarget,
      /// Built-in XSD atomic type: "integer", "decimal", "double", "float",
      /// "dateTime", "date", "time", "string", "anyURI", "boolean".
      pub value_type: String,
      /// Collation URI (only for string/anyURI range indexes; default codepoint).
      pub collation: Option<String>,
  }
  ```
- **Order-preserving binary key encoding (`KeyBytes`):**
  - `xs:boolean`: `0u8` / `1u8`.
  - `xs:integer` / `BigInt`: sign-prefixed variable-length big-endian integer preserving exact mathematical ordering across `i64` and `BigInt` boundaries.
  - `xs:double` / `xs:float`: IEEE-754 total-order sortable `u64`/`u32` flip (negative numbers bit-inverted, positive sign bit flipped; NaN stored in a dedicated bucket).
  - `xs:decimal`: normalized `(sign, exponent, BCD/base-100 mantissa)` big-endian order-preserving bytes so `1.0 == 1.00`.
  - `xs:dateTime` / `xs:date` / `xs:time`: UTC-normalized timestamp seconds + fractional nanos; **values without an explicit timezone** are flagged in a separate "floating-tz" bucket so queries with non-UTC `implicit_timezone` union the boundary band (`±14h`) and never miss a match!
  - `xs:string`: raw UTF-8 bytes for codepoint collation, or ICU primary/secondary sort key (`Collation::key`) for UCA collations.
- **On-disk layout per Stand:** Sorted array of `(key_bytes, LocalDocIdx)` (with prefix-compressed blocks + sparse block index for `O(log B)` binary search) enabling:
  - Range scans (`<`, `<=`, `>`, `>=`, `between`)
  - Index-assisted `order by` (top-K streaming without loading all matching documents)
  - Fast lexicon / `distinct-values` and `min`/`max` estimation
  - Cross-document hash/merge joins (`for $o in collection('orders'), $c in collection('customers') where $o/@cust = $c/@id`).

### 2.3 Full-Text Index (optional feature / Phase 2b)
- Reuses `src/query/icu.rs` word segmentation (`icu::words`) for Unicode-aware tokenization.
- Stores `(term_folded, LocalDocIdx, field_id, token_position)` postings for phrase queries, proximity search, and BM25 scoring exposed via extension functions (`yax:search(...)`) and future XQuery Full Text support.

---

## 3. Stand Index Binary Format & Compaction Merge

Appended to each immutable `.stand` file starting at `header.index_offset` (before the trailing 32-byte SHA-256 footer):

| Section | Layout |
| --- | --- |
| **Index Header** (`32 bytes`) | Magic `b"YAXIDX\0\x01"`, `universal_offset: u64`, `range_count: u32`, `fulltext_offset: u64`, flags (`u32`) |
| **Universal Term Dictionary** | Sorted term keys (prefix-coded blocks) → `(postings_offset: u64, postings_len: u32, doc_freq: u32)` |
| **Universal Postings** | Serialized `RoaringBitmap` buffers (`roaring` crate portable format) over `0..stand.doc_count` |
| **Range Index Directory** | For each `RangeIndexSpec`: `spec_id: u32`, `min_key`, `max_key` (enables whole-stand skipping!), `block_index_offset`, `data_offset`, `floating_tz_bitmap_offset` |
| **Range Index Blocks** | Fixed-size (e.g. 4 KiB) sorted `(key_bytes, LocalDocIdx)` blocks + sparse fence keys |

### Live-version filtering across stands
Because a stand's bitmaps use `LocalDocIdx` (`0..doc_count`):
1. For a pinned `tx_id`, each stand computes (and caches per `tx_id` or stand epoch) a `live_mask: RoaringBitmap` of `LocalDocIdx` where `created_tx <= tx_id && deleted_tx > tx_id`.
2. Every stand-level `IndexQuery` result bitmap is intersected with `live_mask` before mapping `LocalDocIdx -> DocId`.
3. During **compaction**:
   - Dead `LocalDocIdx` entries (`deleted_tx < min_active_tx`) are dropped while remapping surviving docs to dense `0..merged_count`.
   - Universal postings bitmaps and sorted range blocks are k-way streamed directly into the merged stand without re-parsing XML documents!

---

## 4. `IndexQuery` Algebra & `SnapshotView` Extension

Extend `SnapshotView` with a single optional pushdown method (default implementation falls back to full scan, keeping minimal implementations simple):

```rust
#[derive(Debug, Clone)]
pub enum IndexQuery {
    All,
    None,
    Collection(String),
    UriPrefix(String),
    HasElement { uri: String, local: String },
    HasAttribute { uri: String, local: String },
    PathHash(u64),
    AttrEq { uri: String, local: String, value: String },
    ElemEq { uri: String, local: String, value: String },
    Range {
        spec_id: u32,
        lower: Bound<Vec<u8>>,
        upper: Bound<Vec<u8>>,
    },
    And(Vec<IndexQuery>),
    Or(Vec<IndexQuery>),
    /// Only safe for document-level properties (e.g. `Not(Collection(...))`).
    Not(Box<IndexQuery>),
}

pub enum Bound<T> {
    Unbounded,
    Included(T),
    Excluded(T),
}
```

### Soundness rules for negation & predicates
- **`And`:** Safe whenever both predicates apply to the same document (`collection('orders')[//status = 'open' and //total > 100]` → `And([Collection("orders"), ElemEq(status, "open"), Range(total > 100)])`).
- **`Or`:** Safe for disjunctive predicates (`@status = 'open' or @status = 'pending'`).
- **`Not`:** **Never** push down `not(//a = 'x')` or `//a != 'x'` as `Not(ElemEq(...))` because a document with both `<a>x</a>` and `<a>y</a>` satisfies `//a != 'x'` in XPath! Only push `Not` for whole-document metadata (like collections or permissions).
- **Untyped vs. typed comparisons:**
  - General comparison `=` on untyped documents compares strings/numerics dynamically; only push `AttrEq`/`ElemEq` when the comparison is codepoint string equality (or when a matching typed range index exists for the target type).
  - Numeric promotion: `10 = 10.0` — for numeric literals, push to a numeric **range index** (`xs:decimal`/`xs:double`), NOT raw string equality (`"10" != "10.0"`).
  - Timezone safety: when querying a temporal range index against a literal with or without timezone, widen the range query on the floating-tz bucket by `±14 hours` so the candidate set is always a superset of exact XPath semantics.

---

## 5. Query Planner & Predicate Pushdown

Add a lightweight static planning pass over compiled `parser::Expr` trees (`src/query/plan.rs`):

1. **Recognize multi-doc roots:**
   - `fn:collection($const_tag)` followed by path steps and predicates (`collection('orders')/order[@status = 'open']`).
   - FLWOR `for $d in collection('orders') where $d//total > 100 return ...`.
   - Top-level `fn:uri-collection($const_prefix)` loops.
2. **Extract `IndexQuery`:** Walk path steps and conjunctive `where`/predicate expressions to emit `HasElement`, `HasAttribute`, `PathHash`, `AttrEq`/`ElemEq`, and `Range` clauses when soundness rules hold.
3. **Stream candidate documents:** Replace full-collection iteration with `SnapshotView::index_filter(&plan.query)` streaming matching `Arc<Document>` handles lazily into the existing `src/query/lazy/` pipeline (preserving early termination for `subsequence(..., 1, 10)` and `[1]`!).
4. **Cross-document join rewrite (Phase 2b):** Detect equi-joins across two `collection()` `for` bindings where one side has an equality/range index, rewriting nested-loop evaluation into an index-probe join.
5. **Plan introspection:** Expose `Query::explain_index_plan(&self, db: &Database) -> String` (and CLI `--explain`) so users can inspect which indexes a query uses and why a predicate wasn't pushed down.

---

## 6. Online Index Configuration & Reindexing

- Index definitions (`Vec<RangeIndexSpec>`) are stored in the forest `MANIFEST` with an `index_epoch: u64` and a per-spec `ready_tx: Option<TxId>` watermark.
- Adding a new range index:
  1. Register spec in `MANIFEST` with `ready_tx = None` (not yet used by query planner, so reads never get false negatives).
  2. New flushes immediately populate the new index; a background reindexer builds index files for existing stands.
  3. Once all live stands contain the index, atomically set `ready_tx = Some(current_tx)` in `MANIFEST` — the planner immediately begins using it.
- Dropping an index removes it from `MANIFEST` immediately and reclaims bytes on the next compaction.

---

## 7. Implementation Plan & Module Structure

- `src/storage/index/mod.rs` — `IndexQuery`, `RangeIndexSpec`, `IndexTarget`.
- `src/storage/index/encode.rs` — Order-preserving `Atomic` key encodings (`BigInt`, `Decimal`, `Double`/`Float`, `Calendar`, `Collation::key`).
- `src/storage/index/universal.rs` — Per-stand universal term dictionary + `RoaringBitmap` postings reader/writer/merger.
- `src/storage/index/range.rs` — Per-stand sorted block range index reader/writer/merger + min/max stand pruning.
- `src/storage/index/fulltext.rs` — Optional ICU-tokenized full-text postings.
- `src/query/plan.rs` — Conservative AST-to-`IndexQuery` extractor + `explain_index_plan`.

---

## 8. Verification & Exit Criteria

- **Differential equivalence tests (most important gate!):** Mirror `tools/qt-runner/tests/baseline.rs`'s `indexed` vs `scan` parity check at the forest level — run a comprehensive corpus of XPath/XQuery/XSLT queries (including NaN, negative zero, `1 == 1.0`, mixed-timezone dates, UCA collations, multi-valued elements, namespaces, and deleted/updated docs) in both **indexed** and **`scan_only`** modes and assert 100% identical outputs.
- **Key-encoding property tests:** Quickcheck/proptest verifying `encode(a).cmp(&encode(b)) == schema_compare_ord(a, b)` across edge-case `BigInt`, `Decimal`, `f64`, `dateTime`, and ICU collation strings.
- **Online reindexing tests:** Add/drop range indexes while concurrent readers and writers run; verify zero false negatives before `ready_tx` and full index utilization after.
- **Benchmarks (`benches/forest_indexes.rs`):** Target `< 5 ms` selective `collection()` lookup across 100,000 documents (vs. linear scan baseline), demonstrating `>= 50x` speedup on selective equality and range queries.
