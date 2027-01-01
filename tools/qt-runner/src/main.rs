//! Native QT catalog runner.
mod assertions;
mod catalog;
mod defects;
mod execute;
mod xslt;
use catalog::Element;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};
use yax_db::query::Language;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Check<T> = std::result::Result<T, (&'static str, String)>;

const HELP: &str =
    "qt-runner [--suite qt3|qt4|xslt30] [--language xpath31|xquery31|xquf30|xslt30] [--scan]
          [--xslt-native | --xslt-processor PROGRAM] [--xslt-feature NAME]...
          [--set NAME] [--case NAME] [--report FILE]
          [--write-baseline FILE | --compare-baseline FILE]";
#[derive(Default)]
struct Options {
    suite: String,
    profile: String,
    scan: bool,
    native: bool,
    processor: Option<String>,
    features: std::collections::BTreeSet<String>,
    set: Option<String>,
    case: Option<String>,
    report: Option<String>,
    write: Option<String>,
    compare: Option<String>,
}
impl Options {
    fn parse() -> Result<Self> {
        let mut opt = Self {
            suite: "qt3".into(),

            ..Self::default()
        };
        let mut args = env::args().skip(1);
        while let Some(key) = args.next() {
            let mut value = || args.next().ok_or("missing option value");
            match key.as_str() {
                "--suite" => opt.suite = value()?,
                "--language" => opt.profile = value()?,
                "--xslt-native" => opt.native = true,
                "--xslt-processor" => opt.processor = Some(value()?),
                "--xslt-feature" => {
                    opt.features.insert(value()?);
                }
                "--set" => opt.set = Some(value()?),
                "--case" => opt.case = Some(value()?),
                "--report" => opt.report = Some(value()?),
                "--write-baseline" => opt.write = Some(value()?),
                "--compare-baseline" => opt.compare = Some(value()?),
                "--scan" => opt.scan = true,
                "-h" | "--help" => {
                    println!("{HELP}");
                    std::process::exit(0)
                }
                _ => return Err(format!("unknown flag {key}\n{HELP}").into()),
            }
        }
        if opt.profile.is_empty() {
            opt.profile = if opt.suite == "xslt30" {
                "xslt30"
            } else {
                "xpath31"
            }
            .into();
        }
        if !matches!(opt.suite.as_str(), "qt3" | "qt4" | "xslt30")
            || (opt.suite == "xslt30") != (opt.profile == "xslt30")
            || (opt.native && (opt.suite != "xslt30" || opt.processor.is_some()))
            || (opt.processor.is_some() && opt.suite != "xslt30")
            || (!opt.features.is_empty()
                && opt.processor.is_none()
                && !(opt.native && opt.features.iter().all(|f| f == "streaming")))
            || (opt.write.is_some() && opt.compare.is_some())
            || (opt.report.is_some() && (opt.report == opt.compare || opt.report == opt.write))
        {
            return Err(HELP.into());
        }
        if opt.native {
            opt.features.insert("XPath_3.1".into());
            opt.features.insert("schema_aware".into());
            opt.features.insert("dynamic_evaluation".into());
            opt.features.insert("serialization".into());
        }
        if let Some(program) = &mut opt.processor {
            let path = Path::new(program).canonicalize()?;
            if !path.is_file() {
                return Err(format!("expected a processor executable path, got {program}").into());
            }
            *program = path.to_str().ok_or("non-UTF8 processor path")?.to_owned();
        }
        Ok(opt)
    }
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").current_dir(dir).args(args).output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_string())
}

fn save(path: &str, doc: &Value) -> Result<()> {
    fs::write(path, serde_json::to_string_pretty(doc)? + "\n")?;
    Ok(())
}

// Passing the assertion on a materialized tree is not a streaming pass.
fn streaming_pass(row: &Value) -> Result<&'static str> {
    match (row["streamed"] == true, row["phase"].as_str()) {
        (true, Some("assert")) => Ok("reader"),
        (true, Some("transform")) => Ok("reader_error"),
        (true, Some("serialize")) => Ok("serialization_error"),
        (false, Some("compile")) if row["diagnostic"]["code"].is_string() => Ok("static_error"),
        _ => Err("missing streaming execution evidence".into()),
    }
}

fn main() -> Result<()> {
    let opt = Options::parse()?;
    let xslt = opt.suite == "xslt30";
    let inventory = xslt && !opt.native && opt.processor.is_none();
    let lang = match opt.profile.as_str() {
        "xslt30" => Language::XPath,
        "xpath31" => Language::XPath,
        "xquery31" => Language::XQuery,
        "xquf30" if opt.suite == "qt4" => Language::XQuery,
        _ => return Err(HELP.into()),
    };
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    let root = repo.join("tests/suites").join(&opt.suite);
    if !root.join("catalog.xml").exists() {
        return Err("missing catalog; run git submodule update --init --recursive".into());
    }
    let revision = git(&root, &["rev-parse", "HEAD"])?;
    if !git(&root, &["status", "--porcelain"])?.is_empty() {
        return Err("test suite has local changes".into());
    }
    let load = |path: &Path, name: &str| {
        if xslt {
            xslt::load(path, name)
        } else {
            Element::load(path, name)
        }
    };
    let catalog = load(&root.join("catalog.xml"), "catalog")?;
    let streaming = xslt && opt.native && opt.features.contains("streaming");
    let mut stream_passes = BTreeMap::new();
    let mut stream_counts = BTreeMap::new();
    let mut inventory_details = BTreeMap::new();
    let mut totals = BTreeMap::<&str, usize>::new();
    let mut rows = BTreeMap::new();
    let mut details = BTreeMap::new();
    let mut ids = Vec::new();
    let mut hash = Sha256::new();
    let mut failures = 0;
    let mut known_count = 0;
    let mut reviews = BTreeMap::new();
    let mut missed = Vec::new();
    let mut reasons = BTreeMap::<String, usize>::new();
    for entry in catalog.named("test-set") {
        let name = entry.get("name");
        let updates = opt.profile == "xquf30";
        if updates && !entry.get("file").starts_with("upd/") {
            continue;
        }
        if opt.set.as_deref().is_some_and(|s| s != name) {
            continue;
        }
        let file = root.join(entry.get("file")).canonicalize()?;
        if !file.starts_with(&root) {
            return Err("test set outside suite".into());
        }
        let tree = load(&file, "test-set")?;
        if xslt && tree.get("name") != name {
            return Err(format!("set name mismatch for {name}").into());
        }
        let set = execute::Set {
            catalog: &catalog,
            root: &root,
            set: &tree,
            dir: file.parent().unwrap(),
            filename: file
                .file_name()
                .unwrap()
                .to_str()
                .ok_or("non-UTF8 catalog path")?,
            lang,
            updates,
            scan: opt.scan,
        };
        let mut codes = String::new();
        for case in tree.named("test-case") {
            let id = case.get("name");
            if opt.case.as_deref().is_some_and(|s| s != id) {
                continue;
            }
            let key = format!("{name}/{id}");
            let review = defects::lookup(&opt.suite, &revision, &key, case);
            let correction = review.as_ref().and_then(defects::Review::expected);
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if xslt {
                    xslt::run(&set, case, &opt, &mut inventory_details)
                } else {
                    set.run(case, correction)
                }
            }))
            .unwrap_or_else(|_| Err(("CRASH", "panic".into())));
            let (status, message) = match outcome {
                Ok(()) => ("PASS", String::new()),
                Err(reason) => reason,
            };
            let known = status == "KNOWN_DEFECT";
            let status = if known {
                known_count += 1;
                "FAIL"
            } else {
                status
            };
            if let Some(review) = &review {
                let record = review.report(known);
                println!(
                    "{} {key} — {} ({})",
                    record["state"].as_str().unwrap(),
                    record["explanation"].as_str().unwrap(),
                    record["upstream"].as_str().unwrap()
                );
                if correction.is_some() && !known {
                    missed.push(key.clone());
                }
                reviews.insert(key.clone(), record);
            }
            if matches!(status, "REJECTED" | "SKIP" | "UNSUPPORTED") {
                let reason = if message.starts_with("unverified error code") {
                    "unverified error code"
                } else if matches!(status, "REJECTED" | "UNSUPPORTED") {
                    message
                        .split_once(": ")
                        .map_or(message.as_str(), |(_, m)| m)
                } else {
                    &message
                };
                *reasons.entry(format!("{status}: {reason}")).or_default() += 1;
            }
            if !known && matches!(status, "FAIL" | "CRASH") {
                failures += 1
            }
            *totals.entry(status).or_default() += 1;
            codes.push(status.chars().next().unwrap());
            if streaming
                && status == "PASS"
                && let Some(row) = inventory_details.get(&key)
                && row["streaming_required"] == true
            {
                let phase = streaming_pass(row).map_err(|e| format!("{key}: {e}"))?;
                *stream_counts.entry(phase).or_insert(0usize) += 1;
                stream_passes.insert(key.clone(), phase);
            }
            hash.update(key.as_bytes());
            hash.update([0]);
            if opt.report.is_some() {
                details.insert(key.clone(), json!({"status":status,"detail":message}));
            }
            if opt.case.is_some() {
                println!("{key}: {status} {message}");
            }
            ids.push(key);
        }
        if (!codes.is_empty() || (xslt && opt.case.is_none()))
            && rows.insert(name.to_string(), codes).is_some()
        {
            return Err(format!("duplicate set {name}").into());
        }
    }
    if ids.is_empty() {
        return Err("no matching cases".into());
    }
    let applicable = ids.len() - totals.get("NA").copied().unwrap_or(0);
    let passed = totals.get("PASS").copied().unwrap_or(0);
    if inventory {
        println!(
            "XSLT 3.0 inventory only (no processor): {} sets, {} cases, {applicable} in scope\n{totals:?}",
            rows.len(),
            ids.len()
        );
    } else {
        println!(
            "{} {}: {} sets, {} cases, {} in scope, {:.2}% passing in scope\n{totals:?}",
            opt.suite,
            opt.profile,
            rows.len(),
            ids.len(),
            applicable,
            100. * passed as f64 / applicable.max(1) as f64
        );
    }
    let implementation_failures = totals.get("FAIL").copied().unwrap_or_default() - known_count;
    println!(
        "Implementation failures = {implementation_failures}, known suite defects = {known_count}"
    );
    let mut meta = json!({"suite":opt.suite,"revision":revision,"profile":opt.profile,"scan":opt.scan,
        "catalog_order_sha256":format!("{:x}",hash.finalize()),"format":1});
    if xslt {
        meta["backend"] = json!(opt.processor.as_deref().unwrap_or(if opt.native {
            "native"
        } else {
            "inventory"
        }));
        meta["features"] = json!(opt.features);
        meta["inventory"] = json!(inventory);
    }
    if streaming {
        meta["format"] = json!(2);
        println!("Streaming passes {stream_counts:?}");
    }
    let mut source = Sha256::new();
    let files = git(
        &repo,
        &[
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            "src",
            "Cargo.toml",
            "build.rs",
            "Cargo.lock",
            "tools/qt-runner/src",
            "tools/qt-runner/Cargo.toml",
        ],
    )?;
    for path in files.lines().collect::<std::collections::BTreeSet<_>>() {
        source.update(path.as_bytes());
        source.update([0]);
        source.update(Sha256::digest(fs::read(repo.join(path))?));
    }
    let mut doc = json!({"config":meta,"base_commit":git(&repo,&["rev-parse","HEAD"])?,
        "source_sha256":format!("{:x}",source.finalize()),"counts":totals,"reasons":reasons,"sets":rows});
    if streaming {
        doc["streaming"] = json!({"counts":stream_counts, "passes":stream_passes});
    }
    if let Some(path) = opt.report {
        let mut report = doc.clone();
        if xslt {
            report["xslt"] = json!(inventory_details);
        }
        report["defects"] = json!(reviews);
        report["failure_summary"] =
            json!({"implementation":implementation_failures,"known_defects":known_count});
        report["cases"] = json!(details);
        save(&path, &report)?;
    }
    if !missed.is_empty() {
        return Err(format!(
            "registered corrections no longer matched: {}",
            missed.join(", ")
        )
        .into());
    }
    if let Some(ref path) = opt.write {
        if (passed == 0 && !inventory)
            || totals.contains_key("CRASH")
            || (streaming && !stream_counts.contains_key("reader"))
            || (inventory && failures > 0)
        {
            return Err("refusing empty or crashed baseline".into());
        }
        save(path, &doc)?;
    }
    if let Some(path) = opt.compare {
        let old: Value = serde_json::from_slice(&fs::read(path)?)?;
        if old["config"] != meta {
            return Err("baseline configuration or catalog differs".into());
        }
        if inventory && (old["sets"] != doc["sets"] || old["reasons"] != doc["reasons"]) {
            return Err("XSLT inventory changed; review the catalog and capability gates".into());
        }
        if streaming && !old["streaming"]["passes"].is_object() {
            return Err("missing streaming baseline evidence".into());
        }
        let mut changes = (0, 0);
        let mut offsets = BTreeMap::<&str, usize>::new();
        for id in &ids {
            let (set, _) = id.split_once('/').unwrap();
            let i = offsets.entry(set).or_default();
            let before = old["sets"][set]
                .as_str()
                .and_then(|s| s.as_bytes().get(*i))
                .ok_or("incomplete baseline")?;
            let after = rows[set].as_bytes()[*i];
            *i += 1;
            if streaming
                && *before == b'P'
                && after == b'P'
                && old["streaming"]["passes"][id] != doc["streaming"]["passes"][id]
            {
                changes.0 += 1;
                println!(
                    "streaming regression {id} ({} -> {})",
                    old["streaming"]["passes"][id], doc["streaming"]["passes"][id]
                );
            }
            if (*before == b'P' && after != b'P') || (after == b'C' && *before != b'C') {
                changes.0 += 1;
                println!("regression {id}")
            }
            if *before != b'P' && after == b'P' {
                changes.1 += 1;
                println!("new pass {id}")
            }
        }
        println!("{} regressions, {} new passes", changes.0, changes.1);
        if changes.0 > 0 {
            return Err("baseline regressions".into());
        }
    } else if (failures > 0
        && ((xslt && (!opt.native || opt.write.is_none()))
            || opt.case.is_some()
            || opt.set.is_some()))
        || (!inventory && opt.case.is_some() && passed + known_count != ids.len())
        || totals.contains_key("CRASH")
    {
        return Err("case failures".into());
    }
    Ok(())
}
