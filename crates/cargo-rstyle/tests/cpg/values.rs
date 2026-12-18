//! Input handling shared by all frontends for the public value query.
use super::*;

#[path = "../../../../tests/frontends/cli_values.rs"]
mod frontends;

#[test]
fn an_unreadable_capture_is_not_an_empty_values_report() {
    let root = tempfile::tempdir().unwrap();
    let output = Command::new(cargo_bin("cargo-rstyle"))
        .args(["rstyle", "cpg", "values", "--format", "json"])
        .arg(root.path().join("missing.cpg.json"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing.cpg.json"));
}
