//! Dependence graphs derived from the example document. The fixture crate's
//! round trip against the driver (`cpg compare`) covers every other construct.

use super::dependence::Roles;
use super::{all_facts, layout};
use crate::facts::{EdgeKind, FnFacts, NodeKind, Pdg, PdgEdge};
use serde_json::{Value, json};

const EXAMPLE: &str = include_str!("testdata/example.cpg.json");

fn example() -> Value {
    serde_json::from_str(EXAMPLE).unwrap()
}

fn derived(document: Value) -> Result<Vec<FnFacts>, String> {
    all_facts(&layout::bundle(vec![document])?)
}

fn graphs(document: Value) -> Vec<FnFacts> {
    derived(document).unwrap()
}

fn graph(facts: &FnFacts) -> &Pdg {
    facts.pdg.as_ref().unwrap()
}

fn node<'d>(document: &'d mut Value, id: &str) -> &'d mut Value {
    let functions = document["unit"]["functions"].as_array_mut().unwrap();
    functions
        .iter_mut()
        .flat_map(|function| function["nodes"].as_array_mut().unwrap())
        .find(|node| node["id"] == id)
        .unwrap()
}

fn edge(from: usize, to: usize, kind: EdgeKind, arg_pos: usize) -> PdgEdge {
    PdgEdge {
        from,
        to,
        kind,
        arg_pos,
    }
}

#[test]
fn rule_facts_leave_graphs_out() {
    let facts = super::run_facts(vec![example()]).unwrap();
    assert!(facts.iter().all(|facts| facts.pdg.is_none()));
}

#[test]
fn calls_take_their_arguments_and_the_body_returns_its_value() {
    let facts = graphs(example());
    let top = graph(&facts[1]);
    let kinds: Vec<_> = top.nodes.iter().map(|node| node.kind).collect();
    use NodeKind::*;
    assert_eq!(kinds, [Param, Param, Call, Call, Lit, Return]);
    assert_eq!(
        top.nodes[2].callee_id.as_deref(),
        Some("core::cmp::Ord::min")
    );
    assert_eq!(top.nodes[3].callee_id.as_deref(), Some("example::larger"));
    let sig = top.nodes[3].callee_sig.as_ref().unwrap();
    assert_eq!((sig.params.len(), sig.generics), (2, 1));
    assert_eq!(
        (
            top.nodes[4].lit_kind.as_deref(),
            top.nodes[4].detail.as_str()
        ),
        (Some("path"), "LIMIT")
    );
    use EdgeKind::Data;
    assert_eq!(
        top.edges,
        [
            edge(0, 3, Data, 0),
            edge(1, 3, Data, 1),
            edge(2, 5, Data, 0),
            edge(3, 2, Data, 0),
            edge(4, 2, Data, 1),
        ]
    );
}

#[test]
fn iterations_bind_their_items_and_control_their_bodies() {
    let facts = graphs(example());
    let count = graph(&facts[2]);
    let kinds: Vec<_> = count.nodes.iter().map(|node| node.kind).collect();
    use NodeKind::*;
    assert_eq!(
        kinds,
        [
            Param, Lit, Iterate, Branch, Op, Op, Lit, Op, Lit, Op, Lit, Return
        ]
    );
    let details: Vec<_> = count
        .nodes
        .iter()
        .map(|node| node.detail.as_str())
        .collect();
    assert_eq!(
        details,
        [
            "", "0", "", "", "&&", ">", "LIMIT", "<", "10", "+=", "1", ""
        ]
    );
    use EdgeKind::{Ctrl, Data};
    for expected in [
        // The items come from the parameter, and `*item` reads the iteration.
        edge(0, 2, Data, 0),
        edge(2, 5, Data, 0),
        // The branch is inside the loop body; the increment inside the branch.
        edge(2, 3, Ctrl, 0),
        edge(3, 9, Ctrl, 0),
        // `total += 1`: the value before the place it writes.
        edge(10, 9, Data, 0),
        edge(1, 9, Data, 1),
        // The body returns `total`, bound to its initializer.
        edge(1, 11, Data, 0),
    ] {
        assert!(
            count.edges.contains(&expected),
            "{expected:?} in {:?}",
            count.edges
        );
    }
}

/// Adds the call to a destructor, with the span and the type of the node it's added for.
fn add_destructor(function: &mut Value, call: &str, node: &str, operand: &str) {
    let nodes = function["nodes"].as_array_mut().unwrap();
    let place = nodes.iter().find(|it| it["id"] == node).unwrap();
    let (span, ty) = (place["span"].clone(), place["type"].clone());
    let callee = format!("{call}.callee");
    let lowering = json!({"origin": "desugaring", "construct": "scope"});
    nodes.push(json!({
        "id": callee, "kind": "identifier", "original_kind": "Added", "type": "type:unit",
        "span": span, "synthetic": true, "children": [], "provenance": lowering,
    }));
    nodes.push(json!({
        "id": call, "kind": "call", "original_kind": "Added", "type": ty,
        "span": span, "synthetic": true, "children": [callee, operand], "provenance": lowering,
    }));
    function["refs"].as_array_mut().unwrap().push(json!({
        "node": call, "status": "unresolved", "dispatch": "function_value",
        "reason": "stands in for a destructor",
    }));
}

/// Wraps a node in the call to a destructor, as a frontend does for a temporary's expression.
fn destroyed_after(document: &mut Value, function: usize, id: &str, wrapper: &str) {
    let function = &mut document["unit"]["functions"][function];
    for parent in function["nodes"].as_array_mut().unwrap() {
        for child in parent["children"].as_array_mut().unwrap() {
            if *child == id {
                *child = json!(wrapper);
            }
        }
    }
    add_destructor(function, wrapper, id, id);
}

/// `total = 1` where the example has `total += 1`.
fn replacing() -> Value {
    let mut document = example();
    let assignment = node(&mut document, "count.add").as_object_mut().unwrap();
    assignment.insert("kind".into(), json!("assignment"));
    assignment.remove("operator");
    let function = &mut document["unit"]["functions"][2];
    for (table, mode) in [("accesses", "mode"), ("places", "access")] {
        let rows = function[table].as_array_mut().unwrap();
        let row = rows.iter_mut().find(|it| it["node"] == "count.total_write");
        row.unwrap()[mode] = json!("write");
    }
    document
}

/// Destroys what `total` still holds, in a call after the children of the assignment to it.
fn destroyed_before_the_write(document: &mut Value) {
    let mut held = node(document, "count.total_write").clone();
    held["id"] = json!("held");
    held["synthetic"] = json!(true);
    held["provenance"] = json!({"origin": "desugaring", "construct": "scope"});
    let assignment = node(document, "count.add");
    let children = assignment["children"].as_array_mut().unwrap();
    children.push(json!("destroyed"));

    let function = &mut document["unit"]["functions"][2];
    function["nodes"].as_array_mut().unwrap().push(held);
    function["refs"].as_array_mut().unwrap().push(json!({
        "node": "held", "status": "resolved", "target": {"kind": "symbol", "id": "count.total"},
    }));
    function["accesses"].as_array_mut().unwrap().push(json!({
        "node": "held", "symbol": "count.total", "mode": "read_write",
    }));
    add_destructor(function, "destroyed", "count.add", "held");
}

/// The assignment's operands keep their positions with a call after them, or around the value.
#[test]
fn what_an_assignment_destroys_is_none_of_its_operands() {
    let plain = graphs(replacing());
    let count = graph(&plain[2]);
    assert_eq!(count.nodes[9].detail, "=");
    let operands = count.edges.iter().filter(|edge| edge.to == 9);
    let mut operands: Vec<_> = operands.filter(|it| it.kind == EdgeKind::Data).collect();
    operands.sort_by_key(|edge| edge.arg_pos);
    use EdgeKind::Data;
    assert_eq!(operands, [&edge(10, 9, Data, 0), &edge(1, 9, Data, 1)]);

    let mut trailing = replacing();
    destroyed_before_the_write(&mut trailing);
    assert_eq!(graph(&graphs(trailing.clone())[2]), count);
    for mut document in [replacing(), trailing] {
        destroyed_after(&mut document, 2, "count.one", "wrapper");
        assert_eq!(graph(&graphs(document)[2]), count);
    }
}

#[test]
fn a_destructor_around_an_expression_leaves_the_graph_as_it_was() {
    let plain = graphs(example());
    let mut document = example();
    destroyed_after(&mut document, 1, "top.larger", "destroyed");
    assert_eq!(graph(&graphs(document)[1]), graph(&plain[1]));
}

#[test]
fn a_destructor_around_an_iterable_leaves_the_graph_as_it_was() {
    let plain = graphs(example());
    let mut document = example();
    // It's around the `into_iter` call a `for` already lowers to, and twice to read through itself.
    destroyed_after(&mut document, 2, "count.into_iter", "inner");
    destroyed_after(&mut document, 2, "inner", "outer");
    assert_eq!(graph(&graphs(document)[2]), graph(&plain[2]));
}

#[test]
fn a_lowering_around_nothing_anyone_wrote_is_an_error() {
    let mut document = example();
    node(&mut document, "count.items")["synthetic"] = json!(true);
    assert_eq!(
        derived(document).unwrap_err(),
        "Synthetic node count.into_iter wraps no source node"
    );
}

#[test]
fn literals_show_their_values() {
    let detail = |value: Value, origin: &str| {
        let mut document = example();
        let literal = node(&mut document, "count.one");
        literal["value"] = value;
        if origin != "source" {
            literal["provenance"] = json!({"origin": origin, "construct": "for"});
        }
        let facts = graphs(document);
        let node = &graph(&facts[2]).nodes[10];
        (node.lit_kind.clone().unwrap(), node.detail.clone())
    };
    let pair = |kind: &str, detail: &str| (kind.to_string(), detail.to_string());
    let long = "x".repeat(40);
    let string = json!({"kind": "string", "value": long});
    assert_eq!(detail(string, "source").0, "str");
    let short = json!({"kind": "string", "value": "a\n"});
    assert_eq!(detail(short, "source"), pair("str", "\"a\\n\""));
    assert_eq!(detail(json!({"kind": "string"}), "source"), pair("str", ""));
    assert_eq!(
        detail(json!({"kind": "char", "value": "z"}), "source"),
        pair("char", "'z'")
    );
    assert_eq!(
        detail(json!({"kind": "bool", "value": "true"}), "source"),
        pair("bool", "true")
    );
    assert_eq!(
        detail(json!({"kind": "float", "value": "1.5"}), "source"),
        pair("float", "")
    );
    assert_eq!(
        detail(json!({"kind": "integer", "value": "7"}), "desugaring"),
        pair("int", "")
    );
}

#[test]
fn roles_come_from_the_producer_namespace() {
    assert!(Roles::of("rust").views().contains(&"iter".to_string()));
    assert!(Roles::of("go").views().is_empty());
    assert_eq!(
        Roles::parse("schema = \"other/1\"\nnamespace = \"x\"").unwrap_err(),
        "Unsupported dependence roles schema other/1"
    );
    assert!(
        Roles::parse("schema = \"rstyle.dependence-roles/1\"\nnamespace = \"x\"\nextra = 1")
            .is_err()
    );
}

#[test]
fn graph_inputs_must_be_present() {
    let error = |change: fn(&mut Value)| {
        let mut document = example();
        change(&mut document);
        derived(document).unwrap_err()
    };
    assert_eq!(
        error(|d| {
            node(d, "top.min").as_object_mut().unwrap().remove("type");
        }),
        "Node top.min has no type"
    );
    assert_eq!(
        error(|d| {
            let parameter = &mut d["unit"]["functions"][1]["signature"]["parameters"][0];
            parameter.as_object_mut().unwrap().remove("span");
        }),
        "Parameter 0 has no span"
    );
    assert_eq!(
        error(|d| {
            let symbols = d["unit"]["functions"][1]["symbols"].as_array_mut().unwrap();
            symbols[0].as_object_mut().unwrap().remove("type");
        }),
        "Symbol top.a has no type"
    );
}

fn switch_case_nodes(op: &str, end: usize) -> Value {
    let s = |start: usize, stop: usize| json!({"file": "f0", "start": start, "end": stop});
    let p = || json!({"origin": "source"});
    json!([
        {"id": "n_body", "kind": "block", "original_kind": "BlockStmt", "type": "t_unit", "span": s(18, end), "children": ["n_match"], "provenance": p()},
        {"id": "n_match", "kind": "match", "original_kind": "SwitchStmt", "type": "t_unit", "span": s(20, end - 2), "children": ["n_arm"], "provenance": p()},
        {"id": "n_arm", "kind": "match_arm", "original_kind": "CaseClause", "type": "t_unit", "span": s(30, end - 4), "children": ["n_pat", "n_arm_body"], "provenance": p()},
        {"id": "n_pat", "kind": "pattern_literal", "original_kind": "CaseClause.value", "type": "t_bool", "span": s(35, 45), "children": ["n_cmp"], "provenance": p()},
        {"id": "n_cmp", "kind": "operator", "original_kind": "BinaryExpr", "type": "t_bool", "operator": op, "span": s(35, 45), "children": ["n_x", "n_mode"], "provenance": p()},
        {"id": "n_x", "kind": "identifier", "original_kind": "Ident", "type": "t_int", "span": s(35, 36), "children": [], "provenance": p()},
        {"id": "n_mode", "kind": "identifier", "original_kind": "Ident", "type": "t_int", "span": s(40, 44), "children": [], "provenance": p()},
        {"id": "n_arm_body", "kind": "block", "original_kind": "BlockStmt", "type": "t_unit", "span": s(46, end - 4), "children": [], "provenance": p()}
    ])
}

fn switch_case_doc(op: &str, const_val: &str, src: &str) -> Value {
    let mut doc = example();
    doc["producer"]["namespace"] = json!("go");
    let unit = &mut doc["unit"];
    let s = |start: usize, stop: usize| json!({"file": "f0", "start": start, "end": stop});
    let end = src.len();
    unit["files"] = json!([{"id": "f0", "path": "pkg/lock.go", "digest": format!("d-{op}-{const_val}"), "origin": "source", "test": false, "content": src}]);
    unit["definitions"] = json!([
        {"id": "d_fn", "kind": "function", "name": "check", "stable_identity": "go::pkg.check", "scope": "unit"},
        {"id": "d_c", "kind": "constant", "name": "mode", "stable_identity": "go::pkg.mode", "scope": "unit"}
    ]);
    unit["types"] = json!([
        {"id": "t_unit", "kind": "unit", "spelling": "()"},
        {"id": "t_int", "kind": "integer", "spelling": "int", "bits": 64, "signed": true},
        {"id": "t_bool", "kind": "bool", "spelling": "bool"}
    ]);
    unit["functions"] = json!([{
        "id": "fn0", "definition": "d_fn", "name": "check", "span": s(0, end), "root": "n_body",
        "signature": {"parameters": [{"position": 0, "symbol": "s_x", "type": "t_int", "span": s(11, 16)}], "result": "t_unit", "generics": [], "lifetimes": [], "outlives": [], "modifiers": [], "span": s(0, 17)},
        "nodes": switch_case_nodes(op, end),
        "symbols": [{"id": "s_x", "name": "x", "kind": "parameter", "scope": "fn0", "type": "t_int", "declared": s(11, 12), "mutable": false}],
        "accesses": [{"node": "n_x", "symbol": "s_x", "mode": "read"}],
        "places": [],
        "refs": [{"node": "n_x", "status": "resolved", "target": {"kind": "symbol", "id": "s_x"}}, {"node": "n_mode", "status": "resolved", "target": {"kind": "definition", "id": "d_c"}}],
        "values": [{"node": "n_mode", "type": "t_int", "value": {"kind": "integer", "value": const_val}}],
        "cfg": {"entry": "n_body", "exits": [{"id": "n_body", "kind": "return"}], "edges": []}
    }]);
    doc
}

#[test]
fn pattern_literal_expressions_and_function_values_drive_merge_risk() {
    use crate::config::Config;
    use crate::cpg::records::Demand;
    use crate::cpg::run_records;
    use crate::merge_risk::{self, ChangeKind, Snapshot, SourceFiles};

    let demand = Demand {
        graphs: true,
        bounds: false,
        flow: false,
        values: false,
        defects: false,
    };
    let config = Config::default();
    let snap = |doc: Value| {
        let recs = run_records(vec![doc], demand).unwrap();
        Snapshot::of(recs, SourceFiles::default(), &config).unwrap()
    };

    let base_op = switch_case_doc(
        "==",
        "1",
        "func check(x int) { switch { case x == mode: {} } }",
    );
    let head_op = switch_case_doc(
        "!=",
        "1",
        "func check(x int) { switch { case x != mode: {} } }",
    );
    let report_op = merge_risk::compare(&snap(base_op.clone()), &snap(head_op), &config);
    assert_eq!(report_op.changes.len(), 1);
    assert_eq!(report_op.changes[0].kind, ChangeKind::Changed);
    assert!(report_op.changes[0].graph.nodes_added > 0);

    let head_val = switch_case_doc(
        "==",
        "2",
        "func check(x int) { switch { case x == mode: {} } }",
    );
    let report_val = merge_risk::compare(&snap(base_op), &snap(head_val), &config);
    assert_eq!(report_val.changes.len(), 1);
    assert_eq!(report_val.changes[0].kind, ChangeKind::Changed);
    assert!(report_val.changes[0].values_changed);
}
