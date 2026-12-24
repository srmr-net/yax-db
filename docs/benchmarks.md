# XML workload benchmarks

Run `cargo bench --locked --bench workloads` from the repository root.
Set `YAX_BENCH_ROWS=1000` for a smaller run. The benchmark generates the
XML in memory and removes its temporary snapshots. No downloads or input
files are required once the Cargo dependencies are installed.

## Method

Both fixtures contain 10,000 sibling `item` elements with sequential
zero-based IDs. They hold the same number of items, with different input
sizes and record counts.

- **Text** gives each item one ID attribute and one text node. Every fourth
  value is short. The rest repeat a UTF-8 sentence with escaped XML four times.
- **Attributes** gives each empty item eight attributes. Seven fit inline
  and one holds a 20-byte timestamp.

Each timing is the median of nine samples after one untimed warm-up.
The harness checks record counts and query results outside the timer.

- **Import** times `Document::from_xml` on a resident UTF-8 string. It excludes
  fixture generation, filesystem I/O, snapshot writing, and document disposal.
  MiB/s uses the original XML byte count divided by 1,048,576 and elapsed seconds.
- **Bytes per node** divides the complete snapshot size by the number of
  records, including the document and root. It includes names, headers, and
  external values. This metric measures disk space, not process memory.
- **Inline hit rate** counts inline values divided by all inline and external
  values. Structural nodes are excluded.
- **Lookup** evaluates `/items/item[@id='5000']/@id` for the default size.
  The ID tracks the midpoint when the size changes. Fresh Xee calls now
  export XML and parse it into an Xee tree. Historical numbers below used
  direct tree construction. Reused calls share one Xee tree. Both include expression compilation,
  execution, and string conversion. **Count** runs `count(/items/item)` in
  the reused session. Snapshot open time is excluded.

## Native XPath checkpoint at `108afe0`

These release measurements use the default 10,000-item fixtures on an
Intel Core i3-8100 with Rust 1.100.1. The conformance jobs finished before
timing began. Native session timings use `Document::queries()`. They exclude
the independent snapshot copy made by `Document::xpath()`.

| Metric | Text-heavy | Attribute-heavy |
| --- | ---: | ---: |
| Import time | 20.456 ms | 29.126 ms |
| Import throughput | 125.24 MiB/s | 40.17 MiB/s |
| Nodes per second | 1,466,682 | 3,090,144 |
| Snapshot bytes/node | 103.00 | 34.22 |
| Inline hit rate | 62.50% | 87.50% |
| Name index build | 62.76 µs | 260.10 µs |
| Native one-shot ID lookup | 201 µs | 401 µs |
| Native first indexed ID lookup | 766 µs | 1,015 µs |
| Native reused ID lookup | 0.583 µs | 0.639 µs |
| Native reused count | 44 µs | 42 µs |
| Xee fresh ID lookup including export and parse | 55.535 ms | 83.777 ms |
| Xee reused ID lookup | 12.567 ms | 17.329 ms |
| Xee reused count | 4.507 ms | 4.838 ms |

The fresh Xee setup changed, so its timings cannot be compared directly
with the historical baseline. Storage size and inline rates stayed unchanged.

| Name lookup | Text scan / indexed (µs) | Attributes scan / indexed (µs) |
| --- | ---: | ---: |
| Element `item` | 96.411 / 2.237 | 382.504 / 2.320 |
| Attribute `id` | 95.971 / 2.314 | 499.408 / 2.347 |
| Element `items` | 72.805 / 0.057 | 365.769 / 0.059 |
| Attribute `item` | 83.903 / 0.047 | 455.720 / 0.048 |

[Streaming](#streaming-query-execution) medians over three runs are in
million input items per second / peak RSS in MiB.

| Workload | 500k | 2M |
| --- | ---: | ---: |
| Direct sum | 2.73 / 7.78 | 2.74 / 7.72 |
| Single-use binding | 2.73 / 7.81 | 2.74 / 7.85 |
| Replayed binding | 2.19 / 34.52 | 2.18 / 114.56 |
| Scalar comparison | 2.61 / 7.72 | 2.61 / 7.74 |

## Local baseline

Optimized Cargo bench profile, Rust 1.100.1, Intel Core i3-8100 at 3.60 GHz.
These are measurements from one machine and fixture mix. Use the same
row count and machine when comparing changes.

| Metric | Text-heavy | Attribute-heavy |
| --- | ---: | ---: |
| Input XML bytes | 2,686,405 | 1,226,795 |
| Nodes | 30,002 | 90,002 |
| Snapshot bytes | 3,090,195 | 3,080,287 |
| Snapshot bytes/node | 103.00 | 34.22 |
| Inline values | 12,500 / 20,000 | 70,000 / 80,000 |
| Inline hit rate | 62.50% | 87.50% |
| Import time | 20.729 ms | 28.804 ms |
| Import MiB/s | 123.59 | 40.62 |
| Import nodes/s | 1,447,344 | 3,124,649 |
| Xee fresh lookup | 19.186 ms | 38.392 ms |
| Xee reused lookup | 12.657 ms | 17.520 ms |
| Xee reused count | 4.529 ms | 4.995 ms |

The attribute fixture produces three times as many records from less than
half the input bytes. This explains why its throughput ranks higher in
nodes/s and lower in MiB/s. Its snapshot averages just over 32 bytes per
node because only timestamps spill into the blob store. Reusing the Xee
tree reduced median lookup latency by 34% for text and 54% for attributes.

## Name index versus sequential scans

The same benchmark command runs the comparison below. Both paths resolve
the expanded name through the dictionary and collect matching preorder
positions into a fresh vector. The harness compares every position in order
before timing. It batches calls to reduce timer overhead and reports the
median per-call time across nine batches. These measurements include result
allocation and disposal. They exclude index construction and XPath.

| Fixture | Lookup | Matches | Scan (µs) | Indexed (µs) |
| --- | --- | ---: | ---: | ---: |
| Text | Element `item` | 10,000 | 94.692 | 2.333 |
| Text | Attribute `id` | 10,000 | 118.006 | 2.313 |
| Text | Element `items` | 1 | 81.135 | 0.056 |
| Text | Attribute `item` | 0 | 81.337 | 0.045 |
| Attributes | Element `item` | 10,000 | 427.818 | 2.358 |
| Attributes | Attribute `id` | 10,000 | 358.267 | 2.405 |
| Attributes | Element `items` | 1 | 319.272 | 0.057 |
| Attributes | Attribute `item` | 0 | 442.592 | 0.045 |

Index construction took **75.38 µs** for 30,002 text-heavy records and
**505.27 µs** for 90,002 attribute-heavy records. On the attribute fixture,
a single scan for `item` was cheaper than building the index. Two such
lookups covered the build cost. For the zero-match case, `item` exists
only as an element. A name absent from the dictionary altogether lets
both implementations return immediately.

## Native XPath versus Xee before attribute value indexing

Same-run medians in milliseconds for 10,000 items per fixture. The lookup
is `/items/item[@id='5000']/@id` and the count is `count(/items/item)`.
Fresh native calls include building the index. Reused sessions retain
the index or Xee tree. Both paths check the returned values.

| Fixture | Query | Native (ms) | Xee (ms) |
| --- | --- | ---: | ---: |
| Text | Xee fresh lookup | 0.312 | 18.573 |
| Text | Xee reused lookup | 0.233 | 12.542 |
| Text | Xee reused count | 0.033 | 4.667 |
| Attributes | Xee fresh lookup | 0.816 | 37.493 |
| Attributes | Xee reused lookup | 0.338 | 16.989 |
| Attributes | Xee reused count | 0.043 | 4.819 |

This baseline used the name index to find candidate elements and checked
their attributes individually.

## Attribute value index

The harness now separates the one-shot scan, the first query in a new
session, and a repeated lookup on a populated index. These are timings
for the same midpoint ID query on 10,000 items, including XPath parsing
and string conversion. All times below are in microseconds.

| Fixture | One-shot | First indexed | Reused before | Reused now |
| --- | ---: | ---: | ---: | ---: |
| Text | 183 | 745 | 237 | 0.580 |
| Attributes | 371 | 970 | 338 | 0.616 |

The first indexed call builds both indexes. The one-shot call builds
only the name index. Reused timings after indexing are medians of nine
batches of 1,000 calls each, including result disposal. The before column
comes from a separate pre-change run with individual calls. The speedup
also includes reading the selected element’s attributes directly for
the final `/@id` step. Common values with many matches will cost more.

## Streaming query execution

Run the four workloads in release mode. Use the second command to exceed
the one-million-item limit for collecting a stream into a vector.

```sh
cargo bench --locked -p yax-db --bench streaming
YAX_STREAM_ITEMS=2000000 cargo bench --locked -p yax-db --bench streaming
```

Each workload runs in a fresh process. The benchmark compiles the query
before timing evaluation, verifies the result and reads peak resident
memory from Linux `/proc/self/status` (`VmHWM`). Peak RSS includes process
startup and compilation. Other platforms report memory as unavailable.

All four workloads compute `for $i in 1 to $n return $i + 1`. The first
sums the values directly. The next two bind them with `let` and evaluate
`sum($x)` or `sum($x) + count($x)`. The comparison checks equality with
the final value, forcing a full traversal. Throughput counts original
input items once, even when the workload reads the binding twice.

The table shows local medians of three runs per workload with the same
harness on commit `537a5d2` and the streaming implementation. Each cell
gives **million input items per second / peak RSS in MiB**.

| Workload | Before, 500k | Streaming, 500k | Streaming, 2M |
| --- | ---: | ---: | ---: |
| Direct sum | 2.51 / 60.80 | 2.83 / 7.40 | 2.83 / 7.40 |
| Single-use binding | 2.20 / 87.58 | 2.84 / 7.40 | 2.84 / 7.42 |
| Replayed binding | 2.01 / 87.77 | 2.23 / 34.09 | 2.24 / 114.21 |
| Scalar comparison | 2.62 / 34.14 | 2.70 / 7.32 | 2.69 / 7.27 |

Quadrupling the input kept peak RSS below 8 MiB for the direct sum,
single-use binding and scalar comparison. The replayed binding retained
the full sequence for the second read. These measurements are specific
to the workloads and machine, especially the small timing differences.
