//! Reduced call graphs for the Go receiver and Rust capture that exhausted
//! the conditional summary budget in the two workspaces.
use rstyle_core::cpg::model::Document;
use rstyle_datalog::{CpgEngine, EmitLayers};
use serde_json::{Value, json};
use std::num::NonZeroUsize;
use std::process::{Command, Output};

const STMTS: &str = "go::github.com/rstyled/rstyle-go/native.(*cpgBody).stmts";
const STMT: &str = "go::github.com/rstyled/rstyle-go/native.(*cpgBody).stmt";
const REFER: &str = "go::github.com/rstyled/rstyle-go/native.(*cpgBody).refer";
const FLAT_MAP: &str = "rstyle_core::cpg::bounds::chains::{impl#0}::flat_map";
const LOCAL_ID: &str = "rstyle_core::cpg::bounds::primitive::{impl#0}::local_id";

fn node(id: &str, kind: &str, children: &[&str]) -> Value {
    json!({"id": id, "kind": kind, "original_kind": kind, "children": children,
           "provenance": {"origin": "source"}})
}

fn call(site: &str, callee: &str) -> Value {
    json!({"node": site, "status": "resolved", "dispatch": "method",
           "target": {"kind": "definition", "id": callee}})
}

fn graph(entry: &str, edges: &[(&str, &str, &str)]) -> Value {
    let exit = entry.replace("entry", "exit");
    let edges: Vec<_> = edges
        .iter()
        .enumerate()
        .map(|(i, &(source, kind, target))| {
            let target = if target == "exit" { &exit } else { target };
            json!({"id": format!("{entry}.{i}"), "source": source, "kind": kind, "target": target})
        })
        .collect();
    json!({"entry": entry, "exits": [{"id": exit, "kind": "normal"}], "edges": edges})
}

struct Body {
    nodes: Vec<Value>,
    reads: Vec<&'static str>,
    refs: Vec<Value>,
    cfg: Value,
}

impl Body {
    fn method(self, name: &str) -> Value {
        let span = json!({"file": "file", "start": 0, "end": 1});
        let accesses: Vec<_> = self
            .reads
            .iter()
            .map(|id| json!({"node": id, "symbol": "self", "mode": "read"}))
            .collect();
        json!({
            "id": name, "definition": name, "name": name, "span": span,
            "signature": {"span": span, "receiver": {"symbol": "self", "type": "ptr"},
                          "parameters": [], "result": "unit", "generics": [],
                          "lifetimes": [], "outlives": [], "modifiers": []},
            "symbols": [{"id": "self", "name": "self", "kind": "receiver",
                         "scope": name, "mutable": false, "type": "ptr"}],
            "root": self.nodes[0]["id"], "nodes": self.nodes, "cfg": self.cfg,
            "accesses": accesses, "refs": self.refs, "places": [], "values": []
        })
    }
}

fn dereference() -> Body {
    let mut deref = node("deref", "operator", &["base"]);
    deref["operator"] = json!("deref");
    Body {
        nodes: vec![deref, node("base", "identifier", &[])],
        reads: vec!["base"],
        refs: vec![],
        cfg: graph(
            "entry",
            &[
                ("entry", "normal", "base"),
                ("base", "normal", "deref"),
                ("deref", "normal", "exit"),
            ],
        ),
    }
}

// Independent tests guard two calls on the same receiver. Neither test
// implies the other, and skipping both calls is possible.
fn branch(entry: &str, next: &str) -> Body {
    Body {
        nodes: vec![
            node("branch", "block", &["first", "second"]),
            node("first", "if", &["p", "left"]),
            node("p", "identifier", &[]),
            node("left", "call", &["a"]),
            node("a", "identifier", &[]),
            node("second", "if", &["q", "right"]),
            node("q", "identifier", &[]),
            node("right", "call", &["b"]),
            node("b", "identifier", &[]),
        ],
        reads: vec!["a", "b"],
        refs: vec![call("left", next), call("right", next)],
        cfg: graph(
            entry,
            &[
                (entry, "normal", "p"),
                ("p", "true", "a"),
                ("a", "normal", "left"),
                ("left", "normal", "q"),
                ("p", "false", "q"),
                ("q", "true", "b"),
                ("b", "normal", "right"),
                ("right", "normal", "exit"),
                ("q", "false", "exit"),
            ],
        ),
    }
}

fn stmts() -> Body {
    Body {
        nodes: vec![
            node("loop", "for", &["more", "stmt"]),
            node("more", "identifier", &[]),
            node("stmt", "call", &["receiver", "s"]),
            node("receiver", "identifier", &[]),
            node("s", "identifier", &[]),
        ],
        reads: vec!["receiver"],
        refs: vec![call("stmt", STMT)],
        cfg: graph(
            "entry",
            &[
                ("entry", "normal", "more"),
                ("more", "false", "exit"),
                ("more", "true", "receiver"),
                ("receiver", "normal", "s"),
                ("s", "normal", "stmt"),
                ("stmt", "normal", "more"),
            ],
        ),
    }
}

fn flat_map() -> Body {
    let mut inner = branch("closure.entry", "route0");
    inner.cfg["node"] = json!("closure");
    let mut closure = node("closure", "closure", &["branch"]);
    closure["captures"] = json!([{"symbol": "self", "type": "ptr", "mode": "exclusive"}]);
    let mut cfg = graph(
        "entry",
        &[
            ("entry", "normal", "closure"),
            ("closure", "normal", "invoke"),
            ("invoke", "normal", "exit"),
        ],
    );
    cfg["closures"] = json!([inner.cfg]);
    let invoke = node("invoke", "call", &["closure"]);
    let reference = json!({
        "node": "invoke", "status": "resolved", "dispatch": "function_value", "closure": "closure"
    });
    Body {
        nodes: [invoke, closure].into_iter().chain(inner.nodes).collect(),
        reads: inner.reads.into_iter().chain(["closure"]).collect(),
        refs: inner.refs.into_iter().chain([reference]).collect(),
        cfg,
    }
}

// Each level doubles the alternatives. The two sites in stmt or the closure
// body first combine at the outer invocation, giving 2^(levels + 1) cases.
fn document(language: &str, leaf: &str, mut methods: Vec<Value>, levels: usize) -> Document {
    for i in 0..levels {
        let next = format!("route{}", i + 1);
        let callee = if i + 1 == levels { leaf } else { &next };
        methods.push(branch("entry", callee).method(&format!("route{i}")));
    }
    methods.extend([
        dereference().method(leaf),
        dereference().method("unrelated"),
    ]);
    let definitions: Vec<_> = methods
        .iter()
        .map(|method| {
            let id = &method["id"];
            json!({"id": id, "kind": "method", "name": id, "scope": "unit", "stable_identity": id})
        })
        .collect();
    serde_json::from_value(json!({
        "schema_version": "0.1.0", "layout": "bundled", "document": "unit",
        "profile": {"id": "compat.cpg", "version": "0.1.0"},
        "producer": {"name": "test", "version": "1", "namespace": "test"},
        "coverage": {"capabilities": {}, "layers": {}},
        "unit": {
            "id": "unit", "language": {"name": language, "version": "1"},
            "toolchain": {"name": "test", "version": "1"},
            "target": {"triple": "test", "pointer_width": 64}, "configuration": [],
            "semantics": {"integer_overflow": "wrapping", "exceptions": "none"},
            "files": [], "namespaces": [], "imports": [], "values": [], "instances": [],
            "types": [{"id": "ptr", "kind": "pointer", "spelling": "*T"},
                      {"id": "unit", "kind": "unit", "spelling": "()"}],
            "definitions": definitions, "functions": methods
        }
    }))
    .unwrap()
}

fn engine(doc: Document) -> CpgEngine {
    let mut layers = EmitLayers::empty();
    layers.add_predicate("summary_precision");
    CpgEngine::from_documents_with_layers(&[doc], layers).unwrap()
}

fn check_overflow(engine: &CpgEngine, caller: &str, site: &str, leaf: &str) {
    let query = format!(
        r#"
        valid(F,E,S,O,N,P,R) :-
            function_summary(F,E,0,"requires","valid",C),
            summary_evidence(F,E,C,S,O,N), summary_precision(F,E,C,P,R).
        valid("{caller}","entry",S,O,N,P,R);
        valid("unrelated","entry",S,O,N,P,R);
        summary_precision("{caller}","entry",C,P,R)
    "#
    );
    let positive = format!(r#"function_summary("{caller}","entry",0,"requires","valid",C)"#);
    let error = engine.run_strict(&positive).unwrap_err();
    assert!(error.contains(caller), "{error}");
    assert!(error.contains("exceeds 128 "), "{error}");
    let report = engine.run(&query).unwrap();
    assert_eq!(report.widened_functions, [caller]);
    assert_eq!(
        json!(report.tables[0].rows),
        json!([[site, leaf, "deref", "widened", "alternative_budget"]])
    );
    assert_eq!(
        json!(report.tables[1].rows),
        json!([["deref", "unrelated", "deref", "exact", "none"]])
    );
    assert_eq!(report.tables[2].rows.len(), 1);

    let exact = r#"summary_precision("unrelated","entry",C,"exact","none")"#;
    let report = engine.run_strict(exact).unwrap();
    assert_eq!(report.tables[0].rows.len(), 1);

    let missing = r#"
        missing(F) :- value_entry(F,E), !function_summary(F,E,0,"requires","valid",_).
        missing(F)
    "#;
    let report = engine.run(missing).unwrap();
    assert!(report.tables[0].rows.is_empty());
    assert_eq!(report.widened_functions, [caller]);
    let error = engine.run_strict(missing).unwrap_err();
    assert!(error.contains(caller), "{error}");
}

fn go_document(levels: usize) -> Document {
    let methods = vec![
        stmts().method(STMTS),
        branch("entry", "route0").method(STMT),
    ];
    document("go", REFER, methods, levels)
}

#[test]
fn engine_keeps_128_cases_by_default_and_applies_overrides_per_engine() {
    let exact = format!(r#"summary_precision("{STMTS}","entry",C,"exact","none")"#);
    let default = engine(go_document(6));
    let report = default.run_strict(&exact).unwrap();
    assert_eq!(report.tables[0].rows.len(), 128);

    let lowered = default.with_summary_alternatives(NonZeroUsize::new(127).unwrap());
    let error = lowered.run_strict(&exact).unwrap_err();
    assert!(
        error.contains(STMTS) && error.contains("exceeds 127 "),
        "{error}"
    );
    assert_eq!(lowered.run(&exact).unwrap().widened_functions, [STMTS]);

    let raised = engine(go_document(7)).with_summary_alternatives(NonZeroUsize::new(256).unwrap());
    let report = raised.run_strict(&exact).unwrap();
    assert_eq!(report.tables[0].rows.len(), 256);
    assert_eq!(lowered.run(&exact).unwrap().widened_functions, [STMTS]);
}

#[test]
fn go_stmt_routes_keep_the_loop_guard_on_the_receiver() {
    let engine = engine(go_document(7));
    check_overflow(&engine, STMTS, "stmt", REFER);
    let query = format!(
        r#"
        cases(F, P, count(C)) :- summary_precision(F, _, C, P, _).
        summary_condition("{STMTS}","entry",_,Owner,Test,Truth);
        call_summary("{STMTS}","stmt",0,"requires","valid",C),
            summary_precision("{STMTS}","entry",C,"widened","alternative_budget");
        summary_precision("{STMT}","entry",C,"exact","none");
        cases("{STMTS}",Precision,Count)
    "#
    );
    let report = engine.run(&query).unwrap();
    assert_eq!(json!(report.tables[0].rows), json!([[STMTS, "more", 1]]));
    assert_eq!(report.tables[1].rows.len(), 1);
    assert_eq!(report.tables[2].rows.len(), 256);
    assert_eq!(json!(report.tables[3].rows), json!([["widened", 1]]));
}

#[test]
fn rust_closure_routes_widen_only_at_invocation_of_the_captured_receiver() {
    let engine = engine(document(
        "rust",
        LOCAL_ID,
        vec![flat_map().method(FLAT_MAP)],
        7,
    ));
    check_overflow(&engine, FLAT_MAP, "invoke", LOCAL_ID);
    let query = format!(
        r#"
        summary_condition("{FLAT_MAP}","entry",_,Owner,Test,Truth);
        summary_precision("{FLAT_MAP}","closure.entry",C,"exact","none")
    "#
    );
    let report = engine.run(&query).unwrap();
    assert!(report.tables[0].rows.is_empty());
    assert_eq!(report.tables[1].rows.len(), 256);
}

const BUDGET_ENV: &str = "RSTYLE_SUMMARY_ALTERNATIVES";

fn run_go(command: &mut Command, name: &str) -> Output {
    let pid = std::process::id();
    let file = std::env::temp_dir().join(format!("rstyle-budget-{pid}-{name}.cpg.json"));
    std::fs::write(&file, serde_json::to_vec(&go_document(6)).unwrap()).unwrap();
    let output = command.arg(&file).output().unwrap();
    std::fs::remove_file(file).unwrap();
    output
}

fn strict_batch() -> Command {
    let exact = r#"summary_precision("unrelated","entry",C,"exact","none")"#;
    let overflow = format!(r#"function_summary("{STMTS}",E,P,K,D,C)"#);
    let mixed = format!("{exact}; {overflow}; {exact}");
    let mut command = Command::new(env!("CARGO_BIN_EXE_rstyle-datalog"));
    command.env_remove(BUDGET_ENV);
    command.args([
        "--strict-summaries",
        "--json",
        "-q",
        exact,
        "-q",
        &overflow,
        "-q",
        &mixed,
    ]);
    command
}

#[test]
fn strict_cli_preserves_queries_before_and_after_an_overflow() {
    let output = run_go(strict_batch().env(BUDGET_ENV, "64"), "mixed");
    let errors = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(errors.contains(STMTS), "{errors}");
    assert!(errors.contains("exceeds 64 "), "{errors}");
    assert!(errors.contains("query#2: query 1"), "{errors}");
    assert!(errors.contains("query#3: query 2"), "{errors}");
    let batch: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0]["rule"], "query#1");
    assert_eq!(batch[1]["rule"], "query#3");
    let single = &batch[0]["report"]["tables"][0]["rows"];
    assert_eq!(single.as_array().unwrap().len(), 1);
    let mixed = batch[1]["report"]["tables"].as_array().unwrap();
    assert_eq!(mixed.len(), 2);
    assert!(mixed.iter().all(|t| &t["rows"] == single));
}

#[test]
fn cli_flag_takes_precedence_over_the_environment() {
    let mut cmd = strict_batch();
    cmd.env(BUDGET_ENV, "256")
        .args(["--summary-alternatives", "127"]);
    let output = run_go(&mut cmd, "override");
    assert!(!output.status.success());
    let errors = String::from_utf8(output.stderr).unwrap();
    assert!(
        errors.contains(STMTS) && errors.contains("exceeds 127 "),
        "{errors}"
    );
}

#[test]
fn cli_keeps_128_cases_by_default() {
    let output = run_go(&mut strict_batch(), "default");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && errors.is_empty(), "{errors}");
    let batch: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    let rows = &batch[1]["report"]["tables"][0]["rows"];
    assert_eq!(rows.as_array().unwrap().len(), 128);
}

#[test]
fn cli_rejects_invalid_budgets() {
    for value in ["0", "-1", "many"] {
        let mut cmd = strict_batch();
        cmd.args(["--summary-alternatives", value]);
        check_invalid_budget(&mut cmd, "--summary-alternatives");
    }
    check_invalid_budget(strict_batch().env(BUDGET_ENV, "0"), BUDGET_ENV);
}

fn check_invalid_budget(cmd: &mut Command, option: &str) {
    let output = run_go(cmd, "bad");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains(option));
}

#[test]
fn strict_rejection_skips_dependent_rules_before_evaluating_other_queries() {
    let source = r#"
        invalid(sum(P)) :- summary_precision(_,_,_,P,"alternative_budget").
        invalid(X);
        function_summary(F,_,_,_,_,C), F = "unrelated";
        value_entry("unrelated", E)
    "#;
    let (report, errors) = engine(go_document(7)).run_strict_batch(source).unwrap();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains(STMTS));
    assert_eq!(report.tables.len(), 2);
    assert_eq!(report.tables[0].rows.len(), 1);
    assert_eq!(json!(report.tables[1].rows), json!([["entry"]]));
}

#[test]
fn strict_path_selection_tracks_dependencies_on_widened_cases() {
    let source = format!(
        r#"
        path_candidate(F,E,E,N) :- summary_evidence(F,E,_,N,_,_).
        path_feasibility("{STMTS}",E,A,B,S,R);
        path_feasibility("unrelated",E,A,B,S,R)
        "#
    );
    let mut layers = EmitLayers::empty();
    layers.add_predicate("summary_evidence");
    layers.add_predicate("path_feasibility");
    let engine = CpgEngine::from_documents_with_layers(&[go_document(7)], layers).unwrap();
    let (report, errors) = engine.run_strict_batch(&source).unwrap();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains(STMTS));
    assert_eq!(report.tables.len(), 1);
    assert_eq!(
        json!(report.tables[0].rows),
        json!([["entry", "entry", "deref", "feasible", "witness"]])
    );
}

#[test]
fn widened_applications_remain_unknown_and_strict_mode_respects_selection() {
    let mut layers = EmitLayers::empty();
    layers.add_predicate("summary_path_feasibility");
    let engine = CpgEngine::from_documents_with_layers(&[go_document(7)], layers).unwrap();
    let program = format!(
        r#"
        summary_path_candidate(F,E,E,-1,N,C) :- summary_evidence(F,E,C,N,_,_).
        summary_path_feasibility("{STMTS}",_,_,_,_,_,S,R);
        summary_path_feasibility("unrelated",_,_,_,_,_,S,R)
        "#
    );
    let normal = engine.run(&program).unwrap();
    assert_eq!(
        json!(normal.tables[0].rows),
        json!([["unknown", "alternative_budget"]])
    );
    let (kept, errors) = engine.run_strict_batch(&program).unwrap();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains(STMTS));
    assert_eq!(json!(kept.tables[0].rows), json!([["feasible", "witness"]]));

    let filtered = r#"
        summary_path_candidate(F,E,E,-1,N,C) :-
          summary_evidence(F,E,C,N,_,_), F = "unrelated".
        summary_path_feasibility(_,_,_,_,_,_,S,R)
    "#;
    let exact = engine.run_strict(filtered).unwrap();
    assert_eq!(exact.tables[0].rows, kept.tables[0].rows);
}

#[test]
fn strict_mode_checks_literal_cases_and_skips_plain_sites() {
    let mut layers = EmitLayers::empty();
    layers.add_predicate("summary_path_feasibility");
    let engine = CpgEngine::from_documents_with_layers(&[go_document(7)], layers).unwrap();
    let source = format!(
        r#"
        summary_path_candidate("{STMTS}","entry","entry",-1,"stmt",0).
        summary_path_candidate("{STMTS}","entry","entry",-1,"stmt",-1).
        summary_path_feasibility(_,_,_,_,_,0,S,R);
        summary_path_feasibility(_,_,_,_,_,-1,S,R)
    "#
    );
    let (report, errors) = engine.run_strict_batch(&source).unwrap();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains(STMTS));
    assert_eq!(report.tables.len(), 1);
    assert_eq!(report.tables[0].rows.len(), 1);
}

#[test]
fn widened_cases_have_no_trace_and_strict_batches_keep_independent_evidence() {
    let mut layers = EmitLayers::empty();
    layers.add_predicate("summary_path_frame");
    let engine = CpgEngine::from_documents_with_layers(&[go_document(7)], layers).unwrap();
    let program = format!(
        r#"
        summary_path_candidate(F,E,E,-1,S,C) :- summary_evidence(F,E,C,S,_,_).
        summary_path_frame("unrelated",_,_,_,_,_,_,D,_,_,N,K);
        summary_path_frame("{STMTS}",_,_,_,_,_,_,D,_,_,N,K);
        summary_path_trace("{STMTS}",_,_,_,_,_,I,A,B,K);
        summary_path_witness("{STMTS}",_,_,_,_,_,S,V);
        summary_path_trace("unrelated",_,_,_,_,_,I,A,B,K)
    "#
    );
    let normal = engine.run(&program).unwrap();
    assert_eq!(
        json!(normal.tables[0].rows),
        json!([[0, "deref", "effect"]])
    );
    assert!(normal.tables[1..4].iter().all(|t| t.rows.is_empty()));
    let (strict, errors) = engine.run_strict_batch(&program).unwrap();
    assert_eq!(errors.len(), 3);
    assert!(errors.iter().all(|e| e.contains(STMTS)));
    assert_eq!(strict.tables.len(), 2);
    assert_eq!(strict.tables[0].rows, normal.tables[0].rows);
    assert_eq!(strict.tables[1].rows, normal.tables[4].rows);
    assert_eq!(strict.tables[1].rows.len(), 2);
}
