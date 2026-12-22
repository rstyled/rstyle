//! Query end-to-end summaries rather than depending on numeric case IDs.
use std::path::Path;

use rstyle_core::cpg::model::{Document, Function, Node, Unit};
use rstyle_datalog::{CpgEngine, EmitLayers};
use serde_json::{Value, json};

const CONTRACTS: &str = r#"
summary_model("go::example.org/summary.Close", 0, "requires", "open").
summary_model("go::example.org/summary.Close", 0, "changes", "closed").
summary_model("go::example.org/summary.Close", 0, "transfers", "release").
summary_model("go::example.org/summary.Take", 0, "transfers", "callee").
"#;

fn document() -> Document {
    serde_json::from_str(include_str!("data/summary-go.cpg.json")).unwrap()
}

fn engine(doc: Document) -> CpgEngine {
    let mut layers = EmitLayers::empty();
    layers.add_predicate("function_summary");
    CpgEngine::from_documents_with_layers(&[doc], layers).unwrap()
}

fn query(engine: &CpgEngine, name: &str, clause: &str) -> Value {
    let program = clause.replace("$f", &format!(r#""go::example.org/summary.{name}""#));
    json!(
        engine
            .run(&format!("{CONTRACTS}\n{program}"))
            .unwrap()
            .tables[0]
            .rows
    )
}

fn summary(engine: &CpgEngine, name: &str) -> Value {
    query(engine, name, "function_summary($f,_,P,K,D,_)")
}

fn guards(engine: &CpgEngine, name: &str) -> Value {
    query(
        engine,
        name,
        r#"
    release(P,G,T) :- function_summary($f,E,P,"changes","closed",C), summary_condition_param($f,E,C,G,T).
    release(Pos,Guard,Truth)"#,
    )
}

#[test]
fn preconditions_state_and_release_share_a_case_across_two_reordered_calls() {
    let engine = engine(document());
    let rows = query(
        &engine,
        "Outer",
        r#"
    release(P,G,T,S,O,N) :-
        function_summary($f,E,P,"requires","open",C),
        function_summary($f,E,P,"changes","closed",C),
        function_summary($f,E,P,"transfers","release",C),
        summary_condition_param($f,E,C,G,T),
        summary_evidence($f,E,C,S,O,N).
    release(P,G,T,S,O,N)"#,
    );
    assert_eq!(
        rows,
        json!([
            [
                1,
                0,
                1,
                "f6445f892.n5",
                "go::example.org/summary.Maybe",
                "f44961c42.n9"
            ],
            [
                1,
                2,
                1,
                "f6445f892.n5",
                "go::example.org/summary.Maybe",
                "f44961c42.n9"
            ]
        ])
    );
    assert_eq!(guards(&engine, "Swap"), json!([[2, 0, 1]]));
    assert_eq!(guards(&engine, "Disable"), json!([[1, 0, 0]]));
}

#[test]
fn known_boolean_arguments_discharge_guards_and_impossible_calls_disappear() {
    let engine = engine(document());
    assert_eq!(summary(&engine, "Constant"), json!([]));
    assert_eq!(summary(&engine, "Never"), json!([]));
    assert_eq!(summary(&engine, "Always"), summary(&engine, "Maybe"));
    assert_eq!(
        query(&engine, "Always", "summary_condition($f,_,_,F,N,T)"),
        json!([])
    );
    assert_eq!(guards(&engine, "Both"), json!([[0, 1, 0], [0, 1, 1]]));
}

#[test]
fn returned_formals_keep_their_own_guards_and_actuals() {
    let engine = engine(document());
    assert_eq!(summary(&engine, "PickNever"), json!([]));
    assert_eq!(summary(&engine, "PickAlways"), summary(&engine, "Maybe"));
    assert_eq!(guards(&engine, "PickFlag"), json!([[0, 1, 1]]));
    assert_eq!(guards(&engine, "ReleaseOne"), json!([[0, 2, 1], [1, 2, 0]]));
}

#[test]
fn call_effects_on_local_handles_are_queryable_without_inventing_a_formal() {
    let engine = engine(document());
    assert_eq!(summary(&engine, "Concrete"), json!([]));
    let rows = query(
        &engine,
        "Concrete",
        r#"
        local(S,C,G) :- call_summary($f,C,P,"changes","closed",K),
          value_pass($f,C,P,"call",S,_), summary_condition_param($f,_,K,G,1).
        local(Source,Call,Flag)"#,
    );
    assert_eq!(rows, json!([["fb0c53b97.n1", "fb0c53b97.n7", 0]]));
}

#[test]
fn field_guards_preserve_the_source_expression_and_receiver_binding() {
    let engine = engine(document());
    assert_eq!(
        summary(&engine, "Wrapped"),
        json!([[1, "changes", "Count"], [1, "requires", "valid"]])
    );
    let tests = query(
        &engine,
        "Wrapped",
        "summary_condition($f,_,_,Owner,Test,Truth)",
    );
    assert_eq!(
        tests,
        json!([["go::example.org/summary.Write", "f47cf6724.n2", 1]])
    );
    assert_eq!(
        query(
            &engine,
            "Method",
            r#"
        write(P,G) :- function_summary($f,E,P,"changes","Count",C), summary_condition_param($f,E,C,G,1).
        write(Receiver,Flag)"#
        ),
        json!([[1, 0]])
    );
    assert_eq!(summary(&engine, "Copy"), json!([]));
    assert_eq!(summary(&engine, "Local"), json!([[0, "requires", "valid"]]));
}

#[test]
fn reads_and_stores_require_valid_storage() {
    let engine = engine(document());
    assert_eq!(
        summary(&engine, "CopyTo"),
        json!([[0, "changes", "*"], [0, "requires", "valid"]])
    );
    assert_eq!(
        summary(&engine, "ReadVia"),
        json!([[0, "requires", "valid"]])
    );
    assert_eq!(summary(&engine, "Send"), json!([]));
}

#[test]
fn capturing_a_value_is_separate_from_invoking_the_closure() {
    let engine = engine(document());
    let outer = r#"function_summary($f,Entry,P,"changes","closed",_),value_entry($f,Entry)"#;
    assert_eq!(query(&engine, "Deferred", outer), json!([]));
    assert_eq!(
        query(
            &engine,
            "Deferred",
            r#"function_summary($f,Entry,P,"changes","closed",_)"#
        ),
        json!([["fc352958f.n5.entry", 0]])
    );
    for name in ["Immediate", "ViaLocal", "Relay"] {
        assert_eq!(guards(&engine, name), json!([[0, 1, 1]]), "{name}");
    }
}

#[test]
fn recursion_terminates_with_distinct_minimal_guard_sets() {
    let engine = engine(document());
    assert_eq!(guards(&engine, "Recur"), json!([[0, 1, 0], [0, 1, 1]]));
    let transfer = r#"summary_condition_param($f,_,_,G,T)"#;
    assert_eq!(query(&engine, "MutuallyB", transfer), json!([[1, 1]]));
    assert_eq!(query(&engine, "HandOff", transfer), json!([[0, 1]]));
    // One direct effect plus sixteen independently guarded recursive sites.
    let rows = query(
        &engine,
        "Many",
        r#"function_summary($f,_,0,"changes","closed",C)"#,
    );
    assert_eq!(rows.as_array().unwrap().len(), 17);
}

fn function<'a>(unit: &'a mut Unit, name: &str) -> &'a mut Function {
    unit.functions
        .iter_mut()
        .flatten()
        .find(|f| f.name == name)
        .unwrap()
}

fn node<'a>(f: &'a mut Function, id: &str) -> &'a mut Node {
    f.nodes.iter_mut().find(|n| n.id == id).unwrap()
}

#[test]
fn owned_arguments_and_returns_stop_at_the_correct_boundary() {
    let mut doc = document();
    let unit = doc.unit.as_mut().unwrap();
    let ty = unit.types.iter_mut().find(|t| t.id == "ted3acc8f").unwrap();
    ty.mode = Some("owned".into());
    let engine = engine(doc);
    assert_eq!(
        summary(&engine, "Borrow"),
        json!([[0, "transfers", "return"]])
    );
    assert_eq!(
        summary(&engine, "Send"),
        json!([[0, "requires", "owned"], [0, "transfers", "callee"]])
    );
    assert_eq!(
        query(
            &engine,
            "Send",
            r#"call_summary($f,_,0,"transfers",Where,_)"#
        ),
        json!([["callee"], ["return"]])
    );
    assert_eq!(
        query(
            &engine,
            "Escaped",
            r#"function_summary($f,E,0,"transfers","return",_)"#
        ),
        json!([["f49fe7993.n4.entry"]])
    );
}

#[test]
fn numeric_fields_use_place_evidence_when_the_base_type_is_missing() {
    let mut doc = document();
    let f = function(doc.unit.as_mut().unwrap(), "Write");
    node(f, "f47cf6724.n4").ty = None;
    let field = node(f, "f47cf6724.n5");
    field.member = None;
    field.member_index = Some(0);
    assert_eq!(
        summary(&engine(doc), "Write"),
        json!([[0, "changes", "0"], [0, "requires", "valid"]])
    );
}

#[test]
fn models_are_ground_validated_and_scoped_to_one_program() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/summary-go.cpg.json");
    let relation = r#"function_summary("go::example.org/summary.Maybe",_,P,K,D,_)"#;
    let engine = CpgEngine::from_paths_for_query(&[path], relation).unwrap();
    assert_eq!(
        summary(&engine, "Maybe"),
        json!([
            [0, "changes", "closed"],
            [0, "requires", "open"],
            [0, "transfers", "release"]
        ])
    );
    assert!(engine.run(relation).unwrap().tables[0].rows.is_empty());
    assert!(!engine.counts().contains_key("flow_hop"));
    for bad in [
        r#"summary_model("",0,"changes","closed")."#,
        r#"summary_model("f",0,"typo","x")."#,
        r#"summary_model(F,0,"changes","closed") :- value_entry(F,_)."#,
    ] {
        let error = engine.run(&format!("{bad} {relation}")).unwrap_err();
        assert!(error.contains("summary_model"), "{error}");
    }
}

fn partition(outer: bool) -> Document {
    let mut doc = document();
    let unit = doc.unit.as_mut().unwrap();
    unit.functions
        .as_mut()
        .unwrap()
        .retain(|f| (f.name == "Outer") == outer);
    doc
}

#[test]
fn resolved_calls_compose_across_documents() {
    let mut layers = EmitLayers::empty();
    layers.add_predicate("function_summary");
    let split = CpgEngine::from_documents_with_layers(&[partition(true), partition(false)], layers)
        .unwrap();
    assert_eq!(guards(&split, "Outer"), json!([[1, 0, 1], [1, 2, 1]]));
}

#[test]
fn conflicting_tests_on_a_return_or_an_intermediate_alias_do_not_leak() {
    let engine = engine(document());
    for name in ["Nested", "Infeasible", "AliasFlag"] {
        assert_eq!(summary(&engine, name), json!([]), "{name}");
    }
}

#[test]
fn ambiguous_argument_bindings_keep_the_predicate_opaque() {
    let mut doc = document();
    let f = function(doc.unit.as_mut().unwrap(), "Outer");
    let call = f
        .refs
        .iter_mut()
        .find(|r| r.node == "f6445f892.n5")
        .unwrap();
    call.arguments = Some(
        serde_json::from_value(json!([{"position":0},{"position":0},{"position":2}])).unwrap(),
    );
    let engine = engine(doc);
    assert_eq!(guards(&engine, "Outer"), json!([[1, 0, 1]]));
    assert_eq!(
        query(
            &engine,
            "Outer",
            r#"summary_condition($f,_,_,"go::example.org/summary.Maybe",Test,T)"#
        ),
        json!([["f44961c42.n1", 0]])
    );
}

#[test]
fn a_place_can_supply_an_implicit_pointer_write() {
    let mut doc = document();
    let f = function(doc.unit.as_mut().unwrap(), "CopyTo");
    let target = node(f, "f7dc5dd2a.n2");
    target.kind = rstyle_core::cpg::model::NodeKind::Cast;
    target.operator = None;
    assert_eq!(
        summary(&engine(doc), "CopyTo"),
        json!([[0, "changes", "*"], [0, "requires", "valid"]])
    );
}
