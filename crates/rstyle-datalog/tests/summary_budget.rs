//! Reduced call graphs for the Go receiver and Rust capture that exhausted
//! the conditional summary budget in the two workspaces.
use rstyle_core::cpg::model::Document;
use rstyle_datalog::{CpgEngine, EmitLayers};
use serde_json::{Value, json};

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

// Six levels give 64 alternatives. The seventh (stmt or the closure body)
// still has only 64 per site. All 128 first meet at the outer invocation.
fn document(language: &str, leaf: &str, mut methods: Vec<Value>) -> Document {
    for i in 0..6 {
        let next = format!("route{}", i + 1);
        let callee = if i == 5 { leaf } else { &next };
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

fn go_document() -> Document {
    let methods = vec![
        stmts().method(STMTS),
        branch("entry", "route0").method(STMT),
    ];
    document("go", REFER, methods)
}

#[test]
fn go_stmt_routes_keep_the_loop_guard_on_the_receiver() {
    let engine = engine(go_document());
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
    assert_eq!(report.tables[2].rows.len(), 128);
    assert_eq!(json!(report.tables[3].rows), json!([["widened", 1]]));
}

#[test]
fn rust_closure_routes_widen_only_at_invocation_of_the_captured_receiver() {
    let engine = engine(document(
        "rust",
        LOCAL_ID,
        vec![flat_map().method(FLAT_MAP)],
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
    assert_eq!(report.tables[1].rows.len(), 128);
}

#[test]
fn strict_cli_preserves_queries_before_and_after_an_overflow() {
    let file = std::env::temp_dir().join(format!("rstyle-budget-{}.cpg.json", std::process::id()));
    std::fs::write(&file, serde_json::to_vec(&go_document()).unwrap()).unwrap();
    let output = strict_batch().arg(&file).output().unwrap();
    std::fs::remove_file(file).unwrap();
    check_batch(output);
}

fn strict_batch() -> std::process::Command {
    let exact = r#"summary_precision("unrelated","entry",C,"exact","none")"#;
    let overflow = format!(r#"function_summary("{STMTS}",E,P,K,D,C)"#);
    let mixed = format!("{exact}; {overflow}; {exact}");
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_rstyle-datalog"));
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

fn check_batch(output: std::process::Output) {
    let errors = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(errors.contains(STMTS), "{errors}");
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
fn strict_rejection_skips_dependent_rules_before_evaluating_other_queries() {
    let source = r#"
        invalid(sum(P)) :- summary_precision(_,_,_,P,"alternative_budget").
        invalid(X);
        function_summary(F,_,_,_,_,C), F = "unrelated";
        value_entry("unrelated", E)
    "#;
    let (report, errors) = engine(go_document()).run_strict_batch(source).unwrap();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains(STMTS));
    assert_eq!(report.tables.len(), 2);
    assert_eq!(report.tables[0].rows.len(), 1);
    assert_eq!(json!(report.tables[1].rows), json!([["entry"]]));
}
