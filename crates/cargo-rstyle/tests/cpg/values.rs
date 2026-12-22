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

const WORDS: &str = r#"
pub unsafe fn bit() -> bool { unsafe { core::mem::transmute::<u8, bool>(2u8) } }
pub unsafe fn high() -> char { unsafe { core::mem::transmute::<u32, char>(0x10ffffu32) } }
pub unsafe fn gap() -> char { unsafe { core::mem::transmute::<u32, char>(0xd800u32) } }
pub unsafe fn unknown(x:u8) -> bool { unsafe { core::mem::transmute::<u8, bool>(x) } }
fn transmute(_:u8) -> bool { false }
pub fn unrelated() -> bool { transmute(2) }
pub fn dead() -> bool {
    if false { unsafe { core::mem::transmute::<u8, bool>(2u8) } } else { false }
}
"#;

fn value_report(paths: &[String], format: &str) -> String {
    let output = Command::new(cargo_bin("cargo-rstyle"))
        .args(["rstyle", "cpg", "values", "--format", format])
        .args(paths)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn representation_lines(paths: &[String]) -> Vec<String> {
    value_report(paths, "text")
        .lines()
        .filter(|s| s.contains("representation of"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn representations_distinguish_invalid_and_unknown_inputs_without_running_them() {
    let dir = one_crate(WORDS);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for paths in [captured, emitted] {
        let report: Value = serde_json::from_str(&value_report(&paths, "json")).unwrap();
        let rows = report["functions"].as_array().unwrap();
        let docs = parsed(&paths);
        let lines = representation_lines(&paths);
        assert_eq!(lines.len(), 5);
        for (name, status, word) in [
            ("bit", "Invalid", Some("2")),
            ("dead", "Invalid", Some("2")),
            ("high", "Valid", Some("1114111")),
            ("gap", "Invalid", Some("55296")),
            ("unknown", "Unknown", None),
        ] {
            let body = function(&docs, name);
            let call = body["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["kind"] == "call")
                .unwrap();
            let row = rows.iter().find(|r| r["function"] == body["id"]).unwrap();
            let facts = row["representations"].as_object().unwrap();
            assert_eq!(facts.len(), 1);
            let fact = &facts[call["id"].as_str().unwrap()];
            assert_eq!(fact["argument"], call["children"][1]);
            assert_eq!(fact["status"], status.to_ascii_lowercase());
            assert_eq!(fact["word"].as_str(), word);
            let site = call["id"].as_str().unwrap();
            let input = call["children"][1].as_str().unwrap();
            let raw = word.unwrap_or("?");
            let expected = format!("{name}  {site}  representation of {input} ({raw})  {status}");
            assert!(lines.contains(&expected), "{expected}\n{lines:?}");
            let known = row["known"].as_object().unwrap();
            assert!(!known.contains_key(call["id"].as_str().unwrap()));
            if name != "dead" {
                assert!(known.is_empty());
            }
        }
        let other = rows.iter().find(|r| r["name"] == "unrelated").unwrap();
        assert!(other.get("representations").is_none());
    }
}
