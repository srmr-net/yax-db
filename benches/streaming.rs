//! Each workload runs in a fresh process so peak RSS is independent.
use std::io::{self, BufReader, Read, Write};
use std::{env, fs, process::Command, time::Instant};
use yax_db::query::{DynamicContext, Query};
use yax_db::xslt::{Compiler, Options};

#[derive(Default)]
struct Count(u64);
impl Write for Count {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0 += data.len() as u64;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn xslt(n: u64, writer: bool) -> Result<(), Box<dyn std::error::Error>> {
    let style = r#"<x:stylesheet xmlns:x="http://www.w3.org/1999/XSL/Transform" version="3.0">
      <x:template match="/"><out><x:for-each select="r/a"><v><x:value-of select="."/></v></x:for-each></out></x:template>
    </x:stylesheet>"#;
    let exe = Compiler::compile(style)?;
    assert!(exe.streams_input(&Options::default()));
    // Reuse one record. Neither the input generator nor the byte counter
    // retains a collection proportional to the number of rows.
    struct Rows(usize);
    impl Read for Rows {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let bytes = b"<a>12345678</a>";
            for b in buf.iter_mut() {
                *b = bytes[self.0];
                self.0 = (self.0 + 1) % bytes.len();
            }
            Ok(buf.len())
        }
    }
    let rows = Rows(0).take(n * 15);
    let input = BufReader::new(b"<r>".as_slice().chain(rows).chain(b"</r>".as_slice()));
    let mut output = Count::default();
    let start = Instant::now();
    if writer {
        exe.transform_reader_into(input, Options::default(), &mut output)?;
    } else {
        exe.transform_reader(input, Options::default())?
            .write_xml(&mut output)?;
    }
    assert_eq!(output.0, 11 + n * 15);
    report(
        if writer { "xslt-writer" } else { "xslt-tree" },
        n,
        start.elapsed().as_secs_f64(),
    );
    Ok(())
}

const SHIFTED_SUM_OFFSET: u128 = 3;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let n: u64 = env::var("YAX_STREAM_ITEMS")
        .unwrap_or_else(|_| "500000".into())
        .parse()?;
    assert!(n > 0);
    let source = format!("(for $i in 1 to {n} return $i + 1)");
    let sum = n as u128 * (n as u128 + SHIFTED_SUM_OFFSET) / 2;
    let cases = [
        ("sum", format!("sum({source})"), sum.to_string()),
        (
            "single-use",
            format!("let $x := {source} return sum($x)"),
            sum.to_string(),
        ),
        (
            "replayed",
            format!("let $x := {source} return sum($x) + count($x)"),
            (sum + n as u128).to_string(),
        ),
        ("comparison", format!("{source} = {}", n + 1), "true".into()),
    ];
    if let Ok(which) = env::var("YAX_STREAM_CASE") {
        if matches!(which.as_str(), "xslt-writer" | "xslt-tree") {
            return xslt(n, which == "xslt-writer");
        }
        let (label, expr, expected) = &cases[which.parse::<usize>()?];
        let q = Query::xpath(expr)?;
        let ctx = DynamicContext::default();
        let start = Instant::now();
        let result = q.evaluate(&ctx)?;
        let elapsed = start.elapsed().as_secs_f64();
        assert_eq!(result.len(), 1);
        assert_eq!(&result[0].string_value(), expected);
        report(label, n, elapsed);
    } else {
        for i in (0..cases.len())
            .map(|i| i.to_string())
            .chain(["xslt-writer".to_owned(), "xslt-tree".to_owned()])
        {
            assert!(
                Command::new(env::current_exe()?)
                    .env("YAX_STREAM_CASE", i)
                    .status()?
                    .success()
            );
        }
    }
    Ok(())
}

fn report(label: &str, n: u64, elapsed: f64) {
    let peak = fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("VmHWM:").map(|v| v.trim().to_owned()))
        })
        .unwrap_or_else(|| "unavailable".into());
    println!(
        "{label:12} {n} input items, {elapsed:.3} s, {:.0} items/s, peak RSS {peak}",
        n as f64 / elapsed
    );
}
