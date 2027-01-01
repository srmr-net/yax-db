use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> Value {
    let bytes = fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_slice(&bytes).unwrap()
}

fn baseline(suite: &str, language: &str) -> PathBuf {
    // Keep the original QT3 paths for existing comparison commands.
    if language == "xquf" {
        return repo().join("tests/baselines/qt4-xquf-30.json");
    }
    let prefix = if suite == "qt3" { "" } else { "qt4-" };
    repo().join(format!("tests/baselines/{prefix}{language}-31.json"))
}

#[test]
fn snapshots_are_consistent_without_submodules() {
    for suite in ["qt3", "qt4"] {
        let mut catalog = None;
        for language in ["xpath", "xquery", "xquf"] {
            if language == "xquf" && suite == "qt3" {
                continue;
            }
            let doc = read(&baseline(suite, language));
            let config = &doc["config"];
            assert_eq!(config["format"], 1);
            assert_eq!(config["suite"], suite);
            assert_eq!(config["profile"], profile(language));
            assert_eq!(config["scan"], false);
            let identity = (
                config["revision"].as_str().unwrap().to_owned(),
                config["catalog_order_sha256"].as_str().unwrap().to_owned(),
            );
            if let Some(previous) = catalog.replace(identity.clone()) {
                assert_eq!(previous.0, identity.0, "different {suite} revisions");
                if language != "xquf" {
                    assert_eq!(previous.1, identity.1, "different {suite} catalogs");
                }
            }
            let mut counts = BTreeMap::new();
            for row in doc["sets"].as_object().unwrap().values() {
                for code in row.as_str().unwrap().bytes() {
                    let status = match code {
                        b'P' => "PASS",
                        b'F' => "FAIL",
                        b'N' => "NA",
                        b'R' => "REJECTED",
                        b'S' => "SKIP",
                        b'U' => "UNSUPPORTED",
                        _ => panic!("invalid baseline outcome {}", char::from(code)),
                    };
                    *counts.entry(status).or_insert(0usize) += 1;
                }
            }
            assert!(counts.contains_key("PASS"));
            assert_eq!(
                doc["counts"],
                serde_json::json!(counts),
                "{suite} {language}"
            );
        }
    }
}

fn profile(language: &str) -> String {
    if language == "xquf" {
        "xquf30".into()
    } else {
        format!("{language}31")
    }
}

#[test]
#[ignore = "requires the pinned QT4 submodule"]
fn qt4_xquf30_baseline() {
    compare("qt4", "xquf");
}

fn compare(suite: &str, language: &str) {
    let dir = repo().join("target/qt-regression");
    fs::create_dir_all(&dir).unwrap();
    let run = |scan: bool| {
        let mode = if scan { "scan" } else { "indexed" };
        let path = dir.join(format!("{suite}-{}-{mode}.json", profile(language)));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_qt-runner"));
        cmd.args(["--suite", suite, "--language", &profile(language)])
            .arg("--report")
            .arg(&path);
        if scan {
            cmd.arg("--scan");
        } else {
            cmd.arg("--compare-baseline").arg(baseline(suite, language));
        }
        let status = cmd.status().unwrap();
        assert!(status.success(), "{suite} {language} {mode}: {status}");
        read(&path)
    };
    let indexed = run(false);
    let scan = run(true);
    assert_eq!(indexed["failure_summary"], scan["failure_summary"]);
    assert_eq!(indexed["defects"], scan["defects"]);
    let cases = indexed["cases"].as_object().unwrap();
    let scanned = scan["cases"].as_object().unwrap();
    assert_eq!(cases.len(), scanned.len());
    for (id, outcome) in cases {
        assert_eq!(Some(outcome), scanned.get(id), "{suite} {language} {id}");
    }
}

#[test]
#[ignore = "requires the pinned QT3 submodule"]
fn native_xpath31_baseline() {
    compare("qt3", "xpath");
}

#[test]
#[ignore = "requires the pinned QT3 submodule"]
fn native_xquery31_baseline() {
    compare("qt3", "xquery");
}

#[test]
#[ignore = "requires the pinned QT4 submodule"]
fn qt4_xpath31_baseline() {
    compare("qt4", "xpath");
}

#[test]
#[ignore = "requires the pinned QT4 submodule"]
fn qt4_xquery31_baseline() {
    compare("qt4", "xquery");
}

#[test]
fn xslt30_inventory_snapshot() {
    let snapshot = read(&repo().join("tests/baselines/xslt-30.json"));
    assert_eq!(snapshot["config"]["inventory"], true);
    assert_eq!(snapshot["config"]["profile"], "xslt30");
    let sets = snapshot["sets"].as_object().unwrap();
    assert_eq!(sets.len(), 234);
    let statuses: String = sets.values().map(|v| v.as_str().unwrap()).collect();
    assert_eq!(statuses.len(), 14601);
    assert!(statuses.chars().all(|s| matches!(s, 'N' | 'S' | 'U')));
    for status in ["NA", "SKIP", "UNSUPPORTED"] {
        assert_eq!(
            snapshot["counts"][status],
            statuses.matches(status.chars().next().unwrap()).count()
        );
    }
}

#[test]
#[ignore = "requires the pinned XSLT 3.0 submodule"]
fn xslt30_catalog_inventory() {
    let dir = repo().join("target/qt-regression");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("xslt30-inventory.json");
    assert!(
        Command::new(env!("CARGO_BIN_EXE_qt-runner"))
            .current_dir(repo())
            .args([
                "--suite",
                "xslt30",
                "--compare-baseline",
                "tests/baselines/xslt-30.json",
                "--report"
            ])
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    let report = read(&path);
    let cases = report["cases"].as_object().unwrap();
    let details = report["xslt"].as_object().unwrap();
    assert_eq!(cases.len(), 14601);
    assert!(cases.keys().eq(details.keys()));
    let copy = &details["copy-of/copy-of-001"];
    assert_eq!(copy["environment"], "copy-of-01");
    assert_eq!(copy["stylesheet"], "copy-of-001.xsl");
    assert_eq!(
        details["apply-templates/apply-templates-001"]["entry"]["name"],
        "initial-template"
    );
}

#[test]
fn xslt30_native_snapshot() {
    let inventory = read(&repo().join("tests/baselines/xslt-30.json"));
    let native = read(&repo().join("tests/baselines/xslt-30-native.json"));
    let config = &native["config"];
    for key in ["suite", "profile", "catalog_order_sha256", "revision"] {
        assert_eq!(config[key], inventory["config"][key]);
    }
    assert_eq!(config["backend"], "native");
    assert_eq!(config["inventory"], false);
    assert_eq!(config["scan"], false);
    let mut counts = BTreeMap::new();
    let rows = native["sets"].as_object().unwrap();
    assert_eq!(rows.len(), inventory["sets"].as_object().unwrap().len());
    for (set, row) in rows {
        let statuses = row.as_str().unwrap();
        assert_eq!(
            statuses.len(),
            inventory["sets"][set].as_str().unwrap().len()
        );
        for code in statuses.chars() {
            let status = match code {
                'N' => "NA",
                'S' => "SKIP",
                'U' => "UNSUPPORTED",
                'P' => "PASS",
                'F' => "FAIL",
                _ => panic!("invalid native status {code}"),
            };
            *counts.entry(status).or_insert(0usize) += 1;
        }
    }
    assert!(counts["PASS"] > 0);
    assert_eq!(serde_json::to_value(counts).unwrap(), native["counts"]);
}

#[test]
#[ignore = "requires the pinned XSLT 3.0 submodule"]
fn xslt30_native_execution() {
    let dir = repo().join("target/qt-regression");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("xslt30-native.json");
    assert!(
        Command::new(env!("CARGO_BIN_EXE_qt-runner"))
            .current_dir(repo())
            .args([
                "--suite",
                "xslt30",
                "--xslt-native",
                "--compare-baseline",
                "tests/baselines/xslt-30-native.json",
                "--report"
            ])
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    let report = read(&path);
    for (key, phase) in [
        ("apply-templates/conflict-resolution-0101", "assert"),
        ("mode/mode-1405", "assert"),
        ("choose/choose-0604", "assert"),
        ("choose/choose-1204", "assert"),
        ("axes/axes-001", "assert"),
        ("sort/sort-001", "assert"),
        ("copy/copy-0101", "assert"),
        ("attribute-set/attribute-set-1814", "assert"),
        ("include/include-0103", "assert"),
        ("apply-imports/apply-imports-001", "assert"),
        ("next-match/next-match-039", "assert"),
        ("next-match/next-match-038", "assert"),
        ("function/function-1031", "assert"),
        ("function/function-0202", "assert"),
        ("assert/assert-002", "transform"),
        ("assert/assert-005", "assert"),
        ("assert/assert-006", "transform"),
        ("assert/assert-007", "assert"),
        ("assert/assert-010", "assert"),
        ("analyze-string/analyze-string-035", "assert"),
        ("analyze-string/analyze-string-082", "assert"),
        ("analyze-string/analyze-string-084", "assert"),
        ("analyze-string/analyze-string-090b", "assert"),
        ("analyze-string/analyze-string-093", "compile"),
        ("error/error-1140a", "transform"),
        ("error/error-1145a", "transform"),
        ("accept/accept-001", "assert"),
        ("accept/accept-001a", "transform"),
        ("expose/expose-001", "assert"),
        ("override/override-as-001", "assert"),
        ("use-package/use-package-001", "assert"),
        ("package-version/package-version-006", "assert"),
        ("declared-modes/declared-modes-001", "compile"),
        ("accumulator/accumulator-050", "assert"),
        ("accumulator/accumulator-047", "assert"),
        ("snapshot/snapshot-0105", "assert"),
        ("accumulator/accumulator-079", "assert"),
        ("accumulator/accumulator-080", "transform"),
        ("accumulator/accumulator-083", "assert"),
        ("accumulator/accumulator-091", "compile"),
        ("copy/copy-3003", "assert"),
        ("merge/merge-065b", "assert"),
        ("merge/merge-066", "assert"),
        ("mode/mode-1513", "assert"),
        ("error/error-3350a", "compile"),
        ("error/error-3362a", "transform"),
        ("error/error-0010p", "compile"),
        ("error/error-1290a", "compile"),
        ("error/error-1295a", "compile"),
        ("error/error-1300a", "compile"),
        ("format-number/format-number-001", "assert"),
        ("merge/merge-002", "assert"),
        ("merge/merge-017", "transform"),
        ("merge/merge-022", "compile"),
        ("merge/merge-096", "assert"),
        ("on-empty/on-empty-003", "compile"),
        ("on-empty/on-empty-012", "assert"),
        ("on-non-empty/on-non-empty-007", "assert"),
        ("on-non-empty/on-non-empty-011", "assert"),
        ("where-populated/coco-010", "assert"),
        ("where-populated/coco-017", "transform"),
        ("where-populated/coco-101", "assert"),
        ("where-populated/coco-103", "assert"),
        ("shadow/shadow-004", "assert"),
        ("shadow/shadow-008", "compile"),
        ("use-when/use-when-0108", "assert"),
        ("use-when/use-when-0135", "assert"),
        ("use-when/use-when-0138", "compile"),
        ("use-when/use-when-0418", "compile"),
        ("evaluate/evaluate-006", "assert"),
        ("evaluate/evaluate-011", "transform"),
        ("evaluate/evaluate-015", "assert"),
        ("evaluate/evaluate-042", "transform"),
        ("evaluate/evaluate-045", "transform"),
        ("evaluate/evaluate-052", "assert"),
        ("try/try-003", "transform"),
        ("try/try-004", "assert"),
        ("try/try-018", "assert"),
        ("try/try-022", "assert"),
        ("try/try-028", "transform"),
        ("try/try-033", "assert"),
        ("try/try-034", "transform"),
        ("iterate/iterate-017", "assert"),
        ("iterate/iterate-022", "compile"),
        ("iterate/iterate-023", "compile"),
        ("iterate/iterate-025", "transform"),
        ("iterate/iterate-035", "assert"),
        ("iterate/iterate-036", "assert"),
        ("iterate/iterate-043", "assert"),
        ("maps/maps-002", "assert"),
        ("maps/maps-006", "transform"),
        ("maps/maps-908", "assert"),
        ("error/error-3280a", "compile"),
        ("error/error-3365a", "transform"),
        ("message/message-0004", "transform"),
        ("message/message-0304", "assert"),
        ("message/message-0313", "assert"),
        ("message/message-0314", "assert"),
        ("message/message-0501", "assert"),
        ("result-document/result-document-0101", "assert"),
        ("result-document/result-document-0102", "assert"),
        ("result-document/result-document-0285", "assert"),
        ("result-document/result-document-0305", "assert"),
        ("result-document/result-document-1001", "transform"),
        ("current-output-uri/current-output-uri-003", "assert"),
        ("number/number-0106", "assert"),
        ("number/number-0111", "assert"),
        ("number/number-0825", "transform"),
        ("number/number-1901", "assert"),
        ("number/number-4701", "assert"),
        ("number/number-5001", "assert"),
        ("strip-space/strip-space-007", "assert"),
        ("strip-space/strip-space-008", "assert"),
        ("strip-space/strip-space-019a", "compile"),
        ("strip-space/strip-space-020", "assert"),
        ("strip-space/strip-space-023", "transform"),
        ("strip-space/strip-space-025", "assert"),
        ("key/key-093", "assert"),
        ("key/key-001", "assert"),
        ("key/key-064", "assert"),
        ("key/key-083", "assert"),
        ("key/key-094", "compile"),
        ("key/key-096", "assert"),
        ("error/error-0640g", "transform"),
        ("error/error-1270b", "transform"),
        ("next-match/next-match-024", "assert"),
        ("import-schema/import-schema-055", "assert"),
        ("import-schema/import-schema-177", "assert"),
        ("import-schema/import-schema-029", "assert"),
        ("namespace-alias/namespace-alias-1905", "assert"),
        ("import-schema/import-schema-077", "assert"),
        ("import-schema/import-schema-005", "assert"),
        ("import-schema/import-schema-076", "assert"),
        ("validation/validation-1601", "assert"),
        ("validation/validation-1602", "transform"),
        ("error/error-1515a", "transform"),
        ("validation/validation-0107", "assert"),
        ("copy/copy-4805", "transform"),
        ("copy-of/copy-of-001", "assert"),
        ("namespace/namespace-2615", "assert"),
        ("output/output-0225", "assert"),
        ("for-each-group/for-each-group-041", "assert"),
        ("for-each-group/for-each-group-066", "assert"),
        ("for-each-group/for-each-group-078b", "transform"),
        ("apply-templates/apply-templates-001", "transform"),
        ("output/output-0101", "assert"),
        ("output/output-0182", "serialize"),
        ("variable/variable-0101", "assert"),
        ("param/param-0104", "assert"),
        ("static/static-002a", "assert"),
        ("tunnel/tunnel-0301", "assert"),
        ("error/error-0044a", "transform"),
        ("error/error-0545a", "compile"),
    ] {
        assert_eq!(report["cases"][key]["status"], "PASS");
        assert_eq!(report["xslt"][key]["phase"], phase);
    }
}

const STREAM_BASELINE: &str = "tests/baselines/xslt-30-streaming.json";

#[test]
fn xslt30_streaming_snapshot() {
    let base = read(&repo().join(STREAM_BASELINE));
    let native = read(&repo().join("tests/baselines/xslt-30-native.json"));
    let mut expected = native["config"].clone();
    expected["format"] = 2.into();
    expected["features"]
        .as_array_mut()
        .unwrap()
        .push("streaming".into());
    assert_eq!(base["config"], expected);
    let mut counts = BTreeMap::new();
    let sets = base["sets"].as_object().unwrap();
    assert_eq!(sets.len(), native["sets"].as_object().unwrap().len());
    for (set, row) in sets {
        let codes = row.as_str().unwrap();
        assert_eq!(codes.len(), native["sets"][set].as_str().unwrap().len());
        for code in codes.chars() {
            let status = match code {
                'N' => "NA",
                'S' => "SKIP",
                'U' => "UNSUPPORTED",
                'P' => "PASS",
                'F' => "FAIL",
                _ => panic!("invalid streaming status {code}"),
            };
            *counts.entry(status).or_insert(0usize) += 1;
        }
    }
    assert_eq!(serde_json::to_value(counts).unwrap(), base["counts"]);
    let passes = &base["streaming"]["passes"];
    let mut phases = BTreeMap::new();
    for (id, phase) in passes.as_object().unwrap() {
        assert!(sets.contains_key(id.split_once('/').unwrap().0));
        let phase = phase.as_str().unwrap();
        assert!(matches!(
            phase,
            "reader" | "reader_error" | "serialization_error" | "static_error"
        ));
        *phases.entry(phase).or_insert(0usize) += 1;
    }
    assert_eq!(
        serde_json::to_value(phases).unwrap(),
        base["streaming"]["counts"]
    );
    assert_eq!(passes["sf-avg/sf-avg-003"], "reader");
    assert_eq!(passes["sf-max/sf-max-034"], "reader_error");
    assert_eq!(passes["error/error-3430a"], "static_error");
}

fn streaming_runner() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_qt-runner"));
    command.current_dir(repo()).args([
        "--suite",
        "xslt30",
        "--xslt-native",
        "--xslt-feature",
        "streaming",
    ]);
    command
}

#[test]
#[ignore = "requires the pinned XSLT 3.0 submodule"]
fn xslt30_streaming_execution() {
    let dir = repo().join("target/qt-regression");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("xslt30-streaming.json");
    assert!(
        streaming_runner()
            .args(["--compare-baseline", STREAM_BASELINE, "--report"])
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    let report = read(&path);
    for (key, phase) in report["streaming"]["passes"].as_object().unwrap() {
        let entry = &report["xslt"][key];
        assert_eq!(report["cases"][key]["status"], "PASS", "{key}");
        assert_eq!(entry["streaming_required"], true, "{key}");
        assert_eq!(entry["streamed"] == true, phase != "static_error", "{key}");
    }
}

#[test]
#[ignore = "requires the pinned XSLT 3.0 submodule"]
fn xslt30_streaming_detects_phase_regression_without_report() {
    let dir = repo().join("target/qt-regression");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("streaming-phase-check.json");
    let run = |flag: &str| {
        streaming_runner()
            .args(["--set", "sf-avg", "--case", "sf-avg-003", flag])
            .arg(&path)
            .output()
            .unwrap()
    };
    assert!(run("--write-baseline").status.success());
    assert!(run("--compare-baseline").status.success());
    let mut base = read(&path);
    base["streaming"]["passes"]["sf-avg/sf-avg-003"] = "static_error".into();
    fs::write(&path, serde_json::to_vec(&base).unwrap()).unwrap();
    let result = run("--compare-baseline");
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stdout).contains("streaming regression sf-avg/sf-avg-003")
    );
}
