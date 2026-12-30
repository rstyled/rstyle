use super::super::observations::roles;
use super::super::tests::{expression, profile};
use super::super::{ExactValue, PureExpressions, result};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::FieldPatterns;
use serde_json::{Value, json};

fn node(id: &str, kind: &str, children: &[&str]) -> Value {
    let ty = match id {
        "first" | "pair" | "input" | "next" | "unpack" | "source" | "base" => "pair-type",
        _ => "type:u32",
    };
    let mut row = json!({"id":id,"kind":kind,"type":ty,"original_kind":kind,
        "children":children,"synthetic":false,"adjustments":[],"provenance":{"origin":"source"}});
    if kind == "pattern_binding" {
        row["binding_mode"] = json!("value");
    }
    row
}

fn symbols(f: &mut Value) {
    f["symbols"] = json!([
        {"id":"s","name":"pair","kind":"local","scope":"top","node":"pair","mutable":false,"type":"pair-type"},
        {"id":"t","name":"item","kind":"local","scope":"top","node":"item","mutable":false,"type":"type:u32"}
    ]);
    f["refs"] = json!([
        {"node":"source","status":"resolved","target":{"kind":"symbol","id":"s"}},
        {"node":"base","status":"resolved","target":{"kind":"symbol","id":"s"}},
        {"node":"left","status":"resolved","target":{"kind":"symbol","id":"t"}}
    ]);
    f["accesses"] = json!([
        {"node":"pair","symbol":"s","mode":"write"},{"node":"source","symbol":"s","mode":"read"},
        {"node":"item","symbol":"t","mode":"write"},{"node":"left","symbol":"t","mode":"read"},
        {"node":"base","symbol":"s","mode":"read"}
    ]);
}

fn fixture() -> Value {
    let mut doc = expression("add", 2, 3);
    doc["unit"]["types"].as_array_mut().unwrap().push(json!({
        "id":"pair-type","kind":"tuple","spelling":"pair","items":["type:u32","type:u32"]
    }));
    let f = &mut doc["unit"]["functions"][1];
    let mut sum = node("sum", "operator", &["left", "right"]);
    sum["operator"] = json!("add");
    let mut right = node("right", "field_access", &["base"]);
    right["member_index"] = json!(1);
    right["member"] = json!("1");
    f["places"] = json!([]);
    f["nodes"] = json!([
        node("top.block", "block", &["first", "next", "sum"]),
        node("first", "local_declaration", &["pair", "input"]),
        node("pair", "pattern_binding", &[]),
        node("input", "tuple", &["x", "y"]),
        f["nodes"][2],
        f["nodes"][3],
        node("next", "local_declaration", &["unpack", "source"]),
        node("unpack", "pattern_tuple", &["item", "unused"]),
        node("item", "pattern_binding", &[]),
        node("unused", "pattern_wildcard", &[]),
        node("source", "identifier", &[]),
        sum,
        node("left", "identifier", &[]),
        right,
        node("base", "identifier", &[])
    ]);
    symbols(f);
    doc
}

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    let contract = PureExpressions {
        tuple_locals: enabled,
        local_bindings: true,
        tuple_patterns: true,
        ordered_patterns: true,
        projections: ["tuple_field".into()].into(),
        node_observations: Some(roles()),
        field_patterns: Some(FieldPatterns {
            fields: "parts".into(),
            sequence_rest: "gap".into(),
            identity: "example:identity".into(),
            kind: "class".into(),
            product: "product".into(),
            overlay: "overlay".into(),
            product_constructor: "make.product".into(),
            variant_constructor: "make.case".into(),
        }),
        ..profile()
    };
    let parsed: Document = serde_json::from_value(doc).unwrap();
    with_facts(&parsed, "top", |facts| {
        let want = expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
        assert_eq!(result(facts, &contract), want);
    });
}

#[test]
fn a_closed_local_retains_the_values_used_by_both_reads() {
    check(fixture(), false, None);
    check(fixture(), true, Some(5));
    let mut doc = fixture();
    doc["unit"]["functions"][1]["nodes"][4]["value"]["value"] = json!("3");
    check(doc, true, Some(6));
    let mut doc = fixture();
    doc["unit"]["functions"][1]["nodes"][13]["member_index"] = json!(0);
    doc["unit"]["functions"][1]["nodes"][13]["member"] = json!("0");
    check(doc, true, Some(4));
}

#[test]
fn tuple_reads_require_one_immutable_writer_and_consistent_typed_positions() {
    for (path, bad) in [
        ("/symbols/0/mutable", json!(true)),
        ("/symbols/0/type", json!("type:u32")),
        ("/accesses/1/mode", json!("write")),
        ("/accesses/4/symbol", json!("t")),
        ("/refs/0/status", json!("unresolved")),
        ("/refs/1/target/id", json!("t")),
        ("/nodes/2/binding_mode", json!("reference")),
        ("/nodes/2/synthetic", json!(true)),
        ("/nodes/5/value/value", json!("128")),
        ("/nodes/7/children", json!(["item"])),
        ("/nodes/10/synthetic", json!(true)),
        ("/nodes/13/member_index", json!(2)),
        ("/nodes/13/member_index", Value::Null),
        ("/nodes/13/member", json!("0")),
        (
            "/places",
            json!([{"id":"p","node":"right","root":{"symbol":"s"},
            "path":[],"access":"write","mode":"value","type":"type:u32"}]),
        ),
        ("/nodes/14/adjustments", json!([{"kind":"deref"}])),
    ] {
        let mut doc = fixture();
        *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = bad;
        check(doc, true, None);
    }
}
