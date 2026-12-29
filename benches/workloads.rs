use std::{env, fmt::Write, fs, hint::black_box, time::Instant};
use yax_db::{Document, NameKind, Value};

const SAMPLES: usize = 9;
const SHORT_TEXT_INTERVAL: usize = 4;
const LONG_TEXT_REPEATS: usize = 4;
const ZERO_MS: f64 = 0.0;
const MS_PER_SECOND: f64 = 1000.0;
const US_PER_MS: f64 = 1000.0;
const TARGET_LOOKUP_WORK: usize = 1_000_000;
const MAX_LOOKUP_BATCH: usize = 10_000;
const TEXT_NODES_PER_ROW: usize = 3;
const ATTRIBUTE_NODES_PER_ROW: usize = 9;
const REUSED_QUERY_ITERS: usize = 1000;
const DEBUG_DEFAULT_ROWS: usize = 100;
const RELEASE_DEFAULT_ROWS: usize = 10_000;

#[derive(Clone, Copy, Debug)]
enum Workload {
    Text,
    Attributes,
}

impl Workload {
    fn generate(self, rows: usize) -> String {
        let mut xml = String::from("<items>");
        for id in 0..rows {
            let _ = write!(xml, r#"<item id="{id}""#);
            match self {
                Self::Text => {
                    xml.push('>');
                    if id % SHORT_TEXT_INTERVAL == 0 {
                        xml.push_str("short café");
                    } else {
                        for _ in 0..LONG_TEXT_REPEATS {
                            xml.push_str("Long UTF-8 text with café, mixed punctuation &amp; escaped markup &lt;here&gt;. ");
                        }
                    }
                    xml.push_str("</item>");
                }
                Self::Attributes => {
                    let _ = write!(
                        xml,
                        r#" code="A{id}" status="active" lang="en" group="{}" price="19.95" stock="42" updated="2026-01-01T12:00:00Z"/>"#,
                        id % 100
                    );
                }
            }
        }
        xml.push_str("</items>");
        xml
    }
}

// Warm up once. Keep verification and destruction of the returned result
// outside the timed interval.
fn median_ms<T>(mut run: impl FnMut() -> T, check: impl Fn(&T)) -> f64 {
    check(&run());
    let mut times = [ZERO_MS; SAMPLES];
    for elapsed in &mut times {
        let start = Instant::now();
        let result = black_box(run());
        *elapsed = start.elapsed().as_secs_f64() * MS_PER_SECOND;
        check(&result);
    }
    times.sort_by(f64::total_cmp);
    times[SAMPLES / 2]
}

fn snapshot_size(doc: &Document) -> std::io::Result<u64> {
    let dir = env::temp_dir().join(format!("yax-bench-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let path = dir.join("fixture.yax");
    let result = doc
        .save(&path)
        .and_then(|()| fs::metadata(&path))
        .map(|m| m.len());
    let _ = fs::remove_file(path);
    fs::remove_dir_all(dir)?;
    result
}

// Materialize the same Vec on both paths. Batch fast lookups to amortize
// timer overhead and verify the complete ordered result before measuring.
fn name_lookups(doc: &Document, rows: usize) {
    use NameKind::{Attribute, Element};
    let build = median_ms(
        || black_box(doc).name_index(),
        |idx| {
            assert_eq!(idx.lookup(Element, "", "item").len(), rows);
        },
    );
    let index = doc.name_index();
    println!("  index build {:.2} us", build * 1000.0);
    for (kind, local, expected) in [
        (Element, "item", rows),
        (Attribute, "id", rows),
        (Element, "items", 1),
        (Attribute, "item", 0),
    ] {
        let scan = || {
            doc.scan_name(kind, "", black_box(local))
                .collect::<Vec<_>>()
        };
        let indexed = || index.lookup(kind, "", black_box(local)).collect::<Vec<_>>();
        let positions = scan();
        assert_eq!(positions.len(), expected);
        assert_eq!(positions, indexed());
        let measure = |run: &dyn Fn() -> Vec<usize>, work: usize| {
            let batch = (TARGET_LOOKUP_WORK / work.max(1)).clamp(1, MAX_LOOKUP_BATCH);
            median_ms(
                || {
                    for _ in 0..batch {
                        black_box(run());
                    }
                },
                |_| {},
            ) * US_PER_MS
                / batch as f64
        };
        let sequential = measure(&scan, doc.table().records().len());
        let indexed = measure(&indexed, expected);
        println!(
            "  {kind:?} {local} ({expected} matches): scan {sequential:.3} us, indexed {indexed:.3} us, {:.1}x",
            sequential / indexed
        );
    }
}

fn benchmark(workload: Workload, rows: usize) -> Result<(), Box<dyn std::error::Error>> {
    let xml = workload.generate(rows);
    let doc = Document::from_xml(&xml)?;
    let records = doc.table().records();
    let nodes = records.len();
    let expected = match workload {
        Workload::Text => TEXT_NODES_PER_ROW,
        Workload::Attributes => ATTRIBUTE_NODES_PER_ROW,
    };
    assert_eq!(nodes, 2 + rows * expected);
    let mut inline = 0;
    let mut external = 0;
    for v in records.iter().filter_map(|n| n.value()) {
        match v {
            Value::Inline(_) => inline += 1usize,
            Value::External { .. } => external += 1usize,
        }
    }
    assert_eq!(inline + external, nodes - rows - 2);
    let bytes = snapshot_size(&doc)?;
    let ms = median_ms(
        || Document::from_xml(black_box(&xml)).ok(),
        |d| assert_eq!(d.as_ref().map(|d| d.table().records().len()), Some(nodes)),
    );
    println!(
        "{workload:?}: xml={} B, nodes={nodes}, snapshot={bytes} B ({:.2} B/node), inline={inline}/{} ({:.2}%)",
        xml.len(),
        bytes as f64 / nodes as f64,
        inline + external,
        100.0 * inline as f64 / (inline + external) as f64
    );
    println!(
        "  import {ms:.3} ms, {:.2} MiB/s, {:.0} nodes/s",
        xml.len() as f64 * 1000.0 / (1048576.0 * ms),
        nodes as f64 * 1000.0 / ms
    );
    name_lookups(&doc, rows);
    let id = (rows / 2).to_string();
    let lookup = format!("/items/item[@id='{id}']/@id");
    let check = |result: &Option<Vec<String>>| {
        assert_eq!(result.as_deref(), Some(std::slice::from_ref(&id)))
    };
    let native_once = median_ms(|| doc.query(black_box(&lookup)).ok(), check);
    let first = median_ms(
        || {
            let mut session = doc.queries();
            let result = session.query(black_box(&lookup)).ok();
            (session, result)
        },
        |(_, result)| check(result),
    );
    let mut session = doc.queries();
    check(&Some(session.query(&lookup)?));
    let native = median_ms(
        || {
            for _ in 0..REUSED_QUERY_ITERS {
                let _ = black_box(session.query(black_box(&lookup)));
            }
        },
        |_| {},
    ) / REUSED_QUERY_ITERS as f64;
    println!(
        "  ID lookup: one-shot {native_once:.3} ms, first indexed {first:.3} ms, reused {:.3} us",
        native * 1000.0
    );
    let count = rows.to_string();
    let native_count = median_ms(
        || session.query(black_box("count(/items/item)")).ok(),
        |result| assert_eq!(result.as_deref(), Some(std::slice::from_ref(&count))),
    );
    println!("  native count (reused) {native_count:.3} ms");
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rows = match env::var("YAX_BENCH_ROWS") {
        Ok(s) => s.parse()?,
        Err(_) if cfg!(debug_assertions) => DEBUG_DEFAULT_ROWS,
        Err(_) => RELEASE_DEFAULT_ROWS,
    };
    assert!(rows > 0);
    println!("{rows} items per fixture, median of {SAMPLES} samples after one warm-up");
    for workload in [Workload::Text, Workload::Attributes] {
        benchmark(workload, rows)?;
    }
    Ok(())
}
