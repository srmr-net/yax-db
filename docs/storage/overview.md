Handling multiple documents in a database while also looking at scaling from running embedded in a rust app, to being a standalone server running applications to a high availability cluster.

yax-db actually already has the hardest foundational pieces in place for this: immutable, SHA-256-verified, mmap-friendly Node32 snapshots (src/storage/snapshot.rs), SnapshotMetadata/NodeRef lineage tracking,
atomic candidate publication (PendingUpdateList), typed XSD atomic values, and a Query engine already decoupled from storage via DynamicContext resource hooks.

The best way to span embedded → standalone app server → HA cluster without rewriting the engine at each stage is to adopt one unifying storage primitive (the Forest) and one narrow query/storage boundary.
──────
1. Storage Model: Document-per-Fragment + Immutable MVCC Stands (Forests)

Two common traps to avoid first:

• Single giant mutable XML tree: Packing all documents into one shared preorder table works well embedded, but hurts concurrent writes and makes horizontal sharding and replication very hard later.
• One .yax file per document on the OS filesystem: Simple up to a few thousand documents, then breaks down on inode limits, fsync amplification, slow collection() scans, and cross-document atomic commits.

The unifying architecture (Forest/Stand model, i.e. LSM (Log-Structured Merge-Tree) + MVCC (Multi-Version Concurrency Control) for XML):

• Keep Document (Node32 + BlobStore + Annotations) as the immutable unit of a document version — your existing binary layout stays intact.
• A Forest is a self-contained database partition (an embedded DB is 1 forest; a standalone server is 1–N forests; a cluster is many forests distributed across nodes).
• Inside each forest:
    • WAL (Write-Ahead Log) / Manifest: Monotonic tx_id: u64. Each commit appends new/updated Document payloads + tombstones (DeletedTx) and atomically advances tx_id.
    • Immutable Stands (segments): Flushed batches of immutable Document payloads + forest-wide indexes, mmap'd lock-free just like your current snapshots.
    • Background Compaction: Merges small stands into larger ones and reclaims DeletedTx versions once no active reader holds an older tx_id.
    • Large-document escape hatch: Documents above a size threshold (e.g. >1–4 MB) stay as standalone immutable blobs referenced by digest from the stand, so yax-db handles both millions of small docs and multi-GB single docs without compaction churn.


Why this pays off immediately:

• Zero-lock MVCC reads: Every query/XSLT run pins one tx_id. That gives you XDM's strict requirement (fn:doc($u) is fn:doc($u) and snapshot stability within a query) for free.
• Atomic multi-document XQUF: insert/delete/replace/fn:put across 50 documents commits in one WAL record + one tx_id bump.
• Immutable stands = free cloud/backup story: Because stands are immutable and SHA-256 verified, incremental backups, replication, and even S3/object-store cold tiering become straightforward.
──────
2. Document Identity, URIs, and Collections

• Primary key = Document URI (matching fn:doc($uri), fn:put($node, $uri)), mapped internally to a dense DocId(u64) within its forest.
• Collections as inverted tags, not rigid directories (MarkLogic > eXist-db):
    • URI paths (/orders/2026/123.xml) still support hierarchy/prefix queries (uri-collection('/orders/2026/')).
    • Named collections are multi-membership tags stored as postings lists (collection_tag -> RoaringBitmap<DocId>), so a document can belong to many collections without moving it.
• Extend NodeRef: (database_uuid, doc_id, node_id) keeps stable persistent node references across document updates and stand merges.
──────
3. Two-Tier Indexing (Keeps 100% XPath/XQuery/XSLT Conformance)

Rather than trying to make an index answer every edge case of XPath/XQuery directly, split indexing into two tiers:

1. Forest-level Candidate Indexes (per Stand, merged on compaction):
    • Universal structural/term index: (NodeKind, QName), path hashes (//order/@status), exact attribute/text values, collection tags, and RBAC permission tags → RoaringBitmap<DocId>.
    • Typed range indexes: Sorted (AtomicKey, DocId) arrays leveraging your existing src/atomic + XSD validation (xs:integer, xs:decimal, xs:dateTime, collated xs:string) for range predicates, joins, and order by.
    • Optional full-text index later: Word/phrase postings using the ICU tokenizer you already ship.
2. Exact Evaluation on Candidates (your existing engine):
    • The forest index acts as a zero-false-negative filter (narrowing 1,000,000 docs to 25 candidates in microseconds).
    • yax-db's existing mmap Node32 + per-document NameIndex evaluates exact XPath/XQuery/XSLT semantics on those 25 docs.
    • This keeps the optimizer small and guarantees you never regress QT3/QT4/XSLT conformance.

──────
4. Clean Layer Boundaries for Embedded → Server → Cluster

Avoid leaking filesystems, threads, or networking into the query/XSLT engine. Separate into four crisp layers (similar to how src/atomic was just decoupled):

1. yax-engine (pure in-process XPath/XQuery/XSLT/XQUF):
    • Talks only to a SnapshotView trait: tx_id(), doc(uri), collection(tag), index_filter(predicate) -> DocIdStream.
    • Emits a WriteSet (puts, deletes, collection/metadata changes — a small generalization of your current PendingUpdateList).
    • Your existing DynamicContext resource resolvers are already a proto-version of SnapshotView.
2. yax-forest (Embedded mode):
    • Database::open("./data") runs 1 local forest in-process, zero daemon, zero network.
    • Compaction can be background-threaded or explicitly driven by the host Rust app.
3. yax-server (Standalone app server):
    • Hosts 1..N local forests behind HTTP / REST / RESTXQ / WebDAV.
    • Modules & schemas live in a system forest (versioned by tx_id, with an in-memory LRU of compiled Query/XSLT templates keyed by (uri, tx_id) — your Query is already Clone and reusable!).
    • Concurrency: Optimistic concurrency / MVCC snapshot isolation using your existing generation/conflict model; local 2PC when a write spans multiple forests.
    • Document-level security (RBAC): store role permissions as index terms and intersect the caller's role bitmap into every candidate lookup.
4. yax-cluster (HA & horizontal scale):
    • HA per forest via Raft (e.g., openraft): The forest's WAL becomes the Raft log. Leader replicates WAL entries to followers; followers materialize identical local stands. That gives automatic failover and lets followers serve consistent MVCC point-in-time reads.
    • Sharding: Consistent-hash URI -> ForestId across nodes (splitting Evaluator/Coordinator work from Data/Forest work, E-node / D-node split).
    • Scatter-gather queries: Push index_filter + per-document XPath/FLWOR/XSLT projections down to the node owning each forest; coordinator merges partial order by / aggregates / sequences.
    • Cross-forest transactions: 2PC across Raft-replicated forests (since each participant is a Raft group, single-node crashes don't stall 2PC).
    • Same SnapshotView trait: The query/XSLT engine barely knows whether SnapshotView points to 1 embedded forest, 4 local forests, or 64 Raft-replicated forests across a cluster.

──────
5. Pragmatic Phased Roadmap (Post-XSLT)

1. [Phase 1 — Embedded Multi-Doc (Database + 1 Forest)](phase-1-embedded-forest.md): Define SnapshotView + WriteSet, WAL + immutable stands holding your existing Document snapshots, URI/collection registry, multi-doc XQUF commit.
2. [Phase 2 — Forest Indexes & Predicate Pushdown](phase-2-forest-indexes.md): Add per-stand universal + typed range indexes and push collection() / path / equality / range filters into SnapshotView.
3. [Phase 3 — Standalone App Server](phase-3-standalone-server.md): HTTP/RESTXQ/XSLT app hosting, modules/schemas stored in a forest, compiled-query cache, multi-forest local partitioning, RBAC.
4. [Phase 4 — Cluster & HA](phase-4-cluster-ha.md): Swap local WAL append for Raft-replicated WAL per forest, add distributed scatter-gather SnapshotView + cross-forest 2PC, and optional object-storage cold stands.
5. [Cross-Phase Add-on — XA Distributed Transactions](xa-transactions.md): Expose the durable `Prepare`/`Commit`/`Rollback`/`Recover` state machine as an X/Open DTP / JTA Resource Manager across Phases 1, 3, and 4.

