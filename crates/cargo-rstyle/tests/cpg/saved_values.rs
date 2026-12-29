//! The value report of a saved capture, which reads the same on every host.
//!
//! `testdata/conditional-reads-aarch64.cpg.json.zst` is `cargo rstyle cpg emit` of
//! `testdata/conditional-reads.rs` as the 2024 library `single`, compiled for
//! `aarch64-unknown-linux-gnu`. Variadic reads and pointer comparisons are settled for that
//! target and edition alone, so a capture made elsewhere reports neither.
use super::values::{answers, value_report};
use super::{Value, function, parsed};
use serde_json::json;
use std::path::Path;

fn saved() -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/cpg/testdata/conditional-reads-aarch64.cpg.json.zst");
    vec![path.display().to_string()]
}

/// The report's lines that contain `marker`, in report order.
fn lines_with(text: &str, marker: &str) -> Vec<String> {
    let lines = text.lines().filter(|line| line.contains(marker));
    lines.map(str::to_owned).collect()
}

/// The text line of one conditional read, from its JSON row.
fn read_line(name: &str, read: &Value) -> String {
    let field = |key: &str| read[key].as_str().unwrap().to_owned();
    let operand = read["operand"].as_str().unwrap_or("-");
    let outcome = read["outcome"].as_str().unwrap();
    let outcome = format!("{}{}", outcome[..1].to_ascii_uppercase(), &outcome[1..]);
    format!(
        "{name}  {}  conditional argument {} ({operand})  {} {}  {outcome}",
        field("call"),
        read["position"],
        field("reader"),
        field("read"),
    )
}

#[test]
fn a_saved_capture_reports_each_conditional_read_on_any_host() {
    let paths = saved();
    let docs = parsed(&paths);
    assert_eq!(
        docs[0]["unit"]["target"]["triple"],
        "aarch64-unknown-linux-gnu"
    );
    assert_eq!(docs[0]["unit"]["language"]["version"], "2024");
    let report: Value = serde_json::from_str(&value_report(&paths, "json")).unwrap();
    let reader = function(&docs, "take");
    let mut expected = Vec::new();
    for (name, outcomes) in [
        ("short", &["matched", "exhausted"][..]),
        ("negative", &["unrepresentable"][..]),
    ] {
        let reads = answers(&report, name, "argument_reads");
        let reads = reads.as_array().unwrap();
        let found: Vec<_> = reads.iter().map(|read| &read["outcome"]).collect();
        assert_eq!(found, outcomes, "{name}");
        for (position, read) in reads.iter().enumerate() {
            assert_eq!(read["position"], position);
            assert_eq!(read["caller"], function(&docs, name)["id"]);
            assert_eq!(read["reader"], reader["id"]);
            assert_eq!(read["operand"].is_null(), read["outcome"] == "exhausted");
            expected.push(read_line(name, read));
        }
    }
    let text = value_report(&paths, "text");
    let mut lines = lines_with(&text, "  conditional argument ");
    lines.sort_unstable();
    expected.sort_unstable();
    assert_eq!(lines, expected);
    assert!(
        lines.iter().any(|line| line.contains(" (-)  ")),
        "{lines:?}"
    );
}

#[test]
fn a_saved_capture_reports_each_pointer_comparison_on_any_host() {
    let paths = saved();
    let docs = parsed(&paths);
    let report: Value = serde_json::from_str(&value_report(&paths, "json")).unwrap();
    let text = value_report(&paths, "text");
    let lines = lines_with(&text, "  type compatibility ");
    assert_eq!(lines.len(), 2, "{lines:?}");
    for (name, reader, outcome) in [
        ("fixed_as_fixed", "fixed", "Compatible"),
        ("fixed_as_every", "every", "Incompatible"),
    ] {
        let pair = answers(&report, name, "argument_type_pair");
        assert_eq!(pair["caller"], function(&docs, name)["id"]);
        assert_eq!(pair["body"], function(&docs, reader)["id"]);
        assert_eq!(pair["compatibility"], outcome.to_ascii_lowercase());
        assert!(answers(&report, name, "argument_reads").is_null());
        let field = |key: &str| pair[key].as_str().unwrap().to_owned();
        let line = format!(
            "{name}  {}  operand {} and request {} {}  type compatibility {outcome}",
            field("call"),
            field("operand"),
            field("body"),
            field("request_site"),
        );
        assert!(lines.contains(&line), "{line}\n{lines:?}");
    }
}

#[test]
fn a_dereference_the_unit_cannot_settle_reaches_no_claimed_place() {
    let paths = saved();
    let report: Value = serde_json::from_str(&value_report(&paths, "json")).unwrap();
    let text = value_report(&paths, "text");
    let lines = lines_with(&text, " borrow reaches ");
    for (name, because, reason) in [
        ("generic", "generic", "Generic"),
        ("dynamic", "implementation", "Implementation"),
    ] {
        let reached = answers(&report, name, "reached_places");
        let [reached] = &reached.as_array().unwrap()[..] else {
            panic!("{name}: {reached}");
        };
        assert_eq!(reached["status"], "unknown", "{name}");
        assert_eq!(reached["because"], because, "{name}");
        assert!(reached.get("places").is_none(), "{name}");
        let node = reached["node"].as_str().unwrap();
        let line = format!("{name}  {node}  shared borrow reaches ? ({reason})");
        assert!(lines.contains(&line), "{line}\n{lines:?}");
        let calls = answers(&report, name, "call_targets");
        assert_eq!(calls[0]["status"], "unknown", "{name}");
        assert_eq!(calls[0]["because"], because, "{name}");
    }
    for name in ["opened", "chosen"] {
        let reached = &answers(&report, name, "reached_places")[0];
        assert_eq!(reached["status"], "complete", "{name}");
        let node = reached["node"].as_str().unwrap();
        let shown = format!("{name}  {node}  shared borrow reaches [");
        assert!(
            lines.iter().any(|line| line.starts_with(&shown)),
            "{lines:?}"
        );
    }
    let plain = answers(&report, "none", "known");
    assert_eq!(plain, json!({}));
    assert!(
        text.lines().all(|line| !line.starts_with("none  ")),
        "{text}"
    );
}

/// The saved capture as if it were made for another target or edition, in `dir`.
fn restated(dir: &Path, pointer: &str, value: &str) -> Vec<String> {
    let mut document = parsed(&saved()).remove(0);
    *document.pointer_mut(pointer).unwrap() = Value::from(value);
    let path = dir.join("restated.cpg.json");
    std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    vec![path.display().to_string()]
}

#[test]
fn another_target_or_edition_withholds_the_reads_and_keeps_the_other_facts() {
    let saved = saved();
    let kept = lines_with(&value_report(&saved, "text"), " call enters ");
    assert_eq!(kept.len(), 9);
    let dir = tempfile::tempdir().unwrap();
    for (pointer, value) in [
        ("/unit/target/triple", "x86_64-unknown-linux-gnu"),
        ("/unit/language/version", "2021"),
    ] {
        let paths = restated(dir.path(), pointer, value);
        let report: Value = serde_json::from_str(&value_report(&paths, "json")).unwrap();
        let rows = report["functions"].as_array().unwrap();
        for key in ["argument_reads", "argument_type_pair"] {
            assert!(
                rows.iter().all(|row| row.get(key).is_none()),
                "{value}: {key}"
            );
        }
        let text = value_report(&paths, "text");
        for marker in ["  conditional argument ", "  type compatibility "] {
            assert_eq!(lines_with(&text, marker), Vec::<String>::new(), "{value}");
        }
        assert_eq!(lines_with(&text, " call enters "), kept, "{value}");
        assert!(
            text.contains("  shared borrow reaches ? (Generic)"),
            "{value}"
        );
    }
}
