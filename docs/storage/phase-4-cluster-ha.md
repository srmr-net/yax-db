# Phase 4 — High-Availability Cluster & Horizontal Scale

**Status — planned (post-Phase 3).**
**Prerequisite:** [Phase 1 — Embedded Multi-Document Forest](phase-1-embedded-forest.md), [Phase 2 — Forest Indexes & Predicate Pushdown](phase-2-forest-indexes.md), and [Phase 3 — Standalone Application Server](phase-3-standalone-server.md).

## 1. Objective & Scope

Scale `yax-db` from a single server to a fault-tolerant, horizontally scalable cluster (the MarkLogic cluster use case): automatic failover with zero committed data loss (RPO = 0), horizontal read/write scaling across nodes, distributed scatter-gather XPath/XQuery/XSLT execution, fault-tolerant cross-shard transactions, and optional object-storage tiering for cold stands.

Because Phases 1–3 already structured storage around **self-contained Forests (WAL + immutable SHA-256 stands)** and **narrow `SnapshotView` / `WriteSet` traits**, clustering upgrades *how* WAL frames are replicated and *where* `SnapshotView` dispatches—without altering the `Node32` format or the query/XSLT evaluator.

---

## 2. Cluster Architecture & Node Roles

Separate stateless evaluation (**E-node**) from stateful forest storage (**D-node**), while allowing small clusters (e.g. 3 nodes) to run both roles in one binary per host:

```text
               ┌──────────────────────────────────┐
               │   Metadata Control Plane (Raft)  │
               │  topology, shard map, _system,   │
               │  schemas, indexes, RBAC, HLC     │
               └───────────────┬──────────────────┘
                               │ watches routing & epochs
        ┌──────────────────────┼──────────────────────┐
        ▼                      ▼                      ▼
 ┌─────────────┐        ┌─────────────┐        ┌─────────────┐
 │   E-Node    │        │   E-Node    │        │   E-Node    │
 │ HTTP/RESTXQ │        │ HTTP/RESTXQ │        │ HTTP/RESTXQ │
 │ XQuery/XSLT │        │ XQuery/XSLT │        │ XQuery/XSLT │
 └──────┬──────┘        └──────┬──────┘        └──────┬──────┘
        │  gRPC / framed binary RPC (SnapshotView + 2PC)
   ┌────┴──────────────────────┼──────────────────────┴────┐
   ▼                           ▼                           ▼
┌──────────────────┐   ┌──────────────────┐   ┌──────────────────┐
│ Forest 0 (Raft)  │   │ Forest 1 (Raft)  │   │ Forest 2 (Raft)  │
│  L:N1 F:N2 F:N3  │   │  L:N2 F:N3 F:N1  │   │  L:N3 F:N1 F:N2  │
└──────────────────┘   └──────────────────┘   └──────────────────┘
```

### 2.1 Metadata / Control Plane Raft Group
A small, dedicated Raft group (3 or 5 voter nodes using `openraft`) owns cluster-wide state:
- Cluster membership (`NodeId -> host:port, roles, zone/rack`).
- Shard placement & routing map (`ShardBucket -> ForestId`, `ForestId -> ReplicaSet { voters, learners, preferred_leader }`, `routing_epoch: u64`).
- Global `_system` catalog (modules, XSLT stylesheets, XSD schemas, `RangeIndexSpec` definitions, RBAC principals) replicated to all E-nodes via streaming watch so every E-node compiles against the exact same `(module_uri, system_tx_id)`.

### 2.2 Per-Forest Data Raft Groups
- Each logical **Forest** is an independent Raft consensus group (typically 3 replicas placed across distinct failure domains / availability zones).
- **Leader balancing:** Spread forest leaders evenly across D-nodes so write and linearizable-read load scales linearly as nodes are added.

---

## 3. Replicated WAL, Stands & Failover

### 3.1 Turning the Phase 1 WAL into a Raft Log
In Phase 1, committing a `WriteSet` appends a frame to `wal/<seq>.wal` and applies it to `MemStand`. In Phase 4:
1. Forest leader proposes the encoded `WalBatch` (plus deterministic `commit_ts` and allocated `DocId`s) to its `openraft` group.
2. Raft replicates the log entry to followers and commits once a majority quorum (`2/3` or `3/5`) has durably `fdatasync`'d it.
3. Leader and every follower deterministically apply the committed Raft log entry to their own local `MemStand` and flush identical local immutable `.stand` files (and indexes)!
4. **Large external blobs:** Before proposing a WAL entry that references a `blobs/<sha256>.yax`, the leader streams the blob to followers (or writes it to shared object storage when tiering is enabled) so every replica has the blob durably before commit apply.

### 3.2 Fast Snapshot Transfer via Immutable Stands
When a follower restarts after long downtime or a brand-new replica joins a forest:
- Instead of replaying gigabytes of historical Raft log entries, the leader streams its pinned `MANIFEST` + immutable `.stand` files + referenced `blobs/` directly over a chunked gRPC stream.
- The follower verifies each file's SHA-256 footer, installs them into `stands/` and `blobs/`, swaps `MANIFEST` atomically, and resumes normal Raft log tailing from `flushed_tx + 1`.

### 3.3 Read Consistency Modes
Every `ClusterSnapshot` supports two explicit read modes:
- **Linearizable read (default for OLTP):** Leader serves reads after confirming leadership via Raft `ReadIndex` / leader lease (no disk write needed; 1 lightweight heartbeat RTT or 0 RTT with valid lease).
- **Follower / Bounded-Staleness MVCC read (analytics & XSLT batch reporting):** Any replica (including a read-only learner in another region!) can serve consistent point-in-time reads at any `read_ts <= replica.safe_read_ts` completely locally with zero leader load!

---

## 4. Cluster-Wide Timestamps & Distributed Transactions

### 4.1 Hybrid Logical Clock (HLC)
To give every multi-forest query a consistent point-in-time snapshot across independent Raft groups without a single-bottleneck global counter:
- Use an **HLC** `(physical_ms: u64, logical: u16)` (bounded by `max_clock_offset`, e.g. 250 ms) as the cluster-wide `TxId` / timestamp.
- Each forest tracks a `closed_timestamp` (no future transaction will commit at `<= closed_timestamp`), allowing lock-free MVCC reads across all forests at a chosen `read_ts` (waiting briefly only if a forest has an in-flight write intent inside the uncertainty window `[read_ts, read_ts + max_clock_offset]`).

### 4.2 Distributed Cross-Forest Transactions (Fault-Tolerant 2PC)
- **Single-forest fast path:** If all URIs in a `WriteSet` live in one forest, commit directly through that forest's Raft group (**1 Raft RTT**, no 2PC!).
- **Multi-forest transaction (Spanner / CockroachDB / Percolator pattern):**
  1. **Choose coordinator forest:** Pick one participating forest to host the persistent `TxRecord { tx_id, status: Pending | Committed | Aborted, participants, commit_ts, lease_expiry }`.
  2. **Stage write intents:** In parallel, send `Prepare(tx_id, slice)` to every participating forest. Each forest replicates a `WriteIntent` into its Raft log (acquiring durable per-URI write intents and checking optimistic `base_tx` conflicts).
  3. **Commit point (atomic):** Once all participants ack `Prepare`, coordinator replicates `TxRecord.status = Committed` (with `commit_ts = max(prepared_ts)`) in its own Raft group. The transaction is now **durably committed**.
  4. **Async resolve:** Coordinator sends `Commit(tx_id, commit_ts)` to all participants, which convert `WriteIntent`s into committed versions at `commit_ts` and clean up `TxRecord`.
  5. **Crash safety:** Because both the coordinator and every participant are Raft-replicated groups, **no single-node crash can stall 2PC**. If a reader encounters an unresolved `WriteIntent`, it queries the coordinator forest's `TxRecord` (or aborts it if `lease_expiry` passed) and proceeds cleanly.

---

## 5. Distributed Query Execution (Scatter-Gather)

Implement `ClusterSnapshot: SnapshotView` on E-nodes with pushdown to D-nodes over `tonic` (gRPC) or `quinn` (QUIC):

### 5.1 Single-Document Routing
- `fn:doc($uri)` and `fn:doc-available($uri)` hash `$uri` using the cached `routing_epoch` and make a single direct RPC to the owning forest's leader (or local follower for bounded-staleness reads), returning the compressed/raw `YAXDB` snapshot slice (cached in the E-node's per-evaluation `DocCache`).

### 5.2 Scatter-Gather Pushdown for `collection()` / FLWOR / XSLT
1. E-node runs the Phase 2 query planner to split a query into:
   - **Map / D-node stage:** `IndexQuery` + optional per-document XPath/XQuery/XSLT projection/filter + local partial aggregation (`count`, `sum`, `min`, `max`, local top-K `order by` with `limit`).
   - **Reduce / E-node stage:** Merge partial streams across forests in deterministic order, run global `order by` / `group by` / cross-document joins, and serialize final output.
2. **Streaming backpressure:** D-nodes stream matched documents or projected XDM items in bounded batches (e.g. 64–256 items per frame), so `subsequence(collection('orders')[...], 1, 20)` cancels remaining forest RPC streams as soon as the E-node collects 20 items!
3. **Conformance preservation:** For queries that cannot safely push down partial aggregation (e.g. complex cross-document node-identity or positional `position()` across an unsorted collection), the D-node still pushes down the **Phase 2 `IndexQuery` candidate filter**, streaming only matching `Document` snapshots to the E-node for exact local evaluation.

---

## 6. Sharding, Rebalancing & Forest Migration

- **Virtual buckets:** Map `hash(uri) -> BucketId(0..4096)` and `BucketId -> ForestId` in the metadata Raft group.
- **Zero-downtime forest move (rebalancing a hot D-node):**
  1. Add a new D-node as a Raft **learner** on `ForestId`.
  2. Leader streams immutable stands + catches up Raft log to the learner.
  3. Promote learner to **voter**, transfer leadership if desired, then remove the old replica—zero downtime, zero client errors.
- **Forest split (when one forest grows too large, e.g. > 50–100 GiB):**
  1. Split `ForestId`'s bucket range `[a, b)` into `[a, mid)` and `[mid, b)`.
  2. Clone/hard-link existing immutable stands into two child forests (filtering out the non-owned half on the next compaction!) and atomically update the bucket map in metadata Raft.

---

## 7. Optional Tiered Storage (Cold Stands in Object Storage)

Because every `.stand` file and external blob is **immutable and SHA-256 content-addressed**:
- Add an optional `StandStore` trait (`LocalFs`, `S3ObjectStore`):
  - Hot stands (recent writes & small L0/L1 stands) stay on local NVMe for low-latency writes and reads.
  - Large compacted cold stands (e.g. older than `hot_window` or exceeding local disk budget) upload to S3 (`s3://bucket/forests/<id>/<stand_id>.stand`) and are evicted from local disk once durably uploaded.
  - D-nodes keep only the stand header + sparse index blocks in a local NVMe block cache, fetching document payload byte ranges on demand via HTTP Range GET.
  - Bonus: New replicas and disaster recovery can bootstrap straight from S3 without taxing the leader's disk or network!

---

## 8. Implementation Plan & Workspace Structure

- `crates/yax-proto/` — Protobuf/framed RPC definitions (`ForestService`, `MetadataService`, `RaftService`, `TxService`).
- `crates/yax-cluster/`:
  - `src/hlc.rs` — Hybrid Logical Clock + uncertainty wait.
  - `src/metadata.rs` — Control-plane Raft state machine (topology, bucket map, `_system` replication).
  - `src/raft_forest.rs` — `openraft` storage adapter wrapping Phase 1/2 `Forest` WAL + stand snapshot streaming.
  - `src/tx.rs` — Fault-tolerant distributed 2PC coordinator + write-intent resolution.
  - `src/scatter.rs` — `ClusterSnapshot: SnapshotView`, distributed pushdown, streaming cancel/backpressure.
  - `src/tiering.rs` — Optional S3/object-storage `StandStore` + NVMe range cache.
- Extend `crates/yax-server/` to accept either `--mode standalone` (Phase 3 local forests) or `--mode cluster` (Phase 4 `ClusterSnapshot`), sharing 100% of HTTP, RESTXQ, RBAC, XQuery, and XSLT layers.

---

## 9. Verification & Exit Criteria

- **Deterministic simulation / fault-injection test suite (Jepsen-style):**
  - Network partitions (split-brain isolation of old leader, asymmetric packet drop, delayed messages).
  - Process kills (`SIGKILL`) of forest leader, follower, and 2PC coordinator at every step of Prepare/Commit/Resolve.
  - Clock-skew injection within and beyond `max_clock_offset`.
  - Assert **strict linearizability** (no lost acknowledged commits, no dirty reads, no phantom partial cross-forest commits).
- **Distributed conformance parity:** Run multi-document XQuery/XQUF/XSLT test suites against a 3-node cluster with `N` sharded forests and assert identical results to Phase 1 single-forest embedded execution.
- **Operational drills:**
  - Automated failover benchmark: kill a forest leader under live read/write traffic; measure time to new leader election and client recovery (target `< 2 s`).
  - Live rebalance drill: add a 4th node, migrate forests onto it, and decommission a node with zero failed requests.
  - Scale benchmark: horizontal read/write throughput scaling from 1 → 3 → 6 D-nodes across multi-million document collections.
