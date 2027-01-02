# XA Distributed Transactions (X/Open DTP / JTA)

**Status — planned (incremental across Phases 1, 3, and 4).**
**Prerequisites:** [Phase 1 — Embedded Multi-Document Forest](phase-1-embedded-forest.md), [Phase 3 — Standalone Application Server](phase-3-standalone-server.md), and [Phase 4 — High-Availability Cluster](phase-4-cluster-ha.md).

## 1. Objective & Scope

Allow `yax-db` to act as a standards-compliant **XA Resource Manager (RM)** driven by an external **Transaction Manager (TM)** (such as JTA/Narayana, Atomikos, `.NET System.Transactions`, or a custom Rust coordinator) so a single atomic transaction can span `yax-db` alongside external systems (e.g. PostgreSQL, Kafka, or another `yax-db` cluster).

XA integrates cleanly because Phases 3 and 4 already introduce durable `Prepared` WAL states and per-URI `WriteIntent`s for internal cross-forest 2PC. XA exposes that same two-phase state machine under an external global transaction identifier (`Xid`).

### In scope
- Standard X/Open DTP two-phase lifecycle: `start`, `end`, `prepare`, `commit` (two-phase and `TMONEPHASE`), `rollback`, `recover`, and `forget`.
- Read-only branch optimization (`XA_RDONLY`).
- Durable prepared state surviving single-node crashes (Phase 1/3) and cluster failover via Raft (Phase 4).
- Admin heuristic resolution (`HeuristicCommit` / `HeuristicRollback`) and observability for long-lived in-doubt branches.
- Server HTTP/gRPC XA endpoints suitable for a thin Java JTA `XAResource` or Rust client adapter.

### Initially out of scope
- Tightly coupled branch sharing / interleaving (`TMJOIN`, `TMSUSPEND`, `TMRESUME`). Each XA branch maps 1:1 to a single transaction overlay until ended.

---

## 2. Core Data Model & Branch State Machine

### 2.1 Transaction Identifier (`Xid`)
Follows the X/Open DTP specification strictly:

```rust
pub const MAX_GTRID_LEN: usize = 64;
pub const MAX_BQUAL_LEN: usize = 64;

/// External X/Open DTP global transaction branch identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Xid {
    pub format_id: i32,
    /// Global transaction identifier (1..=64 bytes).
    pub gtrid: Vec<u8>,
    /// Branch qualifier (0..=64 bytes).
    pub bqual: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XaPrepareOutcome {
    /// Branch durably prepared; awaiting `xa_commit` or `xa_rollback`.
    Prepared,
    /// Branch performed no writes; cleanly finished with no Phase 2 needed.
    ReadOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XaState {
    Active,
    Idle,
    Prepared,
    Committed,
    RolledBack,
    HeuristicCommitted,
    HeuristicRolledBack,
}
```

### 2.2 Resource Manager Trait

```rust
pub trait XaResourceManager {
    fn xa_start(&self, xid: Xid) -> Result<XaSessionId, XaError>;
    fn xa_end(&self, xid: &Xid, rollback_only: bool) -> Result<(), XaError>;
    fn xa_prepare(&self, xid: &Xid) -> Result<XaPrepareOutcome, XaError>;
    fn xa_commit(&self, xid: &Xid, one_phase: bool) -> Result<(), XaError>;
    fn xa_rollback(&self, xid: &Xid) -> Result<(), XaError>;
    fn xa_recover(&self) -> Result<Vec<Xid>, XaError>;
    fn xa_forget(&self, xid: &Xid) -> Result<(), XaError>;
}
```

### 2.3 State Transitions

```text
  xa_start(xid)
       │
       ▼
    [Active] ──(session reads/writes buffered in WriteSet overlay)──┐
       │                                                            │
  xa_end(xid)                                                       │
       │                                                            │
       ▼                                                            │
     [Idle] ──xa_commit(one_phase=true)──▶ [Committed]              │
       │                                                            │
       ├──xa_rollback()──────────────────▶ [RolledBack]             │
       │                                                            │
       └──xa_prepare()                                              │
             ├── no writes ──────────────▶ (XA_RDONLY, forgotten)   │
             ├── validation/conflict err ▶ [RolledBack] (XA_RB*)    │
             └── durable Prepare OK ─────▶ [Prepared]               │
                                              │                     │
                  ┌───────────────────────────┼─────────────────┐   │
                  ▼                           ▼                 ▼   │
           xa_commit()                 xa_rollback()     admin heuristic
                  │                           │                 │
                  ▼                           ▼                 ▼
             [Committed]                [RolledBack]    [Heuristic*]
                                                                │
                                                           xa_forget()
                                                                │
                                                                ▼
                                                           (forgotten)
```

---

## 3. Guarantees & Concurrency Rules

### 3.1 Zero Conflicts Allowed After `xa_prepare`
Once `xa_prepare(xid)` returns `XaPrepareOutcome::Prepared` (`XA_OK`), `xa_commit(xid)` **must succeed** (barring unrecoverable hardware failure). All fallible checks therefore move into `xa_prepare`:
1. Parse XML, run XSD validation, execute XQUF `PendingUpdateList::apply()` rebuilds, and check RBAC write privileges (`INSERT`/`UPDATE`).
2. Check optimistic read/write conflicts (`read_uris`, `puts`, `deletes`) against the live forest state since `base_tx`.
3. Check that no URI in the branch's write set is currently locked by another `Prepared` XA branch.
4. Durably record the prepared branch and acquire **persistent per-URI write intents (`PreparedLocks`)** covering every URI in `puts` and `deletes`.

### 3.2 Isolation for Concurrent Readers and Writers
- **MVCC readers:** Completely unaffected and lock-free. Readers pinned to `tx_id <= committed_tx` never see uncommitted data from `Active`, `Idle`, or `Prepared` XA branches.
- **Concurrent writers:** Any normal commit or competing `xa_prepare` touching a URI held in `PreparedLocks` immediately receives `CommitError::Conflict` (or `XA_RBCONFLICT`) without blocking forever. Writes to *disjoint* URIs proceed at full speed!
- **Read-your-own-writes inside an XA branch:** Statements executed while `Active` overlay the session's buffered `WriteSet` on top of its pinned `base_tx` snapshot.

### 3.3 Idempotency & Error Codes
Standard XA recovery requires idempotent finalization:
- `xa_commit` on an already-`Committed` `Xid` (if still retained) or unknown `Xid` returns `XAER_NOTA`; `xa_rollback` on an unknown `Xid` returns `XAER_NOTA`.
- Duplicate `xa_start` for an existing `Xid` returns `XAER_DUPID`.
- Attempting `xa_commit` on a `HeuristicRolledBack` branch returns `XA_HEURRB` (and `XA_HEURCOM` for `xa_rollback` on `HeuristicCommitted`) until the TM acknowledges with `xa_forget`.

---

## 4. Storage & Recovery Integration Across Roadmap Phases

### 4.1 Phase 1 — Embedded Single Forest
Extend the Phase 1 forest with durable prepared-branch persistence without stalling normal WAL rotation or compaction:
- **Sidecar prepared payload file (`xa/<xid-sha256>.prep`):**
  - Stores the full validated `WalBatch` (serialized v2 `YAXDB` snapshots / large blob refs + `Xid` + `base_tx` + locked URIs) with a trailing 32-byte SHA-256 footer, `fsync`'d before writing the WAL frame.
  - Why a sidecar instead of pinning WAL segments? If an external TM crashes and stays down for hours, normal WAL segments can still flush to stands and truncate while the single small `.prep` file holds the in-doubt branch cleanly!
- **WAL control frames** (little-endian, half-open ranges, same `YAXW` header + SHA-256 footer):
  - `FrameKind::XaPrepare` (`kind = 2`): `xid_bytes`, `prep_file_sha256` (bytes `0..32`), `locked_uri_count` + locked URIs.
  - `FrameKind::XaCommit` (`kind = 3`): `xid_bytes`, `commit_tx: u64`, `prep_file_sha256` (applies the prepared `WalBatch` atomically at `commit_tx`, releases `PreparedLocks`, deletes `.prep` after flush).
  - `FrameKind::XaRollback` (`kind = 4`): `xid_bytes` (releases `PreparedLocks`, deletes `.prep`).
  - `FrameKind::XaHeuristic` (`kind = 5`): `xid_bytes`, `outcome: u8` (`1 = commit`, `2 = rollback`).
  - `FrameKind::XaForget` (`kind = 6`): `xid_bytes`.
- **Manifest & compaction:** `MANIFEST` records the list of active `Prepared` and `Heuristic*` `Xid` entries (plus their `.prep` digests and referenced large-blob digests) so compaction never deletes large blobs referenced by an unresolved prepared branch.
- **Crash recovery (`Database::open`):**
  1. Load `MANIFEST` + replay WAL frames as in Phase 1.
  2. Reconstruct the in-memory `PreparedTable` (`HashMap<Xid, PreparedBranch>`) and `PreparedLocks` (`HashMap<String, Xid>`).
  3. Verify every live `.prep` file's SHA-256 digest before opening for writes.
  4. `xa_recover()` returns all `Xid`s currently in `XaState::Prepared` (and `Heuristic*` per X/Open spec).

### 4.2 Phase 3 — Standalone Multi-Forest Server (Delegated Local 2PC)
When an XA branch mutates documents across `K > 1` local forests:
1. `xa_prepare(xid)` runs Phase 3's internal `Prepare` on each participating forest (each forest writes its `.prep` file + `XaPrepare` WAL frame and acquires its local `PreparedLocks`).
2. Once all `K` forests prepare cleanly, the server's local 2PC coordinator writes `XaBranch(xid, Prepared, participants)` durably (`fdatasync`) and returns `XA_OK`.
3. If any forest reports a conflict during step 1, the coordinator immediately rolls back all prepared participants and returns `XA_RBCONFLICT`.
4. `xa_commit(xid)` writes `XaBranch(xid, Committed, commit_tx)` to the coordinator WAL, commits each forest, and cleans up.

### 4.3 Phase 4 — HA Cluster (Raft-Replicated XA)
- Each participating forest replicates its `WriteIntent` / `XaPrepare` entry through its **Data Raft group** (`openraft`).
- The coordinator forest (or Metadata Raft group for the branch index) replicates `XaBranch(xid, Prepared, participants, commit_ts)` through Raft.
- **Result:** If any D-node, E-node, or coordinator node crashes while an XA transaction is `PREPARED`, the newly elected Raft leader already holds the exact `Prepared` branch and `PreparedLocks`, and `xa_recover()` seamlessly returns it to the external TM with **RPO = 0**.

---

## 5. Server Protocol & Client Adapters

Expose XA on `yax-server` (Phase 3/4) over both HTTP and gRPC:

| Endpoint | Maps to | Notes |
| --- | --- | --- |
| `POST /v1/xa/start` | `xa_start` | Body: `{ format_id, gtrid_b64, bqual_b64 }`; returns `session_token` |
| `PUT/DELETE /v1/documents`, `POST /v1/eval` | branch work | Header `X-Yax-Xa-Session: <token>` buffers reads/writes in branch overlay |
| `POST /v1/xa/end` | `xa_end` | Marks branch `Idle` (or `rollback_only`) |
| `POST /v1/xa/prepare` | `xa_prepare` | Returns `200 { outcome: "prepared" \| "readonly" }` or `409` (`XA_RBCONFLICT`) |
| `POST /v1/xa/commit` | `xa_commit` | Query `?one_phase=true\|false`; returns new `tx_id` |
| `POST /v1/xa/rollback` | `xa_rollback` | Aborts branch and releases locks |
| `GET /v1/xa/recover` | `xa_recover` | Returns list of `Prepared` and `Heuristic*` `Xid`s |
| `POST /v1/xa/forget` | `xa_forget` | Clears `Heuristic*` record after TM acknowledgment |

### Java JTA / Rust Client Integration
- A thin Java client library (`yax-jta`) implements `javax.transaction.xa.XAResource` over these endpoints, translating HTTP/gRPC responses directly into `XAException` error codes (`XA_OK`, `XA_RDONLY`, `XA_RBCONFLICT`, `XAER_NOTA`, `XAER_DUPID`, `XA_HEURCOM`, `XA_HEURRB`).
- Rust callers using Phase 1 embedded mode call `XaResourceManager` directly in-process with zero network overhead.

---

## 6. Operations, Timeouts & Heuristic Safety

- **Unprepared (`Active`/`Idle`) timeout:** Configurable `xa_active_timeout` (e.g. 5 minutes) automatically rolls back abandoned *unprepared* sessions to avoid memory leaks.
- **Never auto-abort `Prepared` branches:** Automatically rolling back a `Prepared` branch violates 2PC atomicity if the external TM already decided `Commit`. Instead:
  - Emit Prometheus gauges: `yax_xa_prepared_count` and `yax_xa_oldest_prepared_seconds` (alert if > 5 minutes).
  - Provide explicit operator commands (`yax-admin xa list`, `yax-admin xa heuristic-rollback <xid>`, `yax-admin xa heuristic-commit <xid>`) that transition the branch to `Heuristic*` so the external TM is notified of the heuristic outcome on recovery.

---

## 7. Verification & Exit Criteria

- **State-machine & protocol tests:** Exhaustive unit tests for all legal and illegal XA transitions, `XA_RDONLY`, `TMONEPHASE`, duplicate `Xid`, and idempotent recovery calls.
- **Crash-recovery matrix (Phase 1 & 3):** Kill process immediately before `.prep` fsync, after `.prep` fsync before WAL `XaPrepare`, after `XaPrepare` before `XaCommit`, and mid-`XaCommit` across multiple forests; assert `xa_recover()` reports exact in-doubt `Xid`s and completing them preserves atomicity.
- **Isolation tests:** Verify `PreparedLocks` reject conflicting concurrent writes while allowing disjoint writes and lock-free MVCC reads; verify compaction cannot GC blobs referenced by a `Prepared` branch.
- **Cross-system JTA integration test (Phase 3):** Run Narayana / Atomikos coordinating atomic commits and injected rollbacks across PostgreSQL + `yax-db`.
- **Cluster failover test (Phase 4):** `xa_prepare(xid)` → `SIGKILL` forest leader and coordinator node → wait for Raft leader election → `xa_recover()` + `xa_commit(xid)` → verify committed documents match across all surviving replicas.
