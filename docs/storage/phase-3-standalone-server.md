# Phase 3 — Standalone Application Server

**Status — planned (post-Phase 2).**
**Prerequisite:** [Phase 1 — Embedded Multi-Document Forest](phase-1-embedded-forest.md) and [Phase 2 — Forest Indexes & Predicate Pushdown](phase-2-forest-indexes.md).

## 1. Objective & Scope

Turn `yax-db` into a self-contained standalone XML database and XQuery/XSLT application server (the eXist-db / BaseX HTTP Server use case): multi-forest local databases, versioned XQuery/XSLT/XSD modules stored inside the database, HTTP CRUD + RESTXQ application hosting, concurrent read/write sessions, document-level RBAC security, and operational backup/admin tooling.

Keep the server in a separate workspace crate (`crates/yax-server`, or behind a Cargo feature) so embedded Rust users of `yax-db` pay zero dependency cost for HTTP, TLS, or auth crates.

---

## 2. Multi-Forest Local Databases

A standalone server hosts one or more logical **Databases**, each backed by `1..N` local **Forests** (typically matching CPU/NVMe parallelism, e.g. 2–8 forests on a single host):

- **URI-to-Forest routing (`Router`):**
  - Default: consistent hash of `URI -> ForestId` (`blake3` / `xxh3` mod bucket ring) for even write and query distribution.
  - Optional pinned prefix rules (e.g. `/audit/* -> forest-audit`) for retention/compaction isolation.
- **Global monotonic `TxId` coordinator:**
  - Single-host atomic `AtomicU64` (persisted across restarts as `max(forest.committed_tx)`) so every `MultiForestSnapshot` pins one coherent `tx_id` across all forests in the database.
- **Implementing `SnapshotView` across `N` local forests:**
  - `doc(uri)` → single direct lookup on `router.forest_for(uri)`.
  - `index_filter(query)` → parallel lookup across all `N` forests (e.g. Rayon / Tokio blocking pool), merging per-forest candidate streams.
- **Write commit path:**
  - **Single-forest fast path:** If all URIs in `WriteSet` map to one forest, commit directly through Phase 1's single-forest WAL (1 `fdatasync`).
  - **Cross-forest local 2PC:** When a `WriteSet` spans `> 1` forest:
    1. Coordinator writes `Prepare(tx_id, participating_forests)` to a tiny local coordinator WAL.
    2. Each participating forest acquires its writer lock, validates optimistic conflicts against `base_tx`, appends a `Prepared(tx_id, WriteSetSlice)` frame to its WAL, and `fdatasync`s.
    3. If any forest reports `Conflict`, coordinator writes `Abort(tx_id)` and releases locks.
    4. If all prepare successfully, coordinator writes `Commit(tx_id)` (`fdatasync`), notifies each forest to append `Committed(tx_id)` and publish to `MemStand`, then advances the database's visible `committed_tx` watermark.
    5. On crash recovery, coordinator resolves any in-doubt `Prepared` frames across local forests before opening for traffic.

---

## 3. System & Modules Forest (Transactional App Hosting)

Store application code and metadata as ordinary versioned XML/text documents inside a dedicated **`_system` (or `_modules`) forest** per database:
- **XQuery library/main modules** (`/modules/.../*.xqm`, `*.xqy`)
- **XSLT 3.0 stylesheets** (`/xslt/.../*.xsl`)
- **XSD schemas** (`/schemas/.../*.xsd`)
- **Index specs, server routes, and RBAC principals** (`/config/.../*.xml`)

### Lock-free Compiled Artifact Cache
Because `yax_db::query::Query`, `yax_db::xslt::Executable`, and `yax_db::schema::SchemaRegistry` are already immutable and `Clone + Send + Sync`:
- Cache compiled artifacts in an in-memory LRU keyed by `(module_uri, modules_tx_id)` (or transitive dependency digest):
  - `Arc<Query>` for compiled XQuery endpoints & library graphs
  - `Arc<xslt::Executable>` for compiled XSLT stylesheets
  - `Arc<SchemaRegistry>` for compiled schema sets
- **Atomic hot reload:** Updating a module or stylesheet commits a new `modules_tx_id`. In-flight HTTP requests finish cleanly on the previous `modules_tx_id`; the very next request compiles/caches the new version atomically—no restarts, no torn half-deployed apps.

---

## 4. Document-Level Security (RBAC)

Follow MarkLogic's index-enforced authorization model so security checks never leak document existence or require post-filtering thousands of unauthorized documents:

### Data model
- **Principals:** Users belong to `0..N` Roles (`RoleId(u32)`).
- **Per-document ACL:** Each `DocumentMeta` carries `permissions: Arc<[(RoleId, PermBits)]>` where `PermBits` has `READ`, `UPDATE`, `INSERT`, `EXECUTE` bits.
- **Default permissions:** Role/collection defaults applied when a document is inserted without explicit permissions.

### Index-enforced read filtering
- Each stand's universal index stores `perm:read:<role_id> -> RoaringBitmap<LocalDocIdx>`.
- Every `SnapshotView` created for an authenticated caller carries their `CallerRoles` (`&[RoleId]`):
  - `doc(uri)` checks `meta.allows_read(&roles)` (returning `None` — identical to "not found" — to prevent existence leaks).
  - `index_filter(query)` automatically wraps the user's `IndexQuery` in:
    ```rust
    IndexQuery::And(vec![
        user_query,
        IndexQuery::Or(roles.iter().map(|&r| IndexQuery::HasReadPerm(r)).collect()),
    ])
    ```
  - Unauthorized documents never even enter candidate evaluation, so `count(collection('orders'))` and `fn:doc-available()` are both fast and leak-free.
- **Write authorization:** Validated during `WriteSet` preparation/commit (`UPDATE` required to overwrite/delete existing URI; `INSERT` required for new URI; `EXECUTE` required to invoke a stored XQuery/XSLT module).

---

## 5. HTTP Runtime, REST API & RESTXQ App Server

Built on Tokio + `axum` / `hyper` (in `crates/yax-server`):

### 5.1 Built-in Document & Query REST API
- `GET /v1/documents?uri=<uri>` — stream serialized XML (or raw binary/JSON), supports `ETag` (`sha256` digest), `If-Match` optimistic concurrency, and `?tx=<tx_id>` point-in-time reads (within retention window).
- `PUT /v1/documents?uri=<uri>&collection=<tag>...` — parse XML, optional XSD validation against registered schemas, atomic commit returning new `tx_id` and `ETag`.
- `DELETE /v1/documents?uri=<uri>` — atomic tombstone commit.
- `POST /v1/eval` — execute ad-hoc XPath/XQuery/XQUF (requires `eval` privilege) with external variable bindings (`multipart` or JSON parameters) and streaming response serialization via `src/query/functions/data/serialize.rs`.
- `POST /v1/transform` — execute a stored or supplied XSLT 3.0 stylesheet (`yax_db::xslt::Compiler`/`Executable`) against a stored document URI or uploaded XML, with optional XSLT parameter bindings and serialization options.
- `GET /v1/collections?tag=<tag>&prefix=<prefix>` — paginated URI/metadata listing.

### 5.2 RESTXQ & XSLT Application Routing
Support building complete web applications directly in XQuery + XSLT:
- Scan annotated XQuery modules in `/modules/` on `modules_tx_id` change to build an immutable route table (`Arc<RouteTable>`):
  - `%rest:path("/orders/{$id}")`, `%rest:GET`, `%rest:POST`, `%rest:query-param(...)`, `%rest:header-param(...)`, `%output:method("html")`
  - Optional `%yax:xslt("/xslt/order-view.xsl")` post-processing annotation to pipe XQuery XML output directly through a cached `xslt::Executable` without intermediate serialize/reparse!
- Static asset serving from a configured collection/prefix (HTML, CSS, JS, images stored as binary/external blobs).

### 5.3 Multi-Statement Transactions (optional REST sessions)
- Default: single-request auto-commit (read-only requests run lock-free MVCC; updating requests commit one `WriteSet` atomically).
- Explicit sessions (`POST /v1/transactions` → `tx_token`, `PUT`/`POST` with `X-Yax-Tx`, `POST /v1/transactions/{token}/commit|rollback`):
  - Buffers uncommitted `WriteSet` overlays in session state (read-your-own-writes overlaid on the pinned `base_tx`), committing atomically on `/commit` with optimistic conflict check and idle TTL timeout.

---

## 6. Resource Governance, Operations & Observability

### Execution isolation & safety
- **Per-request budgets:** Configurable wall-clock timeout, max memory / constructed-node limit, max recursion depth, and cancellation token checked cooperatively inside `Query::eval`, `lazy::Stream`, and `xslt::Executable`.
- **Dedicated CPU executor:** Run synchronous CPU-bound XPath/XQuery/XSLT evaluation on a bounded worker pool (with configured stack size matching QT conformance requirements) so heavy queries never starve Tokio's async network I/O reactor.

### Operational tooling
- **Online hot backup (`yax-admin backup` / `POST /v1/admin/backup`):** Pin `tx_id`, copy immutable `.stand` and `blobs/` files (hard-link or stream) + `MANIFEST` + WAL tail without stopping writes or readers.
- **Compaction scheduler:** Background compaction budget (rate-limited I/O) per forest so compaction never causes p99 query latency spikes.
- **Observability:** Structured JSON logs (`tracing`), `/metrics` (Prometheus: query latency histograms, stand counts, WAL size, compaction throughput, cache hit rates, active MVCC reader lag), `/healthz` and `/readyz`.
- **Auth & TLS:** Built-in TLS (`rustls`), Basic/Bearer JWT/API-key auth plugins, pluggable OIDC later.

---

## 7. Implementation Plan & Workspace Structure

- `src/storage/multi.rs` — `MultiForestDatabase`, URI `Router`, global `TxId`, local 2PC coordinator.
- `src/storage/security.rs` — `RoleId`, `PermBits`, `CallerRoles`, RBAC index filter wrapper.
- `crates/yax-server/`:
  - `src/main.rs` — CLI/config (`yax-server.toml`), graceful shutdown, TLS, metrics.
  - `src/system.rs` — `_system` forest bootstrap, compiled `Query`/`xslt::Executable`/`SchemaRegistry` LRU cache.
  - `src/api/` — Document CRUD, `/v1/eval`, `/v1/transform`, multi-statement tx endpoints, admin/backup endpoints.
  - `src/restxq/` — XQuery annotation scanner, route compiler, XSLT pipeline middleware.
- `crates/yax-cli/` (or extending `src/main.rs`) — Remote admin/query client commands (`yax load`, `yax eval`, `yax backup`).

---

## 8. Verification & Exit Criteria

- **Local 2PC crash tests:** Inject crashes before coordinator `Commit`, after coordinator `Commit` before forest publish, and during partial forest `Prepare`; assert atomic all-or-nothing recovery on restart.
- **RBAC security suite:** Verify unauthorized users cannot observe existence, counts, range-index matches, or error-oracle differences for restricted documents across `doc()`, `doc-available()`, `collection()`, `uri-collection()`, XQuery, and XSLT.
- **RESTXQ & hot-reload tests:** Deploy an XQuery + XSLT app into `_system`, hit endpoints under concurrent load while atomically updating modules/stylesheets, verify zero dropped or mixed-version responses.
- **Backup & restore tests:** Take hot backup during active writes and compactions; restore into a fresh directory and verify SHA-256 digests and query results match the pinned `tx_id` exactly.
- **Load soak test:** Sustained mixed read/write HTTP traffic (e.g. 80% reads, 20% multi-doc XQUF writes) verifying bounded RSS, zero reader starvation, and stable p99 latency during background compaction.
