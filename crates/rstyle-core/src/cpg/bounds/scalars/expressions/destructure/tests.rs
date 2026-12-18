use super::super::observations::roles;
use super::super::tests::{expression, profile};
use super::super::{ExactValue, PureExpressions, result};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::FieldPatterns;
use serde_json::{Value, json};

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    let mut base = profile();
    base.operators.insert("sub".into());
    let contract = PureExpressions {
        local_bindings: true,
        ordered_patterns: true,
        tuple_patterns: true,
        node_observations: Some(roles()),
        field_patterns: enabled.then(|| FieldPatterns {
            fields: "mapping".into(),
            sequence_rest: "gap".into(),
        }),
        ..base
    };
    let parsed: Document = serde_json::from_value(doc).unwrap();
    with_facts(&parsed, "top", |facts| {
        let want = expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
        assert_eq!(result(facts, &contract), want);
    });
}

fn node(id: &str, kind: &str, children: &[&str]) -> Value {
    let ty = match id {
        "input" | "pattern" | "local" | "any" => "group",
        "gap" => "remainder",
        _ => "type:u32",
    };
    let mut row = json!({"id":id, "kind":kind, "type":ty, "children":children,
        "original_kind":kind, "provenance":{"origin":"source"}});
    if kind == "pattern_binding" {
        row["binding_mode"] = json!("value");
    }
    row
}

fn number(id: &str, n: i32) -> Value {
    let mut row = node(id, "literal", &[]);
    row["value"] = json!({"kind":"integer","value":n.to_string()});
    row
}

fn local(kind: &str, pattern: Value, group: Value) -> Value {
    let mut doc = expression("add", 4, 7);
    doc["unit"]["types"].as_array_mut().unwrap().push(group);
    let f = &mut doc["unit"]["functions"][1];
    let mut difference = node("difference", "operator", &["left", "right"]);
    difference["operator"] = json!("sub");
    f["nodes"] = json!([
        node("top.block", "block", &["local", "difference"]),
        node("local", "local_declaration", &["pattern", "input"]),
        pattern,
        node("input", kind, &["x", "y", "z"]),
        number("x", 4),
        number("y", 7),
        number("z", 11),
        node("a", "pattern_binding", &[]),
        node("b", "pattern_binding", &[]),
        difference,
        node("left", "identifier", &[]),
        node("right", "identifier", &[])
    ]);
    f["symbols"] = json!([
        {"id":"s1","name":"a","kind":"local","scope":"top","node":"a","mutable":false,"type":"type:u32"},
        {"id":"s2","name":"b","kind":"local","scope":"top","node":"b","mutable":false,"type":"type:u32"}
    ]);
    f["refs"] = json!([
        {"node":"left","status":"resolved","target":{"kind":"symbol","id":"s1"}},
        {"node":"right","status":"resolved","target":{"kind":"symbol","id":"s2"}}
    ]);
    f["accesses"] = json!([
        {"node":"a","symbol":"s1","mode":"write"},{"node":"b","symbol":"s2","mode":"write"},
        {"node":"left","symbol":"s1","mode":"read"},{"node":"right","symbol":"s2","mode":"read"}
    ]);
    doc
}

fn tuple(gap: Value) -> Value {
    let mut doc = local(
        "tuple",
        node("pattern", "pattern_tuple", &["a", "b"]),
        json!({"id":"group","spelling":"group","kind":"tuple","items":["type:u32","type:u32","type:u32"]}),
    );
    doc["unit"]["functions"][1]["extensions"] =
        json!({"example:node-data":{"pattern":{"mapping":gap}}});
    doc
}

#[test]
fn tuple_gaps_are_explicit_and_do_not_skip_evaluation() {
    for (gap, expected) in [(0, -4), (1, -7), (2, -3)] {
        check(tuple(json!({"rest_index":gap})), true, Some(expected));
    }
    for bad in [
        Value::Null,
        json!({"rest_index":3}),
        json!({"rest_index":-1}),
        json!({"rest_index":1,"members":[]}),
    ] {
        check(tuple(bad), true, None);
    }
    let mut doc = tuple(json!({"rest_index":1}));
    check(doc.clone(), false, None);
    doc["unit"]["functions"][1]["nodes"][5]["value"]["value"] = json!("128");
    check(doc, true, None);
}

fn sequence() -> Value {
    let mut doc = local(
        "array",
        node("pattern", "pattern_sequence", &["a", "gap", "b"]),
        json!({"id":"group","spelling":"group","kind":"sequence","element":"type:u32","length":3,"fixed":true}),
    );
    doc["unit"]["types"].as_array_mut().unwrap().push(json!({
        "id":"remainder","spelling":"remainder","kind":"sequence","element":"type:u32","length":1,"fixed":true
    }));
    let mut gap = node("gap", "pattern_wildcard", &[]);
    gap["modifiers"] = json!(["gap"]);
    doc["unit"]["functions"][1]["nodes"]
        .as_array_mut()
        .unwrap()
        .push(gap);
    doc
}

#[test]
fn a_sequence_gap_must_be_one_wildcard_with_the_exact_remaining_length() {
    check(sequence(), true, Some(-7));
    for (index, key, bad) in [
        (12, "kind", json!("pattern_binding")),
        (12, "modifiers", json!([])),
        (8, "modifiers", json!(["gap"])),
        (8, "binding_mode", json!("reference")),
        (12, "type", json!("group")),
        (7, "adjustments", json!([{"kind":"deref"}])),
    ] {
        let mut doc = sequence();
        doc["unit"]["functions"][1]["nodes"][index][key] = bad;
        check(doc, true, None);
    }
}

#[test]
fn an_explicit_gap_can_be_empty() {
    let mut doc = sequence();
    let types = doc["unit"]["types"].as_array_mut().unwrap();
    let last = types.len() - 1;
    types[last]["length"] = json!(0);
    types[last - 1]["length"] = json!(2);
    doc["unit"]["functions"][1]["nodes"][3]["children"] = json!(["x", "z"]);
    check(doc, true, Some(-7));
}
