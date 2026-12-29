//! Each workload runs in a fresh process so peak RSS is independent.
use std::{env, fs, process::Command, time::Instant};
use yax_db::query::{DynamicContext, Query};

const SHIFTED_SUM_OFFSET: u128 = 3;

fn main() {
    let n: u64 = env::var("YAX_STREAM_ITEMS")
        .unwrap_or_else(|_| "500000".into())
        .parse()
        .unwrap();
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
        let (label, expr, expected) = &cases[which.parse::<usize>().unwrap()];
        let q = Query::xpath(expr).unwrap();
        let ctx = DynamicContext::default();
        let start = Instant::now();
        let result = q.evaluate(&ctx).unwrap();
        let elapsed = start.elapsed().as_secs_f64();
        assert_eq!(result.len(), 1);
        assert_eq!(&result[0].string_value(), expected);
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
    } else {
        for i in 0..cases.len() {
            assert!(
                Command::new(env::current_exe().unwrap())
                    .env("YAX_STREAM_CASE", i.to_string())
                    .status()
                    .unwrap()
                    .success()
            );
        }
    }
}
