//! Demand traces without a verdict query. The outer CFG and the chain of
//! summary applications provide different kinds of evidence for one case.

use std::path::Path;

use rstyle_datalog::{CpgEngine, EmitLayers, RunReport};
use serde_json::{Value, json};

const MODEL: &str = r#"
    summary_model("go::example.org/summary.Close",0,"changes","closed").
"#;

fn run(file: &str, source: &str) -> RunReport {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
    let engine = CpgEngine::from_paths_for_query(&[path], source).unwrap();
    engine.run(source).unwrap()
}

fn close(name: &str, query: &str) -> RunReport {
    let program = format!(
        r#"
        {MODEL}
        summary_path_candidate(F,E,E,-1,A,C) :-
            value_entry(F,E), F = "go::example.org/summary.{name}",
            function_summary(F,E,_,"changes","closed",C),
            summary_evidence(F,E,C,A,_,_).
        {query}
    "#
    );
    run("tests/data/summary-go.cpg.json", &program)
}

#[test]
fn a_loop_trace_keeps_the_second_visit_and_its_repeated_edges() {
    let source = r#"
        path_candidate("go::example.org/handles.Loop","fe871475d.entry","fe871475d.n3","fe871475d.n3").
        path_trace(_,_,_,_,Step,From,To,Kind)
    "#;
    let report = run("tests/data/handles-go.cpg.json", source);
    let rows = &report.tables[0].rows;
    let nodes = [
        "entry", "n0", "n1", "n2", "n3", "n4", "n5", "n6", "n7", "n8", "n9", "n10", "n0", "n1",
        "n2", "n3",
    ];
    assert_eq!(rows.len(), nodes.len() - 1);
    for (step, pair) in nodes.windows(2).enumerate() {
        let from = format!("fe871475d.{}", pair[0]);
        let to = format!("fe871475d.{}", pair[1]);
        let kind = if pair[0] == "n0" { "true" } else { "normal" };
        assert_eq!(json!(rows[step]), json!([step, from, to, kind]));
    }
}

#[test]
fn integer_witnesses_satisfy_the_selected_branch_and_omit_unconstrained_inputs() {
    let source = r#"
        path_candidate("go::example.org/values.descend","fb98d7fcc.entry","fb98d7fcc.n0","fb98d7fcc.n2").
        path_candidate("go::example.org/values.descend","fb98d7fcc.entry","fb98d7fcc.n0","fb98d7fcc.n3").
        path_candidate("go::example.org/values.descend","fb98d7fcc.entry","fb98d7fcc.n0","fb98d7fcc.n7").
        path_witness(_,_,_,Target,Symbol,Value)
    "#;
    let report = run(
        "../../tests/frontends/go/testdata/go-values.cpg.json.zst",
        source,
    );
    let rows = &report.tables[0].rows;
    assert_eq!(rows.len(), 2);
    assert_eq!(json!(rows[0]), json!(["fb98d7fcc.n3", "fb98d7fcc.s0", "0"]));
    let other = rows[1][2].to_string().parse::<i64>().unwrap();
    assert_ne!(other, 0);
    assert_eq!(
        json!(rows[1]),
        json!(["fb98d7fcc.n7", "fb98d7fcc.s0", other.to_string()])
    );
}

#[test]
fn nested_calls_keep_caller_edges_separate_from_summary_frames() {
    let report = close(
        "Outer",
        r#"
        summary_path_trace(_,_,_,_,_,_,Step,From,To,Kind);
        summary_path_witness(_,_,_,_,_,_,Symbol,Value);
        summary_path_frame(_,_,_,_,_,_,Endpoint,Depth,Owner,Entry,Site,Kind)
    "#,
    );
    assert_eq!(
        json!(report.tables[0].rows),
        json!([
            [0, "f6445f892.entry", "f6445f892.n0", "normal"],
            [1, "f6445f892.n0", "f6445f892.n1", "true"],
            [2, "f6445f892.n1", "f6445f892.n2", "normal"],
            [3, "f6445f892.n2", "f6445f892.n3", "normal"],
            [4, "f6445f892.n3", "f6445f892.n4", "normal"],
            [5, "f6445f892.n4", "f6445f892.n5", "normal"]
        ])
    );
    // The caller tests the first flag. The second comes from Maybe through
    // Swap, where the argument order differs from the caller's.
    assert_eq!(
        json!(report.tables[1].rows),
        json!([["f6445f892.s0", "1"], ["f6445f892.s2", "1"]])
    );
    let outer = "go::example.org/summary.Outer";
    let swap = "go::example.org/summary.Swap";
    let maybe = "go::example.org/summary.Maybe";
    assert_eq!(
        json!(report.tables[2].rows),
        json!([
            ["then", 0, outer, "f6445f892.entry", "f6445f892.n5", "call"],
            ["then", 1, swap, "fdd95534d.entry", "fdd95534d.n3", "call"],
            [
                "then",
                2,
                maybe,
                "f44961c42.entry",
                "f44961c42.n9",
                "effect"
            ]
        ])
    );
}

#[test]
fn each_effect_has_its_own_endpoint_and_depth() {
    let source = r#"
        summary_model("go::example.org/summary.Use",0,"requires","open").
        summary_path_candidate(F,E,A,X,B,Y) :-
            F = "go::example.org/summary.Swap", value_entry(F,E),
            call_summary(F,A,0,"changes","closed",X),
            call_summary(F,B,0,"requires","open",Y).
        summary_path_frame(_,_,_,_,_,_,Endpoint,Depth,_,_,Site,Kind)
    "#;
    let report = run(
        "tests/data/summary-go.cpg.json",
        &format!("{MODEL}{source}"),
    );
    assert_eq!(
        json!(report.tables[0].rows),
        json!([
            ["first", 0, "fdd95534d.n3", "call"],
            ["first", 1, "f44961c42.n9", "effect"],
            ["then", 0, "fdd95534d.n7", "effect"]
        ])
    );
}

#[test]
fn captured_effects_switch_body_entry_without_changing_owner() {
    let report = close(
        "Immediate",
        "summary_path_frame(_,_,_,_,_,_,_,Depth,Owner,Entry,Site,Kind)",
    );
    let owner = "go::example.org/summary.Immediate";
    assert_eq!(
        json!(report.tables[0].rows),
        json!([
            [0, owner, "f7cabab66.entry", "f7cabab66.n7", "direct"],
            [1, owner, "f7cabab66.n6.entry", "f7cabab66.n3", "effect"]
        ])
    );
}

#[test]
fn recursive_and_direct_alternatives_keep_distinct_finite_derivations() {
    let report = close(
        "Recur",
        r#"
        summary_path_frame(_,_,_,_,Call,_,_,Depth,_,_,Site,Kind);
        summary_path_witness(_,_,_,_,Call,_,Symbol,Value)
    "#,
    );
    assert_eq!(
        json!(report.tables[0].rows),
        json!([
            ["fd17b4d87.n14", 0, "fd17b4d87.n14", "call"],
            ["fd17b4d87.n14", 1, "fd17b4d87.n3", "effect"],
            ["fd17b4d87.n3", 0, "fd17b4d87.n3", "effect"]
        ])
    );
    assert_eq!(
        json!(report.tables[1].rows),
        json!([
            ["fd17b4d87.n14", "fd17b4d87.s1", "0"],
            ["fd17b4d87.n3", "fd17b4d87.s1", "1"]
        ])
    );
}

fn call_nodes(site: &str, args: &[&str]) -> Vec<Value> {
    let node = |id: &str, kind: &str, children: Value| {
        json!({
            "id": id, "kind": kind, "original_kind": kind, "children": children,
            "provenance": {"origin":"source"}
        })
    };
    let mut nodes = vec![node(&format!("{site}.head"), "identifier", json!([]))];
    for (i, &arg) in args.iter().enumerate() {
        let id = format!("{site}.{i}");
        let mut operand = node(&id, "identifier", json!([]));
        if arg == "0" {
            operand["kind"] = json!("literal");
            operand["value"] = json!({"kind":"integer","value":"0"});
        }
        nodes.push(operand);
    }
    let children = nodes.iter().map(|n| n["id"].clone()).collect();
    nodes.push(node(site, "call", Value::Array(children)));
    nodes
}

fn wrapper(name: &str, params: &[&str], callee: &str, calls: &[(&str, &[&str])]) -> Value {
    let span = json!({"file":"file:summary.go","start":0,"end":1});
    let parameters: Vec<_> = params
        .iter()
        .enumerate()
        .map(|(i, id)| json!({"position":i,"symbol":id,"type":"t6da88c34","span":span}))
        .collect();
    let symbols: Vec<_> = params.iter().map(|id| {
        json!({"id":id,"name":id,"kind":"parameter","scope":name,"mutable":false,"type":"t6da88c34"})
    }).collect();
    let mut nodes: Vec<_> = calls
        .iter()
        .flat_map(|(site, args)| call_nodes(site, args))
        .collect();
    let sites: Vec<_> = calls.iter().map(|(site, _)| site).collect();
    nodes.push(
        json!({"id":"body","kind":"block","original_kind":"BlockStmt",
        "children":sites,"provenance":{"origin":"source"}}),
    );
    let ids: Vec<_> = std::iter::once("entry")
        .chain(nodes.iter().map(|n| n["id"].as_str().unwrap()))
        .chain(["exit"])
        .collect();
    let edges: Vec<_> = ids.windows(2).map(|pair| {
        json!({"id":format!("edge.{}",pair[0]),"source":pair[0],"target":pair[1],"kind":"normal"})
    }).collect();
    let refs: Vec<_> = sites
        .iter()
        .map(|site| {
            json!({"node":site,"status":"resolved",
        "dispatch":"static","target":{"kind":"definition","id":callee}})
        })
        .collect();
    let accesses: Vec<_> = calls
        .iter()
        .flat_map(|(site, args)| {
            args.iter()
                .enumerate()
                .filter(|(_, id)| **id != "0")
                .map(move |(i, id)| json!({"node":format!("{site}.{i}"),"symbol":id,"mode":"read"}))
        })
        .collect();
    json!({"id":name,"name":name,"definition":name,"span":span,
        "signature":{"span":span,"parameters":parameters,"result":"t2e38e77b","generics":[],
            "lifetimes":[],"outlives":[],"modifiers":[]},
        "symbols":symbols,"root":"body","nodes":nodes,"refs":refs,"accesses":accesses,
        "places":[],"values":[],"cfg":{"entry":"entry","edges":edges,
            "exits":[{"id":"exit","kind":"normal"}]}})
}

// The same handle reaches the same sink site along two separate routes.
// Its operand position at the sink determines which route explains the effect.
#[test]
fn distinct_sink_operands_preserve_their_own_intermediate_call_sites() {
    let mut doc: Value = serde_json::from_str(include_str!("data/summary-go.cpg.json")).unwrap();
    let definitions: Vec<_> = ["outer", "mid", "leaf", "sink"]
        .iter()
        .map(|id| json!({"id":id,"name":id,"kind":"function","scope":"unit","stable_identity":id}))
        .collect();
    doc["unit"]["definitions"] = json!(definitions);
    doc["unit"]["functions"] = json!([
        wrapper("outer", &["h"], "mid", &[("invoke", &["h"])]),
        wrapper(
            "mid",
            &["h"],
            "leaf",
            &[("S1", &["h", "0"]), ("S2", &["0", "h"])]
        ),
        wrapper("leaf", &["a", "b"], "sink", &[("apply", &["a", "b"])])
    ]);
    let source = r#"
        summary_model("sink",0,"requires","open").
        summary_model("sink",1,"transfers","release").
        summary_path_candidate("outer",E,E,-1,"invoke",C) :-
            function_summary("outer",E,0,_,_,C).
        route(K,N) :- function_summary("outer",E,0,K,_,C),
            summary_path_frame("outer",E,_,_,_,C,"then",1,"mid",_,N,"call").
        route(Kind,Site); function_summary("outer",_,0,_,_,Case)
    "#;
    let mut layers = EmitLayers::empty();
    layers.add_predicate("summary_path_frame");
    let engine =
        CpgEngine::from_documents_with_layers(&[serde_json::from_value(doc).unwrap()], layers)
            .unwrap();
    let report = engine.run(source).unwrap();
    assert_eq!(report.tables[1].rows.len(), 2);
    assert_eq!(
        json!(report.tables[0].rows),
        json!([["requires", "S1"], ["transfers", "S2"]])
    );
}

#[test]
fn documented_trace_resolves_the_call_sites_in_source_order() {
    let source = include_str!("../examples/close-trace.dl");
    let result = run("tests/data/summary-go.cpg.json", source);
    let tables = result.tables;
    assert_eq!(tables[0].rows.len(), 1);
    let case = &tables[0].rows[0][0];
    assert_eq!(
        json!(tables[1].rows),
        json!([[case, 0, "1"], [case, 2, "1"]])
    );
    let name = |n: &str| format!("go::example.org/summary.{n}");
    assert_eq!(
        json!(tables[2].rows),
        json!([
            [case, 0, name("Outer"), 18, name("Swap"), "call"],
            [case, 1, name("Swap"), 15, name("Maybe"), "call"],
            [case, 2, name("Maybe"), 13, name("Close"), "effect"]
        ])
    );
    assert_eq!(tables[3].rows.len(), 6);
}
