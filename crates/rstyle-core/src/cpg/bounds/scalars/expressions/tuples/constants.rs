use super::super::observations::roles;
use super::super::tests::{expression, profile};
use super::super::{ExactValue, PureExpressions, result};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use serde_json::{Value, json};

fn node(id: &str, kind: &str, children: &[&str]) -> Value {
    let ty = match id {
        "input" | "constant" | "any" => "pair",
        "left" | "right" => "flag",
        _ => "type:u32",
    };
    json!({"id":id,"kind":kind,"type":ty,"original_kind":kind,
        "children":children,"provenance":{"origin":"source"}})
}

fn fixture() -> Value {
    let mut doc = expression("add", 4, 7);
    let unit = &mut doc["unit"];
    let types = unit["types"].as_array_mut().unwrap();
    types.push(json!({"id":"flag","spelling":"flag","kind":"bool","key":"example:flag"}));
    types.push(json!({"id":"pair","spelling":"pair","kind":"tuple","items":["flag","flag"]}));
    let yes = json!({"kind":"bool","value":"true"});
    let no = json!({"kind":"bool","value":"false"});
    unit["values"][0] = json!({"definition":"def:LIMIT","type":"pair",
        "value":{"kind":"tuple","items":[yes,no]}});
    let f = &mut unit["functions"][1];
    let mut left = node("left", "literal", &[]);
    left["value"] = yes;
    let mut right = node("right", "literal", &[]);
    right["value"] = no;
    f["nodes"] = json!([
        node("top.block", "block", &["choice"]),
        node("choice", "match", &["input", "first", "last"]),
        node("input", "tuple", &["left", "right"]),
        left,
        right,
        node("first", "match_arm", &["constant", "x"]),
        node("constant", "pattern_literal", &[]),
        node("last", "match_arm", &["any", "y"]),
        node("any", "pattern_wildcard", &[]),
        f["nodes"][2],
        f["nodes"][3]
    ]);
    f["refs"] = json!([{"node":"constant","status":"resolved",
        "target":{"kind":"definition","id":"def:LIMIT"}}]);
    doc
}

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    let mut base = profile();
    base.types.insert("example:flag".to_owned());
    let contract = PureExpressions {
        named_constants: enabled,
        tuple_patterns: true,
        ordered_patterns: true,
        node_observations: Some(roles()),
        ..base
    };
    let doc: Document = serde_json::from_value(doc).unwrap();
    with_facts(&doc, "top", |facts| {
        let want = expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
        assert_eq!(result(facts, &contract), want);
    });
}

#[test]
fn tuple_constants_preserve_component_order_and_reject_ambiguous_sources() {
    let mut doc = fixture();
    check(doc.clone(), false, None);
    check(doc.clone(), true, Some(4));
    doc["unit"]["values"][0]["value"]["items"]
        .as_array_mut()
        .unwrap()
        .reverse();
    check(doc.clone(), true, Some(7));
    // A mismatch in the first field does not authorize a malformed second field.
    doc["unit"]["values"][0]["value"]["items"][1]["value"] = json!("1");
    check(doc, true, None);

    let mut conflict = fixture();
    conflict["unit"]["functions"][1]["extensions"] = json!({"example:node-data":{
        "constant":{"value":{"kind":"bool","value":"false"}}
    }});
    check(conflict, true, None);
}

#[test]
fn a_missing_ill_typed_or_unresolved_constant_cannot_select_the_default() {
    for (key, bad) in [
        ("/values", json!([])),
        ("/values/0/type", json!("flag")),
        ("/values/0/value/kind", json!("array")),
        ("/values/0/value/items", json!([])),
        ("/values/0/value/items/1/kind", json!("integer")),
        ("/functions/1/refs/0/status", json!("unresolved")),
        ("/functions/1/nodes/6/type", json!("flag")),
    ] {
        let mut doc = fixture();
        *doc["unit"].pointer_mut(key).unwrap() = bad;
        check(doc, true, None);
    }
}

#[test]
fn named_tuple_matching_requires_boolean_operands_even_for_zero_and_one() {
    let mut doc = fixture();
    let unit = &mut doc["unit"];
    let pair = unit["types"].as_array_mut().unwrap().last_mut().unwrap();
    pair["items"][1] = json!("type:u32");
    let second = &mut unit["functions"][1]["nodes"][4];
    second["type"] = json!("type:u32");
    second["value"] = json!({"kind":"integer","value":"0"});
    check(doc, true, None);
}
