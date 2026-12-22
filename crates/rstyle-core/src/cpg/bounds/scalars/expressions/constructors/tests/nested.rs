use super::{
    Document, ExactValue, PureExpressions, SumConstructors, Value, json, link, literal, node,
    profile, result, tables, with_facts,
};
use crate::runtime_bounds::contracts::TuplePayloads;

const NUMBER: &str = "type:u32";

pub(super) fn contract(enabled: bool) -> PureExpressions {
    PureExpressions {
        local_bindings: true,
        ordered_patterns: true,
        tuple_patterns: true,
        node_observations: Some(super::super::super::observations::roles()),
        constructors: Some(SumConstructors {
            identity: "example:links".into(),
            nominal: "parent".into(),
            variant: "built".into(),
            single_payload: ["example:optional".to_owned()].into(),
        }),
        tuple_payloads: enabled.then(|| TuplePayloads {
            kind: "shape".into(),
            empty: "empty".into(),
            occupied: "occupied".into(),
        }),
        ..profile()
    }
}

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    let parsed: Document = serde_json::from_value(doc).unwrap();
    let contract = contract(enabled);
    with_facts(&parsed, "top", |facts| {
        let want = expected.map(|v| ("top.block".to_owned(), ExactValue::Integer(v.to_string())));
        assert_eq!(result(facts, &contract), want);
    });
}

fn types() -> Value {
    let mut doc = tables(true);
    let unit = &mut doc["unit"];
    unit["definitions"][3]["extensions"]["example:links"]["shape"] = json!("occupied");
    unit["definitions"][4]["extensions"]["example:links"]["shape"] = json!("empty");
    let types = unit["types"].as_array_mut().unwrap();
    for t in types.iter_mut() {
        if t["id"] == "sum" {
            t["arguments"] = json!(["pair"]);
        }
        if t["id"] == "make" {
            t["parameters"] = json!(["pair"]);
        }
    }
    types.push(json!({"id":"pair","kind":"tuple","items":[NUMBER,NUMBER],"spelling":"pair"}));
    doc
}

fn input(f: &mut Value, present: bool) {
    if !present {
        f["nodes"]
            .as_array_mut()
            .unwrap()
            .push(node("input", "identifier", "sum", &[]));
        f["refs"]
            .as_array_mut()
            .unwrap()
            .push(link("input", "constructor", "make.b"));
        return;
    }
    f["nodes"].as_array_mut().unwrap().extend([
        node("input", "call", "sum", &["name", "payload"]),
        node("name", "identifier", "make", &[]),
        node("payload", "tuple", "pair", &["x", "y"]),
        literal("x", NUMBER, "integer", "1"),
        literal("y", NUMBER, "integer", "4"),
    ]);
    f["refs"].as_array_mut().unwrap().extend([
        link("name","constructor","make.a"),
        json!({"node":"input","status":"resolved","dispatch":"static","instance_arguments":["pair"],
            "target":{"kind":"definition","id":"make.a"},"calls_back":{"value":false,"reason":"pure"}}),
    ]);
}

fn fixture(present: bool) -> Value {
    let mut doc = types();
    let f = &mut doc["unit"]["functions"][1];
    f["nodes"] = json!([
        node("top.block", "block", NUMBER, &["match"]),
        node("match", "match", NUMBER, &["input", "first", "last"]),
        node("first", "match_arm", NUMBER, &["case", "hit"]),
        node("case", "pattern_constructor", "sum", &["pair.pattern"]),
        node("pair.pattern", "pattern_tuple", "pair", &["a", "b"]),
        node("last", "match_arm", NUMBER, &["fallback", "miss"]),
        literal("miss", NUMBER, "integer", "0")
    ]);
    f["symbols"] = json!([]);
    f["accesses"] = json!([]);
    f["refs"] = json!([link("case", "constructor", "make.a")]);
    input(f, present);
    doc
}

pub(super) fn bindings(present: bool) -> Value {
    let mut doc = fixture(present);
    let f = &mut doc["unit"]["functions"][1];
    let mut hit = node("hit", "operator", NUMBER, &["left", "right"]);
    hit["operator"] = json!("add");
    f["nodes"]
        .as_array_mut()
        .unwrap()
        .extend([hit, node("fallback", "pattern_literal", "sum", &[])]);
    f["refs"]
        .as_array_mut()
        .unwrap()
        .push(link("fallback", "constructor", "make.b"));
    for (id, read) in [("a", "left"), ("b", "right")] {
        let mut bind = node(id, "pattern_binding", NUMBER, &[]);
        bind["binding_mode"] = json!("value");
        f["nodes"]
            .as_array_mut()
            .unwrap()
            .extend([bind, node(read, "identifier", NUMBER, &[])]);
        f["symbols"].as_array_mut().unwrap().push(json!({
            "id":id,"name":id,"scope":"first","kind":"local","node":id,"mutable":false,"type":NUMBER
        }));
        f["refs"]
            .as_array_mut()
            .unwrap()
            .push(link(read, "symbol", id));
        f["accesses"].as_array_mut().unwrap().extend([
            json!({"node":id,"symbol":id,"mode":"write"}),
            json!({"node":read,"symbol":id,"mode":"read"}),
        ]);
    }
    doc
}

fn alternatives() -> Value {
    let mut doc = fixture(true);
    let f = &mut doc["unit"]["functions"][1];
    let nodes = f["nodes"].as_array_mut().unwrap();
    nodes.extend([
        literal("hit", NUMBER, "integer", "9"),
        node("fallback", "pattern_wildcard", "sum", &[]),
        node("a", "pattern_or", NUMBER, &["1", "2"]),
        node("b", "pattern_or", NUMBER, &["3", "4"]),
    ]);
    for digit in ["1", "2", "3", "4"] {
        let mut n = literal(digit, NUMBER, "integer", digit);
        n["kind"] = json!("pattern_literal");
        nodes.push(n);
    }
    doc
}

#[test]
fn closed_payloads_bind_both_slots_and_distinguish_the_empty_constructor() {
    check(bindings(true), true, Some(5));
    check(bindings(false), true, Some(0));
    check(bindings(true), false, None);
    let mut doc = bindings(false);
    doc["unit"]["functions"][1]["refs"][2]["target"]["id"] = json!("make.a");
    check(doc, true, None);
    let mut doc = bindings(true);
    doc["unit"]["functions"][1]["accesses"][2]["mode"] = json!("read");
    check(doc, true, None);
}

#[test]
fn an_empty_case_can_precede_the_occupied_case() {
    for (present, expected) in [(false, 0), (true, 5)] {
        let mut doc = bindings(present);
        doc["unit"]["functions"][1]["nodes"][1]["children"] = json!(["input", "last", "first"]);
        check(doc, true, Some(expected));
    }
}

#[test]
fn two_empty_constructors_for_the_same_variant_leave_the_choice_unknown() {
    let mut doc = bindings(false);
    let f = &mut doc["unit"]["functions"][1];
    f["nodes"][1]["children"] = json!(["input", "first", "last", "otherwise"]);
    f["nodes"].as_array_mut().unwrap().extend([
        node("otherwise", "match_arm", NUMBER, &["any", "other"]),
        node("any", "pattern_wildcard", "sum", &[]),
        literal("other", NUMBER, "integer", "9"),
    ]);
    // An unjustified match yields 0 and an unjustified mismatch yields 9.
    check(doc.clone(), true, Some(0));
    let unit = &mut doc["unit"];
    let mut alias = unit["definitions"][4].clone();
    alias["id"] = json!("alternate");
    alias["stable_identity"] = json!("alternate");
    unit["definitions"].as_array_mut().unwrap().push(alias);
    let refs = unit["functions"][1]["refs"].as_array_mut().unwrap();
    let empty = refs.iter_mut().find(|r| r["node"] == "fallback").unwrap();
    empty["target"]["id"] = json!("alternate");
    check(doc, true, None);
}

#[test]
fn nested_alternatives_are_tested_per_field_before_the_wildcard() {
    check(alternatives(), true, Some(9));
    for (index, value, expected) in [(10, "2", 9), (10, "3", 0), (11, "1", 0)] {
        let mut doc = alternatives();
        doc["unit"]["functions"][1]["nodes"][index]["value"]["value"] = json!(value);
        check(doc, true, Some(expected));
    }
}

#[test]
fn missing_identity_or_unsafe_payload_cannot_choose_the_fallback() {
    for (path, bad) in [
        ("/definitions/0/standard", json!(false)),
        (
            "/definitions/3/extensions/example:links/built",
            json!("choice"),
        ),
        (
            "/definitions/3/extensions/example:links/shape",
            json!("empty"),
        ),
        ("/functions/1/refs/2/calls_back/value", json!(true)),
        ("/functions/1/refs/2/instance_arguments", json!([NUMBER])),
        ("/functions/1/nodes/10/value/value", json!("128")),
        ("/functions/1/nodes/4/children", json!(["a"])),
    ] {
        let mut doc = alternatives();
        *doc["unit"].pointer_mut(path).unwrap() = bad;
        check(doc, true, None);
    }
    let mut alias = bindings(false);
    alias["unit"]["definitions"][4]["extensions"]["example:links"]["built"] = json!("a");
    check(alias, true, None);
}

#[test]
fn a_registered_literal_table_must_agree_with_the_role_of_each_pattern() {
    let mut doc = alternatives();
    let body = &mut doc["unit"]["functions"][1];
    for (index, digit) in ["1", "2", "3", "4"].into_iter().enumerate() {
        let item = body["nodes"][16 + index]
            .as_object_mut()
            .unwrap()
            .remove("value")
            .unwrap();
        body["extensions"]["example:node-data"][digit]["value"] = item;
    }
    check(doc.clone(), true, Some(9));
    doc["unit"]["functions"][1]["extensions"]["example:node-data"]["case"] =
        json!({"value":{"kind":"integer","value":"0"}});
    check(doc, true, None);
}

#[test]
fn a_payload_test_needs_a_single_closed_call_and_exactly_typed_slots() {
    let mut callbacks = alternatives();
    callbacks["unit"]["functions"][1]["refs"][2]["drives"] = json!(["callback"]);
    check(callbacks, true, None);
    for (i, key, bad) in [
        (7, "children", json!(["name"])),
        (3, "kind", json!("pattern_tuple")),
        (14, "type", json!("truth")),
    ] {
        let mut doc = alternatives();
        doc["unit"]["functions"][1]["nodes"][i][key] = bad;
        check(doc, true, None);
    }
    let mut doc = bindings(true);
    let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
    let binding = nodes.iter_mut().find(|n| n["id"] == "a").unwrap();
    binding["synthetic"] = json!(true);
    check(doc, true, None);
}

#[test]
fn two_distinct_occupied_constructors_do_not_certify_a_mismatch() {
    let mut doc = alternatives();
    doc["unit"]["definitions"][4]["extensions"]["example:links"]["shape"] = json!("occupied");
    doc["unit"]["functions"][1]["refs"][0]["target"]["id"] = json!("make.b");
    check(doc, true, None);
}
