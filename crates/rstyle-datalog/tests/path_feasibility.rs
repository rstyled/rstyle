//! Candidate paths start at the selected body entry and visit two sites in order.
use rstyle_core::cpg::model::{Access, AccessMode, Document};
use rstyle_datalog::{CpgEngine, EmitLayers};
use serde_json::{Value, json};
use std::num::NonZeroUsize;

const SUMMARY: &str = include_str!("data/summary-go.cpg.json");
const EXCHANGE: &str = r#"
    path_candidate(F,E,A,B) :-
        value_entry(F,E), F = "go::example.org/summary.Exchange",
        value_call(F,A,"go::example.org/summary.Close"),
        value_call(F,B,"go::example.org/summary.Take").
    path_feasibility(_,_,A,B,Status,Reason)
"#;

fn engine(doc: Document) -> CpgEngine {
    let mut layers = EmitLayers::empty();
    layers.add_predicate("path_feasibility");
    layers.add_predicate("value_call");
    CpgEngine::from_documents_with_layers(&[doc], layers).unwrap()
}

fn query(engine: &CpgEngine, program: &str) -> Value {
    json!(engine.run(program).unwrap().tables[0].rows)
}

#[test]
fn opposite_flags_exclude_a_pair_of_calls_selected_by_a_rule() {
    let engine = engine(serde_json::from_str(SUMMARY).unwrap());
    assert_eq!(
        query(&engine, EXCHANGE),
        json!([["f41afc506.n3", "f41afc506.n12", "infeasible", "no_path"]])
    );
    let limited = engine.with_path_budget(NonZeroUsize::MIN);
    assert_eq!(
        query(&limited, EXCHANGE),
        json!([["f41afc506.n3", "f41afc506.n12", "unknown", "path_budget"]])
    );
}

#[test]
fn both_arms_reach_the_join_but_a_reverse_or_repeated_site_needs_a_loop() {
    let engine = engine(serde_json::from_str(SUMMARY).unwrap());
    let program = r#"
        path_candidate("go::example.org/summary.Exchange","f41afc506.entry","f41afc506.n3","f41afc506.n15").
        path_candidate("go::example.org/summary.Exchange","f41afc506.entry","f41afc506.n0","f41afc506.n12").
        path_candidate("go::example.org/summary.Exchange","f41afc506.entry","f41afc506.n12","f41afc506.n3").
        path_candidate("go::example.org/summary.Exchange","f41afc506.entry","f41afc506.n3","f41afc506.n3").
        path_feasibility(_,_,A,B,Status,_)
    "#;
    assert_eq!(
        query(&engine, program),
        json!([
            ["f41afc506.n0", "f41afc506.n12", "feasible"],
            ["f41afc506.n12", "f41afc506.n3", "infeasible"],
            ["f41afc506.n3", "f41afc506.n15", "feasible"],
            ["f41afc506.n3", "f41afc506.n3", "infeasible"]
        ])
    );
}

fn changed_exchange() -> Document {
    let mut doc: Document = serde_json::from_str(SUMMARY).unwrap();
    let functions = doc.unit.as_mut().unwrap().functions.as_mut().unwrap();
    let exchange = functions.iter_mut().find(|f| f.name == "Exchange").unwrap();
    exchange.accesses.push(Access {
        symbol: exchange.signature.parameters[1].symbol.clone(),
        node: "f41afc506.n7".into(),
        mode: AccessMode::Write,
    });
    doc
}

#[test]
fn a_write_invalidates_the_shared_boolean_constraint() {
    assert_eq!(
        query(&engine(changed_exchange()), EXCHANGE),
        json!([["f41afc506.n3", "f41afc506.n12", "unknown", "unsupported"]])
    );
}

#[test]
fn an_immutable_loop_condition_allows_repetition_but_blocks_a_later_exit() {
    let doc = serde_json::from_str(include_str!("data/handles-go.cpg.json")).unwrap();
    let program = r#"
        path_candidate("go::example.org/handles.Loop","fe871475d.entry","fe871475d.n3","fe871475d.n3").
        path_candidate("go::example.org/handles.Loop","fe871475d.entry","fe871475d.n3","fe871475d.exit").
        path_feasibility(_,_,_,B,Status,_)
    "#;
    assert_eq!(
        query(&engine(doc), program),
        json!([
            ["fe871475d.exit", "infeasible"],
            ["fe871475d.n3", "feasible"]
        ])
    );
}

#[test]
fn a_closure_path_belongs_only_to_the_closure_entry() {
    let engine = engine(serde_json::from_str(SUMMARY).unwrap());
    let program = r#"
        path_candidate("go::example.org/summary.Immediate","f7cabab66.entry","f7cabab66.n1","f7cabab66.n3").
        path_candidate("go::example.org/summary.Immediate","f7cabab66.n6.entry","f7cabab66.n1","f7cabab66.n3").
        path_feasibility(_,E,_,_,Status,Reason)
    "#;
    assert_eq!(
        query(&engine, program),
        json!([
            ["f7cabab66.entry", "unknown", "outside_body"],
            ["f7cabab66.n6.entry", "feasible", "witness"]
        ])
    );
}

// Reuse Write(c *Cell, n int) and its resolved nil definition. The first
// comparison guards the second, whose true edge reaches the selected site.
fn comparison_nodes(read: &Value, constant: &Value, ops: [&str; 2]) -> Value {
    let pair = |a: &str, b: &str, test: &str, op: &str| {
        let mut lhs = read.clone();
        lhs["id"] = json!(a);
        let mut rhs = constant.clone();
        rhs["id"] = json!(b);
        let guard = json!({"id": test, "kind": "operator", "original_kind": "BinaryExpr",
            "operator": op, "type": "t18bf8654", "children": [a,b], "provenance": {"origin":"source"}});
        [lhs, rhs, guard]
    };
    let a = pair("x", "a", "first", ops[0]);
    let b = pair("y", "b", "second", ops[1]);
    let root = json!({"id":"body", "kind":"block", "original_kind":"BlockStmt",
        "children":["first","second"], "provenance":{"origin":"source"}});
    json!(a.into_iter().chain(b).chain([root]).collect::<Vec<_>>())
}

fn comparison_body(write: &Value, pointer: bool, ops: [&str; 2]) -> Value {
    let nodes = &write["nodes"];
    let zero = json!({"kind":"literal","original_kind":"BasicLit","type":"t6da88c34","children":[],
        "value":{"kind":"integer","value":"0"}, "provenance":{"origin":"source"}});
    let (read, constant, symbol) = if pointer {
        (&nodes[0], &nodes[1], "f47cf6724.s0")
    } else {
        (&nodes[3], &zero, "f47cf6724.s1")
    };
    let mut refs: Vec<_> = ["x", "y"]
        .map(|node| json!({"node":node,"status":"resolved","target":{"kind":"symbol","id":symbol}}))
        .into();
    if pointer {
        refs.extend(["a","b"].map(|node|
            json!({"node":node,"status":"resolved","target":{"kind":"definition","id":"def:go::nil"}})
        ));
    }
    let accesses = ["x", "y"].map(|node| json!({"node":node,"symbol":symbol,"mode":"read"}));
    json!({"root":"body", "nodes":comparison_nodes(read, constant, ops),
    "refs":refs, "accesses":accesses, "places":[], "values":[],
    "cfg":{"entry":"entry","exits":[{"id":"exit","kind":"normal"}],"edges":[
        {"id":"a","source":"entry","kind":"normal","target":"first"},
        {"id":"b","source":"first","kind":"false","target":"exit"},
        {"id":"c","source":"first","kind":"true","target":"second"},
        {"id":"d","source":"second","kind":"true","target":"body"},
        {"id":"e","source":"second","kind":"false","target":"exit"},
        {"id":"f","source":"body","kind":"normal","target":"exit"}
    ]}})
}

fn comparisons(pointer: bool, ops: [&str; 2]) -> Value {
    let mut doc: Value = serde_json::from_str(SUMMARY).unwrap();
    let functions = doc["unit"]["functions"].as_array_mut().unwrap();
    functions.retain(|f| f["name"] == "Write");
    let patch = comparison_body(&functions[0], pointer, ops);
    functions[0]
        .as_object_mut()
        .unwrap()
        .extend(patch.as_object().unwrap().clone());
    let engine = engine(serde_json::from_value(doc).unwrap());
    let program = r#"
        path_candidate("go::example.org/summary.Write","entry","second","body").
        path_feasibility(_,_,_,_,Status,Reason)
    "#;
    query(&engine, program)
}

#[test]
fn a_pointer_cannot_be_both_nil_and_non_nil() {
    assert_eq!(
        comparisons(true, ["ne", "eq"]),
        json!([["infeasible", "no_path"]])
    );
    assert_eq!(
        comparisons(true, ["ne", "ne"]),
        json!([["feasible", "witness"]])
    );
}

#[test]
fn integer_intervals_can_touch_at_a_single_value() {
    assert_eq!(
        comparisons(false, ["ge", "lt"]),
        json!([["infeasible", "no_path"]])
    );
    assert_eq!(
        comparisons(false, ["ge", "le"]),
        json!([["feasible", "witness"]])
    );
}

#[test]
fn selection_is_query_local_and_duplicate_candidates_have_one_verdict() {
    let engine = engine(serde_json::from_str(SUMMARY).unwrap());
    let selected = r#"
        path_candidate("go::example.org/summary.Exchange","f41afc506.entry","f41afc506.n3","f41afc506.n12").
    "#;
    let verdicts = "path_feasibility(F,E,A,B,S,R)";
    let empty = format!(
        r#"
        path_candidate(F,E,A,B) :- value_entry(F,E), value_call(F,A,"absent"), value_call(F,B,_).
        {verdicts}
    "#
    );
    let report = engine
        .run(&format!("{selected}{selected}{verdicts}"))
        .unwrap();
    assert_eq!(report.tables[0].rows.len(), 1);
    assert_eq!(query(&engine, &empty), json!([]));
    assert_eq!(query(&engine, verdicts), json!([]));
}

#[test]
fn malformed_candidates_and_dependencies_on_results_are_rejected() {
    let engine = engine(serde_json::from_str(SUMMARY).unwrap());
    let feedback = r#"
        chosen(F,E,A,B) :- path_feasibility(F,E,A,B,_,_).
        path_candidate(F,E,A,B) :- chosen(F,E,A,B).
    "#;
    let forged = r#"path_feasibility("f","e","a","b","feasible","witness")."#;
    for (selection, diagnostic) in [
        (r#"path_candidate("f","e","a",4)."#, "string IDs"),
        (r#"path_candidate("f","e","a")."#, "arity"),
        (feedback, "cannot depend"),
        (
            "path_candidate(F,E,E,sum(S)) :- flow_member(F,E,S).",
            "candidate evaluation",
        ),
        (forged, "engine outputs"),
    ] {
        let source = format!("{selection} path_feasibility(F,E,A,B,S,R)");
        let error = engine.run(&source).unwrap_err();
        assert!(error.contains(diagnostic), "{selection} gave {error}");
    }
}

#[test]
fn repeated_documents_cannot_mix_guards_from_different_revisions() {
    let stable: Document = serde_json::from_str(SUMMARY).unwrap();
    let mut layers = EmitLayers::empty();
    layers.add_predicate("path_feasibility");
    layers.add_predicate("value_call");
    let run = |docs: &[Document]| {
        let engine = CpgEngine::from_documents_with_layers(docs, layers).unwrap();
        query(&engine, EXCHANGE)
    };
    let expected = json!([[
        "f41afc506.n3",
        "f41afc506.n12",
        "unknown",
        "conflicting_inputs"
    ]]);
    assert_eq!(run(&[stable.clone(), changed_exchange()]), expected);
    assert_eq!(run(&[changed_exchange(), stable.clone()]), expected);
    assert_eq!(run(&[stable.clone(), stable])[0][2], "infeasible");
}

#[test]
fn repeating_an_exit_is_impossible_even_with_conflicting_inputs_elsewhere() {
    let stable: Document = serde_json::from_str(SUMMARY).unwrap();
    let source = r#"
        path_candidate("go::example.org/summary.Write","f47cf6724.entry","f47cf6724.exit","f47cf6724.exit").
        path_feasibility(_,_,_,_,S,R)
    "#;
    let mut layers = EmitLayers::empty();
    layers.add_predicate("path_feasibility");
    let engine =
        CpgEngine::from_documents_with_layers(&[stable, changed_exchange()], layers).unwrap();
    assert_eq!(query(&engine, source), json!([["infeasible", "no_path"]]));
}

#[test]
fn trace_rows_are_read_only_and_cannot_select_more_candidates() {
    let engine = engine(serde_json::from_str(SUMMARY).unwrap());
    let feedback = r#"
        step(F,E,A,B) :- path_trace(F,E,A,B,_,_,_,_).
        path_candidate(F,E,A,B) :- step(F,E,A,B).
        path_witness(F,E,A,B,S,V)
    "#;
    assert!(
        engine
            .run(feedback)
            .unwrap_err()
            .contains("cannot depend on path_trace")
    );
    for name in ["path_witness", "rstyle_path_witness"] {
        let source = format!(r#"{name}("f","e","a","b","x","1"). path_witness(F,E,A,B,S,V)"#);
        assert!(engine.run(&source).unwrap_err().contains("engine outputs"));
    }
}

#[test]
fn a_trace_can_be_counted_without_leaking_into_another_evaluation() {
    let engine = engine(serde_json::from_str(SUMMARY).unwrap());
    let steps = r#"
        size(F,count(I)) :- path_trace(F,_,_,_,I,_,_,_).
        size(F,N)
    "#;
    let selected = r#"
        path_candidate("go::example.org/summary.Exchange","f41afc506.entry","f41afc506.entry","f41afc506.n0").
    "#;
    let result = query(&engine, &format!("{selected}{steps}"));
    assert_eq!(result, json!([["go::example.org/summary.Exchange", 1]]));
    assert_eq!(query(&engine, steps), json!([]));
}
