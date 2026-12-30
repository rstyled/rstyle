//! A made-up language: nothing here comes from a real frontend.
use super::*;
use crate::cpg::model::Document;
use serde_json::{Value, json};

fn node(id: &str, kind: &str, children: &[&str]) -> Value {
    let span = json!({"file": "f", "start": 0, "end": 1});
    json!({"id": id, "kind": kind, "original_kind": kind, "children": children, "span": span,
           "type": "bool", "provenance": {"origin": "source"}})
}

/// `if value { one() } else { two() }`, then one more expression.
fn document(value: &str) -> Value {
    let mut condition = node("if-value", "literal", &[]);
    condition["value"] = json!({"kind": "bool", "value": value});
    let edges = [
        ("if-value", "one", "true"),
        ("if-value", "two", "false"),
        ("one", "then", "normal"),
        ("two", "other", "normal"),
        ("then", "if", "normal"),
        ("other", "if", "normal"),
        ("if", "last", "normal"),
        ("last", "body", "normal"),
        ("body", "out", "normal"),
    ];
    let numbered = edges.iter().enumerate();
    let edges = numbered.map(|(at, (source, target, kind))| {
        json!({"id": format!("e{at}"), "source": source, "target": target, "kind": kind})
    });
    let edges: Vec<_> = edges.collect();
    let function = json!({
        "id": "fn", "definition": "main", "name": "main", "span": condition["span"], "root": "body",
        "signature": {"span": condition["span"], "parameters": [], "result": "bool", "generics": [],
                      "lifetimes": [], "outlives": [], "modifiers": []},
        "nodes": [condition, node("one", "literal", &[]), node("then", "block", &["one"]),
                  node("two", "literal", &[]), node("other", "block", &["two"]),
                  node("if", "if", &["if-value", "then", "other"]), node("last", "literal", &[]),
                  node("body", "block", &["if", "last"])],
        "cfg": {"entry": "if-value", "exits": [{"id": "out", "kind": "normal"}], "edges": edges},
        "symbols": [], "accesses": [], "places": [], "values": [], "refs": [],
    });
    let covered = json!({"status": "supported", "description": "test"});
    let main = json!({"id": "main", "kind": "function", "name": "main", "stable_identity": "main",
                      "scope": "unit", "modifiers": []});
    let unit = json!({
        "id": "u", "language": {"name": "sample", "version": "1"},
        "toolchain": {"name": "sample", "version": "1"},
        "target": {"triple": "example", "pointer_width": 64}, "configuration": [],
        "semantics": {"integer_overflow": "checked", "exceptions": "none"},
        "files": [], "namespaces": [], "imports": [], "values": [], "instances": [],
        "definitions": [main], "functions": [function],
        "types": [{"id": "bool", "kind": "bool", "spelling": "bool"}],
    });
    json!({
        "schema_version": "0.1.0", "profile": {"id": "compat.cpg", "version": "0.1.0"},
        "layout": "bundled", "document": "unit",
        "producer": {"name": "sample", "version": "1", "namespace": "sample"},
        "coverage": {"capabilities": {"evaluation-order": covered, "exceptional-flow": covered},
                     "layers": {"ast": covered, "cfg": covered, "symbol": covered}},
        "unit": unit,
    })
}

/// The branches settled in a document after a change to its function.
fn settled(mut document: Value, change: impl Fn(&mut Value)) -> Value {
    change(&mut document["unit"]["functions"][0]);
    let doc: Document = serde_json::from_value(document).unwrap();
    let functions = doc.unit.as_ref().unwrap().functions.as_ref();
    json!(inspect(&doc.coverage, &functions.unwrap()[0]))
}

fn branch(value: &str, arms: &[(&str, &str)]) -> Value {
    let mut row = json!({"branch": "if", "condition": "if-value", "value": value});
    for (role, arm) in arms {
        row[*role] = json!(arm);
    }
    json!([row])
}

#[test]
fn a_literal_settles_which_arm_runs() {
    let arms = [
        ("true", [("taken", "then"), ("skipped", "other")]),
        ("false", [("taken", "other"), ("skipped", "then")]),
    ];
    for (value, arms) in arms {
        assert_eq!(settled(document(value), |_| ()), branch(value, &arms));
    }
}

/// Leaves the branch without its second arm.
fn alone(function: &mut Value) {
    let nodes = function["nodes"].as_array_mut().unwrap();
    nodes.retain(|node| node["id"] != "two" && node["id"] != "other");
    nodes[3]["children"] = json!(["if-value", "then"]);
    let edges = function["cfg"]["edges"].as_array_mut().unwrap();
    edges[1]["target"] = json!("if");
    edges.retain(|edge| edge["source"] != "two" && edge["source"] != "other");
}

#[test]
fn an_arm_the_branch_does_not_have_is_left_out() {
    assert_eq!(
        settled(document("true"), alone),
        branch("true", &[("taken", "then")])
    );
    assert_eq!(
        settled(document("false"), alone),
        branch("false", &[("skipped", "then")])
    );
}

#[test]
fn a_condition_that_is_not_a_recorded_boolean_settles_nothing() {
    type Change = fn(&mut Value);
    let changes: [Change; 5] = [
        |f| f["nodes"][0]["value"] = Value::Null,
        |f| f["nodes"][0]["value"] = json!({"kind": "bool"}),
        |f| f["nodes"][0]["value"] = json!({"kind": "bool", "value": "1"}),
        |f| f["nodes"][0]["value"] = json!({"kind": "string", "value": "true"}),
        |f| f["nodes"][0]["kind"] = json!("identifier"),
    ];
    for change in changes {
        assert_eq!(settled(document("true"), change), json!([]));
    }
}

#[test]
fn control_flow_that_disagrees_settles_nothing() {
    type Change = fn(&mut Value);
    let changes: [Change; 6] = [
        // No edge for one value, or two of them.
        |f| f["cfg"]["edges"][1]["kind"] = json!("normal"),
        |f| {
            f["cfg"]["edges"][2] =
                json!({"id": "e2", "source": "if-value", "target": "one", "kind": "true"})
        },
        // An edge into the other arm.
        |f| f["cfg"]["edges"][0]["target"] = json!("two"),
        |f| f["cfg"]["edges"][1]["target"] = json!("one"),
        // Another way into the arm that is ruled out.
        |f| f["cfg"]["edges"][2]["target"] = json!("two"),
        |f| f["nodes"][3]["kind"] = json!("unsupported"),
    ];
    for (at, change) in changes.into_iter().enumerate() {
        assert_eq!(settled(document("true"), change), json!([]), "{at}");
    }
}

#[test]
fn a_flow_that_is_not_whole_settles_nothing() {
    for (part, name) in [
        ("layers", "ast"),
        ("layers", "cfg"),
        ("capabilities", "evaluation-order"),
    ] {
        let mut partial = document("true");
        partial["coverage"][part][name]["status"] = json!("unsupported");
        assert_eq!(settled(partial, |_| ()), json!([]), "{name}");
    }
}
