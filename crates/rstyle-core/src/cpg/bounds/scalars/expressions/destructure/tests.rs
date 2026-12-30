use super::super::observations::roles;
use super::super::tests::{expression, profile};
use super::super::{ExactValue, PureExpressions, result};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::{FieldPatterns, SumConstructors, TaggedPayloads};
use serde_json::{Value, json};

mod products;

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    examine(doc, enabled, false, expected);
}

fn fields(enabled: bool, tags: bool) -> PureExpressions {
    let mut base = profile();
    base.operators.insert("sub".into());
    PureExpressions {
        local_bindings: true,
        ordered_patterns: true,
        tuple_patterns: true,
        node_observations: Some(roles()),
        field_patterns: enabled.then(|| FieldPatterns {
            fields: "mapping".into(),
            sequence_rest: "gap".into(),
            identity: "example:identity".into(),
            kind: "category".into(),
            product: "product".into(),
            overlay: "overlay".into(),
            product_constructor: "make.record".into(),
            variant_constructor: "make.case".into(),
        }),
        tagged_payloads: tags.then(|| TaggedPayloads {
            nominal: "sum".into(),
            unsigned: [("example:small".into(), 3)].into(),
        }),
        constructors: enabled.then(|| SumConstructors {
            identity: "example:identity".into(),
            nominal: "parent".into(),
            variant: "built".into(),
            single_payload: Default::default(),
        }),
        ..base
    }
}

pub(super) fn with_tagged_sum(test: impl FnOnce(&super::Evaluator<'_, '_, '_>)) {
    let doc = products::tags::example("build", json!([]));
    let parsed: Document = serde_json::from_value(doc).unwrap();
    with_facts(&parsed, "top", |facts| {
        test(&super::Evaluator {
            facts,
            profile: &fields(true, true),
            locals: Default::default(),
            parameters: Default::default(),
        });
    });
}

fn examine(doc: Value, enabled: bool, tags: bool, expected: Option<i32>) {
    let contract = fields(enabled, tags);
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

fn declaration(category: &str) -> Value {
    json!({"id":"decl","kind":"type","name":"decl","stable_identity":"decl","scope":"unit",
        "extensions":{"example:identity":{"category":category}}})
}

fn record() -> Value {
    let mut doc = local(
        "record_construction",
        node("pattern", "pattern_constructor", &["a", "b"]),
        json!({"id":"group","spelling":"group","kind":"record","definition":"decl","fields":[
            {"name":"first","type":"type:u32"}, {"name":"second","type":"type:u32"},
            {"name":"third","type":"type:u32"}]}),
    );
    doc["unit"]["definitions"]
        .as_array_mut()
        .unwrap()
        .push(declaration("product"));
    let f = &mut doc["unit"]["functions"][1];
    f["nodes"][3]["members"] = json!(["second", "third", "first"]);
    f["refs"].as_array_mut().unwrap().push(json!({
        "node":"pattern","status":"resolved","target":{"kind":"definition","id":"decl"}
    }));
    f["extensions"] = json!({"example:node-data":{"pattern":{
        "mapping":{"members":["first","second"],"rest":true}
    }}});
    doc
}

#[test]
fn bindings_follow_member_names_instead_of_either_source_order() {
    check(record(), true, Some(7));
    for bad in [
        json!({"members":["first","first"],"rest":true}),
        json!({"members":["first","other"],"rest":true}),
        json!({"members":["first","second"],"rest":false}),
        json!({"members":["first"],"rest":true}),
        Value::Null,
    ] {
        let mut doc = record();
        doc["unit"]["functions"][1]["extensions"]["example:node-data"]["pattern"]["mapping"] = bad;
        check(doc, true, None);
    }
    let mut doc = record();
    doc["unit"]["functions"][1]["refs"][2]["target"]["id"] = json!("other");
    check(doc, true, None);
}

#[test]
fn a_record_modifier_requires_more_than_a_matching_field_map() {
    let mut doc = record();
    check(doc.clone(), true, Some(7));
    let types = doc["unit"]["types"].as_array_mut().unwrap();
    let group = types.iter_mut().find(|t| t["id"] == "group").unwrap();
    group["modifiers"] = json!(["example:opaque"]);
    check(doc, true, None);
}

fn comparison(category: &str) -> Value {
    let mut doc = record();
    *doc["unit"]["definitions"]
        .as_array_mut()
        .unwrap()
        .last_mut()
        .unwrap() = declaration(category);
    let f = &mut doc["unit"]["functions"][1];
    let mut input = f["nodes"][3].clone();
    if category == "overlay" {
        input["members"] = json!(["second"]);
        input["children"] = json!(["x"]);
    }
    f["refs"] = json!([f["refs"][2]]);
    f["symbols"] = json!([]);
    f["accesses"] = json!([]);
    f["nodes"] = json!([
        node("top.block", "block", &["choice"]),
        node("choice", "match", &["input", "arm", "else"]),
        input,
        node("arm", "match_arm", &["pattern", "hit"]),
        node("pattern", "pattern_constructor", &["test"]),
        node("test", "pattern_literal", &[]),
        number("hit", 1),
        node("else", "match_arm", &["any", "miss"]),
        node("any", "pattern_wildcard", &[]),
        number("miss", 0),
        number("x", 4),
        number("y", 7),
        number("z", 11)
    ]);
    f["extensions"] = json!({"example:node-data":{
        "pattern":{"mapping":{"members":["second"],"rest":category != "overlay"}},
        "test":{"value":{"kind":"integer","value":"4"}}
    }});
    doc
}

#[test]
fn a_different_overlay_field_is_unknown_even_when_types_coincide() {
    for category in ["product", "overlay"] {
        let mut doc = comparison(category);
        check(doc.clone(), true, Some(1));
        doc["unit"]["functions"][1]["nodes"][10]["value"]["value"] = json!("5");
        check(doc, true, Some(0));
    }
    let mut doc = comparison("overlay");
    doc["unit"]["functions"][1]["extensions"]["example:node-data"]["pattern"]["mapping"]["members"] =
        json!(["first"]);
    check(doc, true, None);
    check(comparison("unrecognized"), true, None);
}

fn singleton() -> Value {
    let mut doc = comparison("sum");
    let unit = &mut doc["unit"];
    let definitions = unit["definitions"].as_array_mut().unwrap();
    definitions.last_mut().unwrap()["compilation"] = json!("unit-1");
    definitions.push(json!({
        "id":"case","kind":"variant","name":"member","stable_identity":"case","scope":"unit",
        "compilation":"unit-1","extensions":{"example:identity":{"parent":"decl"}}
    }));
    let ty = unit["types"].as_array_mut().unwrap().last_mut().unwrap();
    *ty = json!({"id":"group","spelling":"group","kind":"sum","definition":"decl",
        "variants":[{"name":"member","definition":"case","shape":"record","fields":ty["fields"]}]});
    unit["functions"][1]["refs"][0]["target"] = json!({"kind":"variant","id":"case"});
    doc
}

#[test]
fn a_single_record_variant_must_still_belong_to_its_sum() {
    for (key, bad) in [
        ("compilation", json!("unit-2")),
        (
            "extensions",
            json!({"example:identity":{"parent":"elsewhere"}}),
        ),
        ("extensions", json!({})),
    ] {
        let mut doc = singleton();
        let definitions = doc["unit"]["definitions"].as_array_mut().unwrap();
        definitions.last_mut().unwrap()[key] = bad;
        check(doc, true, None);
    }
}

#[test]
fn a_record_without_a_variant_reference_needs_an_unambiguous_declaration() {
    let mut doc = singleton();
    check(doc.clone(), true, Some(1));
    let ty = doc["unit"]["types"]
        .as_array_mut()
        .unwrap()
        .last_mut()
        .unwrap();
    ty["variants"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"other","shape":"unit"}));
    check(doc, true, None);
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

#[test]
fn tuple_and_sequence_bindings_require_the_declared_shape_even_inside_a_gap() {
    let mut wrong = tuple(json!({"rest_index":1}));
    wrong["unit"]["functions"][1]["nodes"][3]["kind"] = json!("array");
    check(wrong, true, None);
    for (i, key, bad) in [
        (3, "synthetic", json!(true)),
        (3, "children", json!(["x", "z"])),
        (5, "type", json!("group")),
        (7, "type", json!("remainder")),
        (8, "kind", json!("pattern_literal")),
    ] {
        let mut doc = sequence();
        doc["unit"]["functions"][1]["nodes"][i][key] = bad;
        check(doc, true, None);
    }
}

#[test]
fn an_oversized_pattern_is_rejected_before_its_rest_can_hide_additional_parts() {
    let mut doc = sequence();
    let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
    for i in 0..30 {
        let id = format!("discard{i}");
        nodes[2]["children"].as_array_mut().unwrap().push(json!(id));
        nodes.push(node(&id, "pattern_wildcard", &[]));
    }
    check(doc, true, None);
}

#[test]
fn record_matching_rejects_inconsistent_member_and_initializer_evidence() {
    for (i, key, bad) in [
        (2, "members", json!(["second"])),
        (4, "type", json!("type:u32")),
        (10, "type", json!("group")),
    ] {
        let mut doc = comparison("product");
        doc["unit"]["functions"][1]["nodes"][i][key] = bad;
        check(doc, true, None);
    }
    for (mut doc, path, bad) in [
        (singleton(), "/variants/0/shape", json!("tuple")),
        (comparison("overlay"), "/fields/1/name", json!("first")),
        (comparison("product"), "/kind", json!("tuple")),
    ] {
        let group = doc["unit"]["types"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap();
        *group.pointer_mut(path).unwrap() = bad;
        check(doc, true, None);
    }
    let mut doc = comparison("overlay");
    let group = doc["unit"]["types"]
        .as_array_mut()
        .unwrap()
        .last_mut()
        .unwrap();
    group["fields"][1]["embedded"] = json!(true);
    check(doc, true, None);
}

#[test]
fn a_missing_active_member_or_an_empty_product_cannot_supply_a_pattern() {
    for category in ["overlay", "product"] {
        let mut doc = comparison(category);
        check(doc.clone(), true, Some(1));
        let input = &mut doc["unit"]["functions"][1]["nodes"][2];
        input["members"] = json!([]);
        if category == "product" {
            input["children"] = json!([]);
        }
        check(doc, true, None);
    }
}
