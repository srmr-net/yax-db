# Phase 1 — Embedded Multi-Document Forest

**Status — planned (post-XSLT).**
**Prerequisite:** Existing `Node32` snapshot engine ([snapshot-format.md](../snapshot-format.md)), stable node IDs and batch rebuilds ([transaction-design.md](../transaction-design.md)), `src/atomic` leaf module, and native XPath/XQuery/XQUF/XSLT evaluators.

## 1. Objective & Scope

Deliver an embedded, multi-document XML database usable directly inside a Rust application (`Database::open("./data")`) with zero external daemon, zero network overhead, lock-free MVCC reads, and atomic multi-document XQUF commits.

This phase establishes the single-forest storage engine (**Forest v1**) and the narrow **`SnapshotView` / `WriteSet`** boundary between query evaluation and persistence so later phases (indexes, standalone server, Raft clustering) layer on without rewriting the evaluator or on-disk document representation.

### In scope
- `SnapshotView` and `WriteSet` traits decoupling `query`/`xslt` evaluation from storage.
- Single local **Forest** managing arbitrary numbers of XML documents by URI, plus multi-membership named collections.
- Append-only **WAL** with crash recovery and torn-write rejection.
- Immutable, mmap-able **Stand** files embedding existing v2 `YAXDB` document snapshots.
- External content-addressed blob storage for large documents (avoiding compaction amplification).
- MVCC snapshot reads pinned to a monotonic `tx_id: u64`.
- Atomic multi-document transactions (programmatic Rust API and multi-doc XQUF `insert`/`delete`/`replace`/`fn:put`).
- On-demand and optional background stand compaction + garbage collection.

### Explicitly deferred to later phases
- Forest-wide structural/value/range/full-text indexes and predicate pushdown (Phase 2).
- Multi-forest local partitioning, HTTP/RESTXQ server, compiled-module cache, and RBAC (Phase 3).
- Raft replication, sharding across nodes, and distributed 2PC (Phase 4).

---

## 2. Core Abstractions & Engine Boundary

The query, update, and XSLT engines must never touch filesystem paths, locks, or sockets directly. All multi-document reads flow through `SnapshotView`, and all mutations produce a `WriteSet`.

```rust
use std::sync::Arc;
use yax_db::{Document, NodeRef, SnapshotMetadata};

/// Dense document identifier unique within one forest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocId(pub u64);

/// Monotonic transaction identifier within a database or forest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TxId(pub u64);

/// Document metadata stored alongside each committed version.
#[derive(Debug, Clone)]
pub struct DocumentMeta {
    pub doc_id: DocId,
    pub uri: Arc<str>,
    pub created_tx: TxId,
    pub digest: [u8; 32],
    pub collections: Arc<[Arc<str>]>,
}

/// Read-only MVCC view pinned to a single transaction ID.
/// Implementations exist for:
/// - Phase 1: LocalForestSnapshot
/// - Phase 3: MultiForestSnapshot (with RBAC filter)
/// - Phase 4: ClusterSnapshot (scatter-gather)
pub trait SnapshotView: Send + Sync {
    fn tx_id(&self) -> TxId;
    fn doc(&self, uri: &str) -> Result<Option<Arc<Document>>, StorageError>;
    fn doc_by_id(&self, id: DocId) -> Result<Option<Arc<Document>>, StorageError>;
    fn doc_meta(&self, uri: &str) -> Result<Option<DocumentMeta>, StorageError>;
    fn uri_collection(&self, prefix: Option<&str>) -> Result<Vec<Arc<str>>, StorageError>;
    fn collection(&self, tag: &str) -> Result<Vec<DocId>, StorageError>;
}

/// Atomic set of document mutations produced by XQUF or direct Rust calls.
#[derive(Debug, Default)]
pub struct WriteSet {
    /// Expected base `tx_id` for optimistic conflict checking (None = blind upsert).
    pub base_tx: Option<TxId>,
    /// URIs read during planning that must not have changed since `base_tx`.
    pub read_uris: Vec<String>,
    /// New or replacement document versions (URI, payload, collections).
    pub puts: Vec<PutDoc>,
    /// URIs to delete (written as tombstones with `deleted_tx = commit_tx`).
    pub deletes: Vec<String>,
}

#[derive(Debug)]
pub struct PutDoc {
    pub uri: String,
    pub document: Document,
    pub collections: Option<Vec<String>>,
}
```

### Integrating `SnapshotView` with `DynamicContext`
- Replace ad-hoc multi-document wiring in `DynamicContext` (`document_resolver`, `collections`) with an optional `Arc<dyn SnapshotView>` backing store.
- Calling `fn:doc($uri)` twice in one query hits a per-evaluation `DocCache` (`HashMap<String, Arc<Document>>`) backed by the pinned `SnapshotView`:
  - Guarantees XDM node identity (`fn:doc($u) is fn:doc($u)`).
  - Guarantees snapshot stability across the entire query or XSLT transformation even while concurrent writes advance the forest's `tx_id`.
- `fn:collection($tag)` resolves tag membership via `SnapshotView::collection`, while `fn:uri-collection($prefix)` resolves URI prefix scans via `SnapshotView::uri_collection`.
- `Query::plan_updates` and `PendingUpdateList` emit a `WriteSet` containing all mutated documents (including `fn:put` outputs) and the `read_uris` touched during evaluation.

---

## 3. Document Identity, URIs, Collections & `NodeRef`

### URIs
- Every stored document has a normalized, non-empty UTF-8 URI (e.g. `/orders/2026/001.xml` or `urn:app:config`).
- URI is the logical primary key; updating a URI retires the previous `DocId` (`deleted_tx = commit_tx`) and allocates a fresh `DocId` (or keeps the same `DocId` per version pair `(DocId, created_tx)` — **recommended:** allocate a fresh monotonic `DocId` per version so every `(StandId, DocId)` is immutable and postings bitmaps in Phase 2 never alias two versions of the same URI!).
- Keep a persistent `LogicalDocId(u64)` (or reuse the document's `database_uuid` / `doc_uuid`) so `NodeRef` stays stable across updates to the same URI.

### Collections
- Collections are **multi-membership tags** (strings), not filesystem directories.
- A document may belong to `0..N` collections simultaneously; adding/removing a collection updates the document's version metadata without moving its URI.
- Hierarchical path queries (`uri-collection('/orders/2026/')`) use sorted URI prefix lookup in the manifest/stand directory rather than requiring directory nodes.

### Generalized `NodeRef`
- Today: `NodeRef { database_uuid: Uuid, node_id: u64 }` identifies one node in a single-document database.
- Multi-document extension:
  - Option A (zero breaking change to `Document`): Each logical document retains its own `Uuid` in `SnapshotMetadata.database_uuid`, and the forest manifest maps `document_uuid -> current_uri / current_doc_id`. `NodeRef { database_uuid, node_id }` continues to work unchanged for both standalone `.yax` files and forest-managed documents!
  - Option B (explicit): Add `ForestNodeRef { forest_uuid, logical_doc_id, node_id }` if UUID lookup overhead is undesirable.
  - **Recommended:** Option A first — zero breaking changes to `NodeRef`, `SnapshotMetadata`, or the v2 `YAXDB` snapshot header, while maintaining an in-memory `HashMap<Uuid, DocId>` index in the forest catalog.

---

## 4. On-Disk Forest Layout

A forest lives in one directory (e.g. `./data/forest-0/`). All integers in binary files are unsigned and little-endian; all byte ranges are half-open.

```text
data/
  LOCK                       # advisory exclusive writer lock inode (same pattern as managed.rs)
  MANIFEST                   # current durable forest state (atomically replaced via temp + fsync + rename)
  wal/
    0000000000000001.wal     # append-only write-ahead log segments
    0000000000000002.wal
  stands/
    0000000000000001.stand   # immutable, mmap-able document stand files
    0000000000000002.stand
  blobs/
    <sha256-hex>.yax         # large external immutable v2 snapshots (>= large_doc_threshold)
```

### 4.1 `MANIFEST` format
Atomically written using the existing `write_atomic` protocol (temp file → `fsync` → atomic rename → directory `fsync`):
- Magic `b"YAXMAN\0\x01"` (bytes `0..8`), `forest_uuid` (bytes `8..24`), `committed_tx: u64` (bytes `24..32`), `next_doc_id: u64` (bytes `32..40`), `active_wal_segment: u64` (bytes `40..48`), `flushed_tx: u64` (bytes `48..56`).
- List of live stands: `(stand_id: u64, min_tx: u64, max_tx: u64, file_len: u64, sha256: [u8; 32])`.
- List of live external blobs referenced by stands (or derived from stand headers for GC).
- Trailing 32-byte SHA-256 over all preceding bytes.

### 4.2 WAL segment format (`wal/<seq>.wal`)
Each committed transaction appends one self-contained **Commit Frame**:

| Bytes | Field |
| --- | --- |
| `0..4` | Frame magic `b"YAXW"` |
| `4..8` | Frame version (`u16 = 1`) + flags (`u16`) |
| `8..16` | `tx_id: u64` (strictly monotonic) |
| `16..24` | `payload_len: u64` |
| `24..24+N` | Encoded `WalBatch`: list of `Put(doc_id, uri, collections, inline_or_blob_ref)` and `Delete(uri, retired_doc_id)` |
| `24+N..56+N` | SHA-256 digest over bytes `0..24+N` |

- **Durability:** Writer calls `write_all` + `fdatasync` on the WAL file before returning `Ok(tx_id)` to the caller.
- **Large documents in WAL:** Documents exceeding `large_doc_threshold` (default 2 MiB) are written first to `blobs/<sha256>.yax` (content-addressed, `fsync`'d) and referenced by `(sha256, byte_len)` inside the WAL frame so the WAL stays compact.
- **Crash recovery:** On `Database::open`:
  1. Read & verify `MANIFEST` (giving `flushed_tx` and active stands).
  2. Scan WAL segments from `active_wal_segment` onward.
  3. Validate each frame's magic, `tx_id == prev_tx + 1`, and SHA-256 digest.
  4. Stop at the first incomplete/corrupt trailing frame (truncate to the last valid frame boundary — torn uncommitted writes are cleanly discarded).
  5. Replay committed frames with `tx_id > flushed_tx` into the in-memory `MemStand`.

### 4.3 Immutable Stand format (`stands/<id>.stand`)
When the in-memory `MemStand` exceeds `flush_threshold` (e.g. 16–64 MiB or N transactions), it flushes to a new immutable `.stand` file:

| Section | Layout |
| --- | --- |
| **Header** (`0..64`) | Magic `b"YAXSTD\0\x01"`, `stand_id: u64`, `min_tx: u64`, `max_tx: u64`, `doc_count: u32`, `entry_table_offset: u64`, `index_offset: u64` (`0` in Phase 1; populated in Phase 2), reserved zero bytes |
| **Payload region** (`64..entry_table_offset`) | Concatenated raw v2 `YAXDB` snapshot byte slices, each aligned to 64 bytes so `mmap` readers borrow `Node32` slices directly with zero copy! |
| **Directory table** (`entry_table_offset..index_offset`) | Sorted by `(uri, created_tx DESC)` for binary search: `doc_id: u64`, `created_tx: u64`, `deleted_tx: u64` (`u64::MAX` if live), `storage_kind: u8` (`0 = inline payload`, `1 = external blob`, `2 = tombstone`), `payload_offset: u64`, `payload_len: u64`, `digest: [u8; 32]`, `uri` (u32 len + UTF-8), `collections` (u32 count + len-prefixed UTF-8) |
| **Footer** (last 32 bytes) | SHA-256 digest over all preceding bytes |

- **Zero-copy reuse of existing `Document`:** Because each inline payload in a stand is a verbatim v2 `YAXDB` snapshot aligned to 64 bytes, opening a document from an mmap'd stand slices `&mmap[offset..offset + len]` and runs the exact existing `Parsed::read` / `NodeTable::mapped` validation path!

---

## 5. Concurrency, MVCC & Transaction Lifecycle

### Read transactions (`Database::snapshot() -> ReadTransaction`)
1. Atomically acquire current `committed_tx` and register `tx_id` in the active reader registry (`ActiveReaders` — lock-free or sharded counter/BTreeMap).
2. Capture `Arc<ForestState>` (immutable list of live `Arc<Stand>` handles + current `Arc<MemStand>`).
3. Lookup `uri`: search `MemStand` first, then stands from newest to oldest, selecting the latest entry with `created_tx <= tx_id` and `deleted_tx > tx_id`.
4. Drop `ReadTransaction` → unregister `tx_id`, advancing `min_active_tx` for compaction GC.

### Write transactions (`Database::commit(write_set: WriteSet) -> Result<TxId, CommitError>`)
1. **Prepare outside lock:** Parse/validate XML, evaluate XQUF `PendingUpdateList::apply()` candidates, serialize v2 `YAXDB` bytes, write any large blobs to `blobs/`.
2. **Acquire writer lock** (in-process `Mutex` + advisory OS lock on `LOCK` for multi-process safety).
3. **Optimistic conflict check:** If `base_tx` is set, verify no URI in `read_uris`, `puts`, or `deletes` has a version with `created_tx > base_tx` (or `deleted_tx > base_tx`). On conflict, return `CommitError::Conflict` without touching the WAL.
4. **Assign IDs & persist:** Assign `commit_tx = committed_tx + 1` and consecutive `DocId`s. Append WAL commit frame and `fdatasync`.
5. **Publish in memory:** Apply entries to `MemStand`, atomically bump `committed_tx`, release writer lock.
6. **Uncertain durability:** If `fdatasync` fails after write, surface `OutcomeUnknown` (matching `src/storage/snapshot/managed.rs`) so callers inspect the live `tx_id`/digest before retrying.

---

## 6. Compaction & Garbage Collection

- **Trigger:** Host-driven (`db.compact()`) or optional background worker when stand count exceeds a threshold (e.g. > 8 stands, or tiered size-ratio LSM policy).
- **Merge algorithm:**
  1. Snapshot `min_active_tx = active_readers.min_tx().unwrap_or(committed_tx + 1)`.
  2. Pick a set of adjacent stands to merge (always preserving order; full compaction merges all stands).
  3. K-way merge directory entries sorted by `(uri, created_tx DESC)`:
     - Drop any version where `deleted_tx < min_active_tx`.
     - Drop tombstones when merging into the oldest (bottom-most) stand and `deleted_tx < min_active_tx`.
     - Copy surviving inline payloads sequentially into the new `.stand` file; keep external blob references intact.
  4. `fsync` new `.stand` file, atomically write new `MANIFEST` swapping old stand IDs for the merged stand ID.
  5. Delete unreferenced old `.stand` files, obsolete WAL segments with `max_tx <= flushed_tx`, and unreferenced `blobs/<sha256>.yax` files (safe once no active `Arc<Stand>` holds them).

---

## 7. Implementation Plan & Module Structure

Proposed crate layout inside `src/`:
- `src/storage/view.rs` — `SnapshotView`, `WriteSet`, `PutDoc`, `DocId`, `TxId`, `DocumentMeta`.
- `src/storage/forest/mod.rs` — `Database` / `Forest`, `ReadTransaction`, `ActiveReaders`, concurrency & commit coordinator.
- `src/storage/forest/manifest.rs` — `MANIFEST` binary codec + atomic publication.
- `src/storage/forest/wal.rs` — WAL segment writer, framing, SHA-256 verification, and crash-recovery replay.
- `src/storage/forest/stand.rs` — `MemStand`, immutable `.stand` writer/mmap reader, binary-search URI lookup, large-blob store.
- `src/storage/forest/compact.rs` — Tiered stand merge and dead-version/blob GC.
- `src/query/dynamic_context.rs` & `src/query/update/` — Wire `Arc<dyn SnapshotView>` into `DynamicContext` and `PendingUpdateList::into_write_set()`.

Keep every module under the 500-line `rustqual` SRP limit and preserve `#![deny(unsafe_code)]` (confining `mmap` solely to the existing audited `NodeTable::mapped` / stand slice helper).

---

## 8. Verification & Exit Criteria

- **Unit & property tests:**
  - 500-step randomized model test interleaving `put`, `delete`, collection updates, flushes, compactions, and `Database::open` restarts against an in-memory reference map.
  - Torn-WAL recovery tests: truncate every byte offset of a commit frame and verify recovery always lands cleanly on `tx_id - 1` or `tx_id`, never corrupts state.
  - MVCC isolation tests: pin a `ReadTransaction` at `tx_id = 1`, run 20 commits + full compaction, verify the pinned reader still sees exact `tx_id = 1` documents and node identity, then drop reader and verify subsequent compaction reclaims old stands and blobs.
  - Large-document blob tests: store/update/delete documents above `large_doc_threshold` and verify external blob ref-counting and GC.
  - Multi-document XQUF + XSLT tests: `fn:doc()`, `fn:collection()`, `fn:uri-collection()`, cross-doc `insert`/`replace`/`fn:put` atomic commit, conflict detection on concurrent writers.
- **Conformance:** Full QT3/QT4/XSLT baseline suites pass with 0 regressions.
- **Benchmarks:** Add `benches/forest.rs` measuring batch ingest throughput (10k docs), point `doc(uri)` latency from mmap'd stands, `collection()` scan speed, and compaction time.
