use super::{Value, check, comparison, json, node, record};

pub(super) mod tags;

fn declaration(id: &str, kind: &str, facts: Value) -> Value {
    json!({"id":id,"kind":kind,"name":"same","stable_identity":id,"compilation":"unit-1",
        "scope":"unit","extensions":{"example:identity":facts}})
}

fn table(unit: &mut Value, variant: bool) {
    let owner = declaration("decl", "type", json!({"category":"product"}));
    unit["definitions"] = if variant {
        json!([
            owner,
            declaration("case", "variant", json!({"parent":"decl"})),
            declaration(
                "make",
                "other",
                json!({"category":"make.case","parent":"decl","built":"case"})
            )
        ])
    } else {
        json!([
            owner,
            declaration("make", "other", json!({"category":"make.record"}))
        ])
    };
    let types = unit["types"].as_array_mut().unwrap();
    let ty = types.last_mut().unwrap();
    if variant {
        *ty = json!({"id":"group","spelling":"group","kind":"sum","definition":"decl",
            "variants":[{"name":"same","definition":"case","shape":"tuple","fields":ty["fields"]}]});
    }
    ty["arguments"] = json!([]);
    types.push(
        json!({"id":"signature","kind":"function","spelling":"signature",
        "parameters":["type:u32","type:u32","type:u32"],"definition":"make","result":"group"}),
    );
}

fn subject(body: &mut Value) {
    let mut name = node("name", "identifier", &[]);
    name["type"] = json!("signature");
    let nodes = body["nodes"].as_array_mut().unwrap();
    let init = nodes.iter_mut().find(|n| n["id"] == "input").unwrap();
    *init = node("input", "call", &["name", "x", "y", "z"]);
    nodes.push(name);
    let refs = body["refs"].as_array_mut().unwrap();
    refs.push(
        json!({"node":"name","status":"resolved","target":{"kind":"constructor","id":"make"}}),
    );
    refs.push(
        json!({"node":"input","dispatch":"static","status":"resolved",
        "target":{"kind":"definition","id":"make"}}),
    );
}

fn local(variant: bool) -> Value {
    let mut doc = record();
    table(&mut doc["unit"], variant);
    let body = &mut doc["unit"]["functions"][1];
    subject(body);
    let data = &mut body["extensions"]["example:node-data"]["pattern"];
    if variant {
        data["mapping"] = json!({"rest_index":1});
        body["refs"][2]["target"] = json!({"kind":"constructor","id":"make"});
    } else {
        data["mapping"] = json!({"members":["third","first"],"rest":true});
    }
    doc
}

fn test_call(variant: bool) -> Value {
    let mut doc = comparison("product");
    table(&mut doc["unit"], variant);
    let body = &mut doc["unit"]["functions"][1];
    subject(body);
    body["refs"][0]["target"] = json!({"kind":"constructor","id":"make"});
    body["nodes"][4]["children"] = json!(["test", "second", "third"]);
    let nodes = body["nodes"].as_array_mut().unwrap();
    nodes.push(node("second", "pattern_literal", &[]));
    nodes.push(node("third", "pattern_literal", &[]));
    body["extensions"] = json!({"example:node-data":{
        "test":{"value":{"kind":"integer","value":"4"}},
        "second":{"value":{"kind":"integer","value":"7"}},
        "third":{"value":{"kind":"integer","value":"11"}}
    }});
    doc
}

#[test]
fn explicit_gaps_and_named_members_choose_different_slots() {
    check(local(false), true, Some(7));
    check(local(true), true, Some(-7));
    for variant in [true, false] {
        let mut doc = local(variant);
        doc["unit"]["functions"][1]["extensions"] = json!({});
        check(doc, true, None);
        let mut invalid = local(variant);
        invalid["unit"]["functions"][1]["nodes"][5]["value"]["value"] = json!("128");
        check(invalid, true, None);
    }
    let mut repeated = local(false);
    repeated["unit"]["functions"][1]["extensions"]["example:node-data"]["pattern"]["mapping"]["members"] =
        json!(["first", "first"]);
    check(repeated, true, None);
}

#[test]
fn malformed_observations_do_not_count_as_an_absent_field_mapping() {
    for bad in [
        json!({}),
        json!({"value":{"kind":"integer","value":"1"}}),
        json!({"mapping":{"rest_index":1},"value":{"kind":"integer","value":"1"}}),
    ] {
        let mut doc = test_call(false);
        doc["unit"]["functions"][1]["extensions"]["example:node-data"]["pattern"] = bad;
        check(doc, true, None);
    }
}

#[test]
fn positional_literals_allow_fallback_only_for_a_proven_mismatch() {
    for variant in [true, false] {
        let mut doc = test_call(variant);
        check(doc.clone(), false, None);
        check(doc.clone(), true, Some(1));
        doc["unit"]["functions"][1]["nodes"][12]["value"]["value"] = json!("12");
        check(doc, true, Some(0));
    }
    for bad in [
        Value::Null,
        json!({"members":["first","second","third"],"rest":false}),
        json!({"rest_index":4}),
    ] {
        let mut doc = test_call(false);
        doc["unit"]["functions"][1]["extensions"]["example:node-data"]["pattern"]["mapping"] = bad;
        check(doc, true, None);
    }
}

#[test]
fn signature_constructor_and_owner_must_all_agree() {
    for (at, key, value) in [
        (0, "target", json!({"kind":"constructor","id":"decl"})),
        (1, "target", json!({"kind":"definition","id":"make"})),
        (2, "target", json!({"kind":"definition","id":"decl"})),
        (2, "arguments", json!([])),
        (2, "dispatch", json!("method")),
        (
            2,
            "calls_back",
            json!({"value":true,"reason":"unsupported"}),
        ),
    ] {
        let mut doc = test_call(true);
        doc["unit"]["functions"][1]["refs"][at][key] = value;
        check(doc, true, None);
    }
    for (key, value) in [
        ("parameters", json!(["type:u32", "type:u32"])),
        ("parameters", json!(["type:u32", "group", "type:u32"])),
        ("definition", json!("decl")),
        ("result", json!("type:u32")),
    ] {
        let mut doc = test_call(false);
        doc["unit"]["types"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap()[key] = value;
        check(doc, true, None);
    }
    for (key, value) in [
        ("parent", "case"),
        ("built", "decl"),
        ("category", "make.record"),
    ] {
        let mut doc = test_call(true);
        doc["unit"]["definitions"][2]["extensions"]["example:identity"][key] = json!(value);
        check(doc, true, None);
    }
    let mut doc = test_call(false);
    doc["unit"]["definitions"][1]["compilation"] = json!("unit-2");
    check(doc, true, None);
}

#[test]
fn positional_payloads_need_an_exact_constructor_shape_and_arity() {
    for (variant, path, bad) in [
        (false, "/definition", json!("unresolved")),
        (true, "/variants/0/shape", json!("unit")),
        (true, "/variants/0/fields", json!([])),
    ] {
        let mut doc = test_call(variant);
        let group = doc["unit"]["types"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|t| t["id"] == "group")
            .unwrap();
        *group.pointer_mut(path).unwrap() = bad;
        check(doc, true, None);
    }
}

#[test]
fn a_different_record_constructor_or_a_non_constructor_pattern_does_not_select_the_default() {
    let mut doc = test_call(false);
    doc["unit"]["definitions"]
        .as_array_mut()
        .unwrap()
        .push(declaration(
            "other",
            "other",
            json!({"category":"make.record"}),
        ));
    doc["unit"]["functions"][1]["refs"][0]["target"]["id"] = json!("other");
    check(doc, true, None);
    for (key, bad) in [
        ("members", json!(["first", "second", "third"])),
        ("kind", json!("pattern_tuple")),
    ] {
        let mut doc = test_call(true);
        doc["unit"]["functions"][1]["nodes"][4][key] = bad;
        check(doc, true, None);
    }
}
