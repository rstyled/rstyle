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

pub(super) fn value_report(paths: &[String], format: &str) -> String {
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

const TAILS: &str = r#"
unsafe extern "C" fn take(_prefix: i32, mut tail: ...) {
    let _ = unsafe { tail.next_arg::<u32>() };
    let _ = unsafe { tail.next_arg::<i32>() };
}
pub unsafe fn short() { unsafe { take(3i32, 0i32) } }
pub unsafe fn negative() { unsafe { take(3i32, -1i32, 7i32) } }
"#;

#[test]
fn conditional_reads_belong_to_the_call_site_and_stop_at_the_first_failure() {
    let dir = one_crate(TAILS);
    let manifest = dir.path().join("Cargo.toml");
    let source = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(manifest, source.replace("2021", "2024")).unwrap();
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for paths in [captured, emitted] {
        let docs = parsed(&paths);
        let output: Value = serde_json::from_str(&value_report(&paths, "json")).unwrap();
        let rows = output["functions"].as_array().unwrap();
        let text = value_report(&paths, "text");
        let lines: Vec<_> = text
            .lines()
            .filter(|s| s.contains("conditional argument"))
            .collect();
        let reports: Vec<_> = rows
            .iter()
            .filter(|r| r.get("argument_reads").is_some())
            .collect();
        if docs[0]["unit"]["target"]["triple"] != "aarch64-unknown-linux-gnu" {
            assert!(reports.is_empty());
            assert!(lines.is_empty());
            continue;
        }
        assert_eq!(reports.len(), 2);
        assert_eq!(lines.len(), 3);
        check_calls(&docs, &reports, &lines);
    }
}

fn check_calls(docs: &[Value], reports: &[&Value], lines: &[&str]) {
    let reader = function(docs, "take");
    for (name, expected) in [
        ("short", &["Matched", "Exhausted"][..]),
        ("negative", &["Unrepresentable"][..]),
    ] {
        let caller = function(docs, name);
        let row = reports
            .iter()
            .find(|r| r["function"] == caller["id"])
            .unwrap();
        assert_eq!(row["known"], serde_json::json!({}));
        let reads = row["argument_reads"].as_array().unwrap();
        assert_eq!(reads.len(), expected.len());
        for (position, (read, outcome)) in reads.iter().zip(expected).enumerate() {
            assert_eq!(read["position"], position);
            assert_eq!(read["caller"], caller["id"]);
            assert_eq!(read["reader"], reader["id"]);
            assert_eq!(read["callee"], reader["definition"]);
            assert_eq!(read["outcome"], outcome.to_ascii_lowercase());
            assert_eq!(read["operand"].is_null(), *outcome == "Exhausted");
            let call = read["call"].as_str().unwrap();
            let operand = read["operand"].as_str().unwrap_or("-");
            let body = reader["id"].as_str().unwrap();
            let site = read["read"].as_str().unwrap();
            let line = format!(
                "{name}  {call}  conditional argument {position} ({operand})  {body} {site}  {outcome}"
            );
            assert!(lines.contains(&line.as_str()), "{lines:?}");
        }
    }
}

const STATICS: &str = r#"
use core::sync::atomic::AtomicU8;
static PLAIN: u8 = 1;
static SLOT: AtomicU8 = AtomicU8::new(2);
static mut OPEN: u8 = 3;
pub fn plain() -> u8 { PLAIN }
pub fn slot() -> &'static AtomicU8 { &SLOT }
pub unsafe fn open() -> u8 { unsafe { OPEN } }
pub fn none() -> u8 { 5 }
"#;

#[test]
fn each_static_of_a_body_is_reported_with_its_need_and_section() {
    let dir = one_crate(STATICS);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    let atomic = serde_json::json!({"shared": {"path": [], "key": "rust:Atomic"}});
    let expected = [
        (
            "open",
            "OPEN",
            "Write(Declared)",
            serde_json::json!({"needs": "write", "because": "declared"}),
        ),
        (
            "plain",
            "PLAIN",
            "None",
            serde_json::json!({"needs": "none"}),
        ),
        (
            "slot",
            "SLOT",
            r#"Write(Shared { path: [], key: "rust:Atomic" })"#,
            serde_json::json!({"needs": "write", "because": atomic}),
        ),
    ];
    for paths in [captured, emitted] {
        let text = value_report(&paths, "text");
        let mut lines: Vec<_> = text.lines().filter(|s| s.contains("  storage ")).collect();
        lines.sort_unstable();
        let report: Value = serde_json::from_str(&value_report(&paths, "json")).unwrap();
        let stored = stored(&report);
        assert_eq!(
            (lines.len(), stored.len()),
            (expected.len(), expected.len())
        );
        for ((line, found), (name, own, need, answer)) in lines.iter().zip(&stored).zip(&expected) {
            let mut answer = answer.clone();
            let section = answer["section"].as_str().unwrap_or("-");
            assert_eq!(
                *line,
                format!("{name}  single::{own}  storage {need}  section {section}")
            );
            answer["identity"] = Value::from(format!("single::{own}"));
            assert_eq!(*found, (*name, answer));
        }
    }
}

/// The one static each function names, without the document's own number for its type.
fn stored(report: &Value) -> Vec<(&str, Value)> {
    let rows = report["functions"].as_array().unwrap().iter();
    let answers = rows.filter_map(|row| {
        let [answer] = &row.get("storage")?.as_array().unwrap()[..] else {
            panic!("{row}");
        };
        let mut answer = answer.clone();
        assert!(
            answer
                .as_object_mut()
                .unwrap()
                .remove("type")
                .unwrap()
                .is_string()
        );
        Some((row["name"].as_str().unwrap(), answer))
    });
    let mut answers: Vec<_> = answers.collect();
    answers.sort_by_key(|(name, _)| *name);
    answers
}

const INTEGERS: &str = r#"
#![allow(arithmetic_overflow, unconditional_panic)]
pub fn fits() -> u8 { 250u8 + 5u8 }
pub fn zero() -> u8 { 7u8 / 0u8 }
pub fn maybe(more: bool, x: u8) -> u8 { if more { x - 1 } else { 0 } }
pub fn none(x: u8) -> u8 { x }
"#;

#[test]
fn each_integer_operation_is_reported_with_its_end_cause_and_reach() {
    let dir = one_crate(INTEGERS);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for paths in [captured, emitted] {
        let docs = parsed(&paths);
        let report: Value = serde_json::from_str(&value_report(&paths, "json")).unwrap();
        let rows = report["functions"].as_array().unwrap();
        let text = value_report(&paths, "text");
        let lines: Vec<_> = text.lines().filter(|s| s.contains("  integer ")).collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(
            rows.iter()
                .filter(|r| r.get("integer_outcomes").is_some())
                .count(),
            3
        );
        for (name, end, answer) in [
            (
                "fits",
                "add  Completes  reached Always",
                ["add", "completes", "", "always"],
            ),
            (
                "zero",
                "div  Raises (ZeroDivisor)  reached Always",
                ["div", "raises", "zero_divisor", "always"],
            ),
            (
                "maybe",
                "sub  Unknown  reached Unknown",
                ["sub", "unknown", "", "unknown"],
            ),
        ] {
            let body = function(&docs, name);
            let mut nodes = body["nodes"].as_array().unwrap().iter();
            let node = nodes.find(|n| n["kind"] == "operator").unwrap()["id"]
                .as_str()
                .unwrap();
            let line = format!("{name}  {node}  integer {end}");
            assert!(lines.contains(&line.as_str()), "{line}\n{lines:?}");
            let row = rows.iter().find(|r| r["function"] == body["id"]).unwrap();
            let facts = row["integer_outcomes"].as_object().unwrap();
            assert_eq!(facts.len(), 1);
            let fields = ["operation", "status", "cause", "reach"];
            assert_eq!(
                fields.map(|f| facts[node][f].as_str().unwrap_or("")),
                answer
            );
        }
    }
}

const ELEMENTS: &str = r#"
#![allow(unconditional_panic)]
pub fn either(n: usize) -> u8 { [1, 2][n] }
pub fn inside() -> u8 { [1, 2][1] }
pub fn needed() -> i32 { const { 1 + 2 } }
pub fn outside() -> u8 { [1, 2][2] }
pub fn none(x: u8) -> u8 { x }
"#;

#[test]
fn each_access_and_each_constant_is_reported_with_how_it_ends() {
    let dir = one_crate(ELEMENTS);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    let expected = [
        (
            "either",
            "element Index  Unknown  reached Always",
            ["index", "unknown", "", "always", "2", ""],
        ),
        (
            "inside",
            "element Index  Completes (Element)  reached Always",
            ["index", "completes", "element", "always", "2", "1"],
        ),
        (
            "needed",
            "constant  Completes",
            ["", "completes", "", "", "", ""],
        ),
        (
            "outside",
            "element Index  Raises  reached Always",
            ["index", "raises", "", "always", "2", "2"],
        ),
    ];
    for paths in [captured, emitted] {
        let text = value_report(&paths, "text");
        let ours = |s: &&str| s.contains("  element ") || s.contains("  constant  ");
        let mut lines: Vec<_> = text.lines().filter(ours).collect();
        lines.sort_unstable();
        let report: Value = serde_json::from_str(&value_report(&paths, "json")).unwrap();
        let rows = report["functions"].as_array().unwrap().iter();
        let mut facts: Vec<_> = rows.flat_map(element_facts).collect();
        facts.sort_by_key(|(name, ..)| *name);
        assert_eq!((lines.len(), facts.len()), (expected.len(), expected.len()));
        for ((line, (name, node, fact)), (own, end, answer)) in
            lines.iter().zip(&facts).zip(&expected)
        {
            assert_eq!(*line, format!("{own}  {node}  {end}"));
            assert_eq!((name, fact), (own, answer));
        }
    }
}

/// Each access and each constant of a report's row: its function, its node, and how it ends.
fn element_facts(row: &Value) -> Vec<(&str, &str, [&str; 6])> {
    let name = row["name"].as_str().unwrap();
    let kinds = ["element_accesses", "required_constants"].into_iter();
    let facts = kinds.filter_map(|kind| row.get(kind)?.as_object());
    let parts = [
        "/form",
        "/status",
        "/result",
        "/reach",
        "/sequence/length",
        "/index/value",
    ];
    let ends = facts.flatten().map(|(node, fact)| {
        let part = |at| fact.pointer(at).and_then(Value::as_str).unwrap_or("");
        (name, node.as_str(), parts.map(part))
    });
    ends.collect()
}

const LATER: &str = r#"
#![allow(arithmetic_overflow)]
pub fn constant_add() -> u8 { let g = const { || 250u8 + 10 }; g() }
pub fn constant_shl() -> u8 { let g = const { || 1u8 << 9 }; g() }
pub fn body_add() -> u8 { let g = || 250u8 + 10; g() }
pub fn body_shl() -> u8 { let g = || 1u8 << 9; g() }
"#;

/// The closure runs when it is called, in the unit's mode, so the constant has no answer for it.
#[test]
fn a_constant_block_does_not_answer_for_a_closure_in_it() {
    for (level, mode, end) in [(0, "checked", "raises"), (3, "wrapping", "wraps")] {
        let dir = one_crate(LATER);
        let cargo = dir.path().join(".cargo");
        std::fs::create_dir_all(&cargo).unwrap();
        let config = format!("[build]\nrustflags=['-Copt-level={level}']\n");
        std::fs::write(cargo.join("config.toml"), config).unwrap();
        let (_, captured, emitted) = captured_and_emitted(dir.path());
        for paths in [captured, emitted] {
            let docs = parsed(&paths);
            assert_eq!(docs[0]["unit"]["semantics"]["integer_overflow"], mode);
            let report: Value = serde_json::from_str(&value_report(&paths, "json")).unwrap();
            for (name, wrapped) in [("add", "4"), ("shl", "2")] {
                let constant = named(&report, &format!("constant_{name}"));
                let parts = constant["required_constants"].as_object().unwrap();
                let parts: Vec<_> = parts.values().collect();
                assert_eq!(parts, [&serde_json::json!({"status": "unknown"})]);
                assert!(constant.get("integer_outcomes").is_none());

                let body = named(&report, &format!("body_{name}"));
                let facts = body["integer_outcomes"].as_object().unwrap();
                let facts: Vec<_> = facts.values().collect();
                assert_eq!(facts.len(), 1);
                assert_eq!(facts[0]["operation"], name);
                assert_eq!(facts[0]["status"], end, "{name} {level}");
                let result = (level == 3).then_some(wrapped);
                assert_eq!(facts[0]["result"].as_str(), result, "{name} {level}");
            }
        }
    }
}

fn named<'r>(report: &'r Value, name: &str) -> &'r Value {
    let mut rows = report["functions"].as_array().unwrap().iter();
    rows.find(|row| row["name"] == name).unwrap()
}

const TARGETS: &str = r#"
pub fn near(x: u8) -> u8 { x }
pub fn far(x: u8) -> u8 { x / 2 }
pub fn either(wide: bool) -> u8 {
    let way: fn(u8) -> u8 = if wide { far } else { near };
    way(1)
}
pub fn given(way: fn(u8) -> u8) -> u8 { way(1) }
pub struct Crate { lid: u8, load: u8 }
impl core::ops::Deref for Crate {
    type Target = u8;
    fn deref(&self) -> &u8 { &self.load }
}
pub fn opened(held: Crate) -> u8 { *held }
pub fn fixed() -> u8 { if false { 1 } else { 2 } }
"#;

/// What the captured body of `name` offers: the first node of a kind, and the function's own ID.
fn first(docs: &[Value], name: &str, kind: &str) -> Value {
    let mut nodes = function(docs, name)["nodes"].as_array().unwrap().iter();
    nodes.find(|n| n["kind"] == kind).unwrap()["id"].clone()
}

/// The ID of the captured method whose ID ends so. A trait method is named with its trait.
fn method(docs: &[Value], suffix: &str) -> Value {
    let units = docs.iter().map(|doc| &doc["unit"]["functions"]);
    let mut ids = units
        .flat_map(|all| all.as_array().unwrap())
        .map(|function| &function["id"]);
    ids.find(|id| id.as_str().unwrap().ends_with(suffix))
        .unwrap()
        .clone()
}

/// One row of a report, by the function's name and the kind of fact.
pub(super) fn answers(report: &Value, name: &str, key: &str) -> Value {
    let mut rows = report["functions"].as_array().unwrap().iter();
    rows.find(|row| row["name"] == name).unwrap()[key].clone()
}

#[test]
fn a_call_is_reported_with_the_bodies_it_enters() {
    let dir = one_crate(TARGETS);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for paths in [captured, emitted] {
        let docs = parsed(&paths);
        let [near, far] = ["near", "far"].map(|name| function(&docs, name)["id"].clone());
        let deref = method(&docs, "::deref");
        let [either, given] = ["either", "given"].map(|name| first(&docs, name, "call"));
        let read = first(&docs, "opened", "operator");
        let report: Value = serde_json::from_str(&value_report(&paths, "json")).unwrap();
        let mut entered = answers(&report, "either", "call_targets");
        let bodies = entered[0]["bodies"].as_array_mut().unwrap();
        bodies.sort_by_key(|id| *id != near);
        assert_eq!(
            entered,
            serde_json::json!([{"chain": [either], "dispatch": "function_value",
                                "status": "complete", "bodies": [near, far]}])
        );
        assert_eq!(
            answers(&report, "given", "call_targets"),
            serde_json::json!([{"chain": [given], "dispatch": "function_value",
                                "status": "unknown", "because": "parameter"}])
        );
        assert_eq!(
            answers(&report, "opened", "call_targets"),
            serde_json::json!([{"chain": [read], "dispatch": "overloaded",
                                "status": "complete", "bodies": [deref]}])
        );
        let text = value_report(&paths, "text");
        let [given, read, deref] = [&given, &read, &deref].map(|id| id.as_str().unwrap());
        for line in [
            format!("given  {given}  FunctionValue call enters ? (Parameter)"),
            format!("opened  {read}  Overloaded call enters {deref}"),
        ] {
            assert!(text.lines().any(|own| own == line), "{line}\n{text}");
        }
    }
}

#[test]
fn a_borrow_and_a_branch_are_reported_with_what_they_reach() {
    let dir = one_crate(TARGETS);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for paths in [captured, emitted] {
        let docs = parsed(&paths);
        let held = &function(&docs, "opened")["signature"]["parameters"][0]["symbol"];
        let read = first(&docs, "opened", "operator");
        let [branch, condition] = ["if", "literal"].map(|kind| first(&docs, "fixed", kind));
        let place = serde_json::json!({"symbol": held, "path": ["load"]});
        let report: Value = serde_json::from_str(&value_report(&paths, "json")).unwrap();
        assert_eq!(
            answers(&report, "opened", "reached_places"),
            serde_json::json!([{"node": read, "borrow": "shared", "status": "complete",
                                "places": [place]}])
        );
        let settled = &answers(&report, "fixed", "settled_branches")[0];
        assert_eq!(
            ["branch", "condition", "value"].map(|key| &settled[key]),
            [&branch, &condition, &Value::from("false")]
        );
        let text = value_report(&paths, "text");
        let line = format!("fixed  {}  branch always false", branch.as_str().unwrap());
        assert!(text.lines().any(|own| own == line), "{line}\n{text}");
    }
}
