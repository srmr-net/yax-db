use std::{path::Path, process::Command};

#[test]
#[ignore = "requires the pinned QT3 submodule"]
fn native_xpath31_baseline() {
    let baseline =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/baselines/xpath-31.json");
    let status = Command::new(env!("CARGO_BIN_EXE_qt-runner"))
        .arg("--compare-baseline")
        .arg(baseline)
        .status()
        .unwrap();
    assert!(status.success());
}
