//! The public value query should expose only operands reached on the modeled path.
use super::*;

fn values(args: &[&str]) -> Output {
    Command::new(cargo_bin("cargo-rstyle"))
        .args(["rstyle", "cpg", "values"])
        .args(args)
        .arg(workspace_root().join("crates/rstyle-core/src/cpg/testdata/scalars-go.cpg.json"))
        .output()
        .unwrap()
}

#[test]
fn exact_values_are_keyed_by_operand_and_stop_at_a_blocked_send() {
    let output = values(&["--format", "json"]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema"], "rstyle.exact-values/1");
    let rows = report["functions"].as_array().unwrap();
    let named = |name: &str| rows.iter().find(|f| f["name"] == name).unwrap();
    let value = &named("overlapCopy")["known"]["ff8335e85.n24"];
    assert_eq!(value, &json!({"kind":"integer","value":"23"}));
    let blocked = named("blocked")["known"].as_object().unwrap();
    assert!(!blocked.contains_key("f2d592c6d.n9"));
}

#[test]
fn value_text_limits_results_to_matching_functions() {
    let output = values(&["--function", "overlapCopy"]);
    assert!(output.status.success(), "{output:?}");
    assert!(stdout(&output).contains(r#"overlapCopy  ff8335e85.n24  Integer("23")"#));
    assert!(
        stdout(&output)
            .lines()
            .all(|line| line.starts_with("overlapCopy  "))
    );
}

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
