use super::super::{examine, number};
use super::{Value, check, comparison, declaration, json, node, subject, table};

fn definitions(unit: &mut Value) {
    table(unit, true);
    let defs = unit["definitions"].as_array_mut().unwrap();
    defs[0]["extensions"]["example:identity"]["category"] = json!("sum");
    defs.push(declaration("other", "variant", json!({"parent":"decl"})));
    defs.push(declaration(
        "build",
        "other",
        json!({"category":"make.case","parent":"decl","built":"other"}),
    ));
}

fn variants(unit: &mut Value, modifiers: Value) {
    let types = unit["types"].as_array_mut().unwrap();
    types.last_mut().unwrap()["parameters"] = json!(["type:u32"]);
    let ty = types.iter_mut().find(|t| t["id"] == "group").unwrap();
    ty["modifiers"] = modifiers;
    ty["variants"] = json!([
        {"name":"same","definition":"case","shape":"tuple","discriminant":2,
         "fields":[{"name":"value","type":"type:u32"}]},
        {"name":"same","definition":"other","shape":"tuple","discriminant":5,
         "fields":[{"name":"value","type":"type:u32"}]}
    ]);
}

fn patterns(body: &mut Value, first: &str) {
    let second = if first == "make" { "build" } else { "make" };
    body["refs"] = json!([
        {"node":"pattern","status":"resolved","target":{"kind":"constructor","id":first}},
        {"node":"any","status":"resolved","target":{"kind":"constructor","id":second}},
        {"node":"read","status":"resolved","target":{"kind":"symbol","id":"s2"}}
    ]);
    body["symbols"] = json!([
        {"id":"s1","name":"a","kind":"local","scope":"top","node":"a","mutable":false,"type":"type:u32"},
        {"id":"s2","name":"b","kind":"local","scope":"top","node":"b","mutable":false,"type":"type:u32"}
    ]);
    body["accesses"] = json!([
        {"node":"a","symbol":"s1","mode":"write"},{"node":"b","symbol":"s2","mode":"write"},
        {"node":"read","symbol":"s2","mode":"read"}
    ]);
}

pub(in super::super) fn example(first: &str, modifiers: Value) -> Value {
    let mut doc = comparison("product");
    let unit = &mut doc["unit"];
    definitions(unit);
    variants(unit, modifiers);
    let f = &mut unit["functions"][1];
    f["extensions"] = json!({});
    f["nodes"] = json!([
        node("top.block", "block", &["choice"]),
        node("choice", "match", &["input", "arm", "else"]),
        node("input", "call", &[]),
        node("arm", "match_arm", &["pattern", "hit"]),
        node("pattern", "pattern_constructor", &["a"]),
        node("a", "pattern_binding", &[]),
        number("hit", 1),
        node("else", "match_arm", &["any", "read"]),
        node("any", "pattern_constructor", &["b"]),
        node("b", "pattern_binding", &[]),
        node("read", "identifier", &[]),
        number("x", 4)
    ]);
    patterns(f, first);
    subject(f);
    f["nodes"][2]["children"] = json!(["name", "x"]);
    doc
}

#[test]
fn only_certified_disjoint_alternatives_allow_the_next_binding() {
    for modifiers in [json!([]), json!(["example:small"])] {
        let doc = example("build", modifiers.clone());
        check(doc.clone(), true, None);
        examine(doc, true, true, Some(4));
        examine(example("make", modifiers), true, true, Some(1));
    }
    check(example("make", json!(["example:small"])), true, None);
}

#[test]
fn representations_must_be_contracted_and_discriminants_must_fit() {
    for modifiers in [
        json!(["other"]),
        json!(["example:small", "other"]),
        json!(["example:small", "example:small"]),
    ] {
        examine(example("make", modifiers), true, true, None);
    }
    for bad in [json!(-1), json!(2), json!(8), Value::Null] {
        let mut doc = example("make", json!(["example:small"]));
        let group = doc["unit"]["types"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|t| t["id"] == "group")
            .unwrap();
        group["variants"][1]["discriminant"] = bad;
        examine(doc, true, true, None);
    }
}

#[test]
fn unrelated_or_malformed_patterns_remain_unknown() {
    for (path, value) in [
        (
            "/definitions/4/extensions/example:identity/built",
            json!("case"),
        ),
        (
            "/definitions/4/extensions/example:identity/parent",
            json!("other"),
        ),
        ("/definitions/3/compilation", json!("other-unit")),
        ("/functions/1/nodes/5/type", json!("group")),
        ("/functions/1/nodes/5/binding_mode", json!("ref")),
        ("/functions/1/refs/0/status", json!("dependent")),
        ("/functions/1/accesses/0/symbol", json!("s2")),
    ] {
        let mut doc = example("build", json!([]));
        *doc["unit"].pointer_mut(path).unwrap() = value;
        examine(doc, true, true, None);
    }
}

#[test]
fn both_variants_must_be_single_field_payloads_of_the_declared_sum() {
    for (path, bad) in [
        ("/variants/1/shape", json!("record")),
        ("/variants/1/fields", json!([])),
        ("/variants/1/fields/0/name", json!("")),
    ] {
        let mut doc = example("build", json!([]));
        let group = doc["unit"]["types"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|t| t["id"] == "group")
            .unwrap();
        *group.pointer_mut(path).unwrap() = bad;
        examine(doc, true, true, None);
    }
    let mut doc = example("build", json!([]));
    let group = doc["unit"]["types"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|t| t["id"] == "group")
        .unwrap();
    group["variants"].as_array_mut().unwrap().pop();
    examine(doc, true, true, None);
    let mut doc = example("build", json!([]));
    doc["unit"]["definitions"][0]["extensions"]["example:identity"]["category"] = json!("product");
    examine(doc, true, true, None);
}

#[test]
fn even_a_proven_tag_mismatch_cannot_skip_an_ambiguous_binding() {
    let mut empty = example("build", json!([]));
    empty["unit"]["functions"][1]["nodes"][4]["children"] = json!([]);
    examine(empty, true, true, None);
    let mut extra = example("build", json!([]));
    extra["unit"]["functions"][1]["refs"][0]["instance_arguments"] = json!(["type:u32"]);
    examine(extra, true, true, None);
}
