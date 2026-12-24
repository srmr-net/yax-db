#[path = "../tests/support/xee.rs"]
mod xee;
use std::{env, fmt::Write, fs, hint::black_box, time::Instant};
use yax_db::{Document, NameKind, Value};

const SAMPLES: usize = 9;

#[derive(Clone, Copy, Debug)]
enum Workload {
    Text,
    Attributes,
}

impl Workload {
    fn generate(self, rows: usize) -> String {
        let mut xml = String::from("<items>");
        for id in 0..rows {
            write!(xml, r#"<item id="{id}""#).unwrap();
            match self {
                Self::Text => {
                    xml.push('>');
                    if id % 4 == 0 {
                        xml.push_str("short café");
                    } else {
                        for _ in 0..4 {
                            xml.push_str("Long UTF-8 text with café, mixed punctuation &amp; escaped markup &lt;here&gt;. ");
                        }
                    }
                    xml.push_str("</item>");
                }
                Self::Attributes => {
                    write!(xml,r#" code="A{id}" status="active" lang="en" group="{}" price="19.95" stock="42" updated="2026-01-01T12:00:00Z"/>"#,id%100).unwrap();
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
    let mut times = [0.0; SAMPLES];
    for elapsed in &mut times {
        let start = Instant::now();
        let result = black_box(run());
        *elapsed = start.elapsed().as_secs_f64() * 1000.0;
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
            let batch = (1_000_000 / work.max(1)).clamp(1, 10_000);
            median_ms(
                || {
                    for _ in 0..batch {
                        black_box(run());
                    }
                },
                |_| {},
            ) * 1000.0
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

fn benchmark(workload: Workload, rows: usize) {
    let xml = workload.generate(rows);
    let doc = Document::from_xml(&xml).unwrap();
    let records = doc.table().records();
    let nodes = records.len();
    let expected = match workload {
        Workload::Text => 3,
        Workload::Attributes => 9,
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
    let bytes = snapshot_size(&doc).unwrap();
    let ms = median_ms(
        || Document::from_xml(black_box(&xml)).unwrap(),
        |d| assert_eq!(d.table().records().len(), nodes),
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
    let check = |result: &Vec<String>| assert_eq!(result.as_slice(), std::slice::from_ref(&id));
    let native_once = median_ms(|| doc.query(black_box(&lookup)).unwrap(), check);
    let first = median_ms(
        || {
            let mut session = doc.queries();
            let result = session.query(black_box(&lookup)).unwrap();
            (session, result)
        },
        |(_, result)| check(result),
    );
    let mut session = doc.queries();
    check(&session.query(&lookup).unwrap());
    let native = median_ms(
        || {
            for _ in 0..1000 {
                black_box(session.query(black_box(&lookup)).unwrap());
            }
        },
        |_| {},
    ) / 1000.0;
    println!(
        "  ID lookup: one-shot {native_once:.3} ms, first indexed {first:.3} ms, reused {:.3} us",
        native * 1000.0
    );
    let once = median_ms(
        || xee::Reference::new(&doc).query(black_box(&lookup)).unwrap(),
        check,
    );
    let mut xp = xee::Reference::new(&doc);
    let reused = median_ms(|| xp.query(black_box(&lookup)).unwrap(), check);
    let count = rows.to_string();
    let native_count = median_ms(
        || session.query(black_box("count(/items/item)")).unwrap(),
        |result| assert_eq!(result.as_slice(), std::slice::from_ref(&count)),
    );
    println!("  native count (reused) {native_count:.3} ms");
    let scan = median_ms(
        || xp.query(black_box("count(/items/item)")).unwrap(),
        |result| assert_eq!(result.as_slice(), std::slice::from_ref(&count)),
    );
    println!(
        "  Xee lookup (fresh) {once:.3} ms, lookup (reused) {reused:.3} ms, count (reused) {scan:.3} ms"
    );
}

fn main() {
    let rows = env::var("YAX_BENCH_ROWS")
        .map(|s| s.parse().expect("invalid YAX_BENCH_ROWS"))
        .unwrap_or(if cfg!(debug_assertions) { 100 } else { 10_000 });
    assert!(rows > 0);
    println!("{rows} items per fixture, median of {SAMPLES} samples after one warm-up");
    for workload in [Workload::Text, Workload::Attributes] {
        benchmark(workload, rows);
    }
}
