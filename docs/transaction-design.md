# Stable node IDs, atomic updates, and recovery

**Status — experimental Rust and CLI edits.** Physical power-loss testing is
deferred. The CLI checks the requested generation against the opened base. The locked commit then checks that base against the live snapshot. The writer targets one document per database on a local Linux filesystem supporting
advisory locks, atomic same-directory replacement, and durable file and
directory sync. Require these capabilities before accepting writes.

Use immutable, whole-file snapshots for the first implementation. This
keeps the node table, dictionaries, prefixes, and blobs together across a
crash. Each commit costs O(snapshot bytes) and needs space for a complete
replacement. Long-lived mappings can also keep older files on disk. Measure
these costs before considering incremental writes or a write-ahead log.

## Identity across generations

A persistent node reference is `(database_uuid, node_id)`. PRE is a
zero-based position valid only in one snapshot. Resolve references through
a per-snapshot `u64 → u32` ID-to-PRE map. Reject foreign UUIDs and report
deleted IDs as missing. Never interpret a missing ID as a PRE.

- Reserve ID 0 for the document. Allocate all other node kinds from the
  same monotonically increasing `next_id`. For a batch of N new nodes,
  reserve `[next_id, next_id + N)` with checked arithmetic. Reject overflow.
  The maximum u64 counter represents exhaustion.
- Rename, move, and value changes retain identity. Insert, copy, and subtree
  replacement allocate fresh IDs for every new record. Delete retires IDs
  permanently. If adjacent text nodes merge, retain the leftmost ID and
  retire the others.
- Use transaction-local handles for new nodes. Publish their persistent IDs
  only after durable commit. Aborted reservations may be reused because
  they never escaped. Persist the counter even after deleting the highest
  ID. Compaction preserves both live IDs and the counter.

For example, inserting a sibling before node 7 can move it from PRE 7 to
PRE 8. The new sibling at PRE 7 might have ID 23. Deleting it leaves
`next_id = 24`, even if the largest remaining ID is 7.

## Snapshot identity

The [snapshot format](snapshot-format.md) stores a UUID, generation, and
next ID alongside the checksummed node table. Readers validate local ID
uniqueness and bounds. During commit also compare with the base snapshot
to reject counter rollback and reuse of retired IDs. A single snapshot
cannot prove its own history.

Fresh imports receive a new UUID, generation 1, and `next_id = record_count`.
Restoring an older backup or creating a writable fork must also assign a
fresh UUID so divergent histories cannot reuse references.

## XQuery Update application

`Query::plan_updates` collects primitives against a single snapshot.
`PendingUpdateList::apply()` builds a candidate without acquiring a writer
lock or changing the source. An empty list preserves the generation.
A nonempty list advances it once. Candidates derived from the same base
can reserve overlapping IDs. Never publish them independently as successive
versions of one database.

The rebuild computes the net effect of the
[update phases](https://www.w3.org/TR/xquery-update-30/#upd_applyUpdates)
before emitting nodes in preorder.

1. Resolve renames, attribute insertions, ordinary inserts and scalar values.
2. Place positional inserts around original anchors. Maintain list order at
   each position. Plain `into` appends after original children and before
   `as last into`.
3. Substitute replacement sequences. An anchor's surrounding inserts remain.
4. Replace element content, retaining updated attributes.
5. Delete original targets. Deleting an already replaced target leaves its
   replacement intact. Coalesce adjacent text and omit empty text.

Each insertion and replacement copies its original payload with the
originating query's namespace policy. Under `inherit`, new prefix bindings
from renames and attribute updates become declarations visible to existing
descendants until shadowed. Under `no-inherit`, those bindings stay local.
Conflicts with existing bindings raise
`XUDY0023`. Conflicting new bindings raise `XUDY0024`. Validate final expanded
attribute names even on detached elements. A stored document must have
exactly one document element and no top-level text. Private XDM fragments
can have a different shape.

Retained records keep their IDs. New records receive consecutive IDs in
final preorder. Check generation and ID arithmetic for overflow. A failed
candidate consumes no IDs on the base. `PendingUpdateList::commit(path)` checks
the live snapshot under the exclusive writer lock before applying the plan.
Query evaluation finishes before locking. Empty plans check for conflicts
and clean up abandoned files without replacing the snapshot.

## Private batch preparation

`src/storage/batch.rs` implements `rebuild(base, expected, edits)`. The
caller captures the base metadata before staging. A different UUID,
generation or next ID rejects the batch. Preparation returns a private
candidate or an error and never writes to disk.

- All targets, parents and sibling anchors resolve against the original
  document. An insertion before a surviving sibling uses the sibling's
  original position. Without an anchor, append to the parent's attributes
  or children. Multiple insertions at one position follow batch order.
- Delete, replace and move must touch disjoint source subtrees. Destinations
  and anchors inside any of those subtrees are rejected, including moves
  into descendants. This conservative rule also rejects some acyclic
  multi-move batches. A moved subtree may include renames and value edits.
- A subtree insertion copies a node from an immutable source, which may be
  the base itself. The copy reads original values. Newly inserted nodes
  cannot be targeted again within the batch. Empty text is rejected. Use
  deletion to remove a text node.
- The builder traverses the result in preorder, validates names, bindings,
  unique expanded attributes, XML content and structural limits, and
  reconstructs dictionaries, prefix positions, spans and record metadata.
  Adjacent text merges into the leftmost node. Any allocated IDs absorbed
  by the merge stay retired.
- The candidate retains the UUID, increments the generation once and
  builds its own ID map. New IDs remain private until durable publication.
  Existing mappings, indexes and query sessions keep their original view.

Run `cargo test --lib storage::batch` for focused checks, including a
100-step reference-model test that saves and reopens each candidate.

## Writer protocol

`src/storage/snapshot/managed.rs` implements the protocol. Both
`Document::commit` and `PendingUpdateList::commit` use one writer.
It loads the live snapshot under lock and checks UUID, generation, next ID
and SHA-256 against the base before rebuilding. The digest check catches
divergent copies with the same generation. Only this path advances a
generation. Public `save` may refresh an existing snapshot only when the
contents match. Public `save_new` and CLI import require an absent destination.

Use a persistent sibling lock file, for example `books.yax.lock`. Locking
the snapshot inode would stop protecting the path after replacement.
Never unlink the lock file. Require a single canonical database path,
reject symlink and hard-link aliases for writes, and restrict access to
cooperating processes. All replacement paths, including CLI import and
export, must respect the lock and refuse unrelated overwrites of managed
databases. Older binaries and external writers must have no write access.

For first creation, acquire the destination lock before
checking that the path is absent. Publish with an atomic no-replace rename. A fresh import starts at
generation 1. Copies preserve their generation. A pre-existing destination is a conflict. A crash
before durable publication may leave no database. Only an explicit create
request may initialize an absent path.

1. Capture the base UUID and generation with the read snapshot. Stage
   changes privately against stable IDs. Acquire an exclusive OS lock
   before publication and hold it through directory sync. Reopen the
   current snapshot under the lock and complete the recovery checks below.
   Reject a different UUID or generation as a conflict. Never replay a
   stale batch automatically.
2. Resolve targets, reject missing nodes, cycles and overlapping destructive
   edits, then apply the entire batch privately. Check XML names, namespaces,
   unique expanded attributes, one root, depth and all field limits. Rebuild
   PRE distances, sizes, attribute counts, prefix positions and blob offsets.
   Keep caches and XPath sessions attached to the original snapshot.
3. Increment the generation with checked arithmetic. Create a private,
   exclusive temporary file in the same directory. Stream all sections and
   the digest, flush userspace buffers, sync the file, and validate it using
   the ordinary snapshot reader. Preserve required access restrictions.
4. Atomically rename the candidate over the live path. This publishes the
   generation. Sync the parent directory before acknowledging success or
   returning newly allocated IDs. Release the lock. Never modify, truncate,
   or reuse the previous inode.
5. On failure before publication discard only this transaction's temporary
   file. If publication may have happened, return **outcome unknown** with
   the database UUID, base generation (if any), proposed generation,
   and candidate digest. Do not roll
   back by overwriting the path or retry the edits blindly.

## Readers and recovery

New managed readers acquire a shared lock before opening the live file.
After acquiring the lock, sync the directory before exposing a generation
that may have been left by a crashed writer. Fail closed if sync fails.
Pin the opened file handle or mapping before releasing the lock. Validate
and read that same inode. Existing readers retain the old generation
without blocking commits. The next writer performs the same directory
sync and validation under its exclusive lock before proceeding.

| Interruption | Recovery action |
| --- | --- |
| Before rename, including a fully synced candidate | Use the live file. Never promote a temporary file. |
| After rename, before directory sync | After restart accept only a valid live generation, old or new. Sync the directory before use. |
| After directory sync, before acknowledgement | The new generation is durable. Match the candidate digest before reporting success. |
| Missing, truncated, or invalid live file | Return an error. Preserve evidence and require explicit restore from a verified backup. |

Each destination reserves one `.yax-tmp-` name derived from the lock inode
and raw destination basename. A reader that finds it tries to acquire the
exclusive lock, reopens and validates the live snapshot, then removes the
orphan and syncs the directory. Contention defers cleanup. A missing or
invalid live file leaves the candidate untouched. An explicit new creation
can discard an interrupted first attempt. Writers also clean up before
staging a new snapshot or XML export. Cleanup requires a single-link regular
file with private permissions owned by the lock owner. Older random names
cannot be attributed safely and are left alone.

Compare the live UUID, generation, and digest with the outcome token.
An exact candidate match confirms the commit. If the live file still
matches the base, the batch did not commit. If a later generation
has already superseded the candidate, the current snapshot alone cannot
resolve the outcome. Require application reconciliation. Exactly-once
retries and historical rollback are outside this design.

## Verification

Run `cargo test process_death_at_commit_boundaries` to kill a child writer
with SIGKILL during creation, edit replacement and XQuery replacement. Checkpoints cover
the locked destination, empty candidate, body without digest, flush, file
sync, validation, rename and directory sync before acknowledgement.
The parent checks lock release, recovery, cleanup and retry behavior.

The lock tests cover shared/exclusive exclusion, a stable lock inode,
two private writers racing from the same base, competing CLI imports,
divergent copies, aliases, and a mapped reader and XPath session spanning
replacement. Injected preparation and post-rename sync failures check the
old file and the uncertain outcome token respectively. No power-loss
guarantee has been verified on physical hardware.

## Release gates

- Test both readers, malformed metadata, duplicate IDs, digest
  failures, and counter and generation exhaustion. Recompute digests in
  structural corruption tests so validation reaches the intended checks.
- Model random edit sequences against a reference tree. Verify surviving
  references, deleted IDs, XML round trips, and indexed versus scanned
  results after each reopen.
- Race two writers from the same base. Exactly one commits. Keep a mapped
  reader and query session alive across replacement and verify old and new
  results independently.
- Inject short writes, disk full, sync errors, rename errors, and process
  death at every commit boundary. Check the recovery matrix, including
  first creation and lost acknowledgements. Exercise power loss separately
  on the supported filesystem. Killing a process leaves OS caches intact.
- Keep edits experimental until physical power-loss testing is complete.

### Automated coverage

The suite passed on Linux with Btrfs scratch files. To repeat it, set
`TMPDIR` to a private directory on the filesystem under test and run
`cargo test --locked`. Check the mount with `df -T "$TMPDIR"` first.

Three deterministic seeds exercise 300 commits across insert, replace,
delete, move, rename and attribute updates. After every commit the owned
and mapped readers check the ordered reference tree, surviving and retired
IDs, allocation counters, XML export and reimport, and name and attribute
value indexes against scans. Fault tests cover interrupted and short writes,
disk full, candidate sync, rename and directory sync. These are injected
failures or controlled filesystem errors.

### Outstanding physical power-loss gate

Use a disposable machine with isolated storage and an independent controller.
Record kernel, filesystem, mount options, device and write-cache settings.
Keep expected base and candidate bytes on the controller. Instrument a
test writer to signal each checkpoint to the controller and wait for a
power cut. Include first creation, replacement and a cut after acknowledgement.

After each cold boot, inspect the live bytes before cleanup. Before rename
require the base or an absent first creation. Between rename and directory
sync allow either complete state. After successful directory sync require
the candidate. Verify both readers, identity, digest, lock reuse and retry
behavior. Reject torn files, lost acknowledged commits and promoted orphans.
Record repeated results per configuration before declaring edits production-ready.
