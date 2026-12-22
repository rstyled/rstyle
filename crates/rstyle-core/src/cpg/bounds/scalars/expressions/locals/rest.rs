use super::super::observations::roles;
use super::super::tests::{expression, profile};
use super::super::{ExactValue, PureExpressions, result};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::{FieldPatterns, LayoutQueries};
use serde_json::{Value, json};

fn node(id: &str, kind: &str, ty: &str, children: &[&str]) -> Value {
    json!({"id":id, "kind":kind, "original_kind":kind, "type":ty, "children":children,
        "provenance":{"origin":"source"}})
}

fn read(id: &str) -> Value {
    json!({"node":id, "status":"resolved", "target":{"kind":"symbol","id":"local"}})
}

fn fixture(empty: bool) -> Value {
    let mut doc = expression("add", 2, 3);
    let unit = &mut doc["unit"];
    let (product, elements) = if empty {
        (
            json!({"id":"group","spelling":"empty","kind":"unit"}),
            &[][..],
        )
    } else {
        (
            json!({"id":"group","spelling":"pair","kind":"tuple","items":["type:u32","type:u32"]}),
            &["x", "y"][..],
        )
    };
    unit["types"].as_array_mut().unwrap().push(product);
    let f = &mut unit["functions"][1];
    let mut binding = node("bind", "pattern_binding", "group", &[]);
    binding["binding_mode"] = json!("value");
    let mut tail = node("tail", "literal", "type:u32", &[]);
    tail["value"] = json!({"kind":"integer","value":"7"});
    let mut nodes = vec![
        node("top.block", "block", "type:u32", &["decl", "choice"]),
        node("decl", "local_declaration", "group", &["bind", "make"]),
        binding,
        node("make", "tuple", "group", elements),
        node("choice", "match", "type:u32", &["input", "arm"]),
        node("input", "identifier", "group", &[]),
        node("arm", "match_arm", "type:u32", &["rest", "tail"]),
        node("rest", "pattern_tuple", "group", &[]),
        tail,
    ];
    if !empty {
        nodes.extend([f["nodes"][2].clone(), f["nodes"][3].clone()]);
    }
    f["nodes"] = json!(nodes);
    f["signature"]["parameters"] = json!([]);
    f["places"] = json!([]);
    f["symbols"] = json!([{"kind":"local","id":"local","node":"bind","name":"value",
        "type":"group","mutable":false,"scope":"top"}]);
    f["refs"] = json!([read("input")]);
    f["accesses"] = json!([
        {"node":"bind","symbol":"local","mode":"write"},
        {"node":"input","symbol":"local","mode":"read"}
    ]);
    f["extensions"] = json!({"example:node-data":{"rest":{"parts":{"rest_index":0}}}});
    doc
}

fn contract() -> PureExpressions {
    PureExpressions {
        local_bindings: true,
        tuple_locals: true,
        tuple_patterns: true,
        unit_tuple: true,
        ordered_patterns: true,
        node_observations: Some(roles()),
        field_patterns: Some(FieldPatterns {
            fields: "parts".into(),
            sequence_rest: "gap".into(),
            identity: "example:identity".into(),
            kind: "category".into(),
            product: "product".into(),
            overlay: "overlay".into(),
            product_constructor: "create".into(),
            variant_constructor: "make".into(),
        }),
        ..profile()
    }
}

fn check(doc: Value, contract: PureExpressions, expected: Option<u64>) {
    let parsed: Document = serde_json::from_value(doc).unwrap();
    with_facts(&parsed, "top", |facts| {
        let want = expected.map(|v| ("top.block".to_owned(), ExactValue::Integer(v.to_string())));
        assert_eq!(result(facts, &contract), want);
    });
}

#[test]
fn a_rest_covers_all_stored_items_including_an_explicit_empty_product() {
    for empty in [true, false] {
        check(fixture(empty), contract(), Some(7));
        for bad in [json!({}), json!({"rest_index":1}), Value::Null] {
            let mut doc = fixture(empty);
            doc["unit"]["functions"][1]["extensions"]["example:node-data"]["rest"]["parts"] = bad;
            check(doc, contract(), None);
        }
        let mut doc = fixture(empty);
        doc["unit"]["functions"][1]["extensions"] = json!({});
        check(doc, contract(), None);
    }
    check(
        fixture(true),
        PureExpressions {
            unit_tuple: false,
            ..contract()
        },
        None,
    );
}

#[test]
fn an_unread_element_still_requires_a_value_and_real_field_patterns_stay_unknown() {
    let mut doc = fixture(false);
    doc["unit"]["functions"][1]["nodes"][10]["value"]["value"] = json!("128");
    check(doc, contract(), None);
    let mut doc = fixture(false);
    let f = &mut doc["unit"]["functions"][1];
    f["nodes"][7]["children"] = json!(["a", "b"]);
    f["extensions"] = json!({});
    f["nodes"].as_array_mut().unwrap().extend([
        node("a", "pattern_wildcard", "type:u32", &[]),
        node("b", "pattern_wildcard", "type:u32", &[]),
    ]);
    check(doc, contract(), None);
}

fn measurement() -> PureExpressions {
    let mut roles = contract();
    roles.types.insert("example:word".into());
    roles.layout = Some(LayoutQueries {
        facts: "example:legacy".into(),
        size: "example:size".into(),
        alignment: "example:align".into(),
        borrowed_size: Some("example:extent".into()),
    });
    roles
}

fn query_types(unit: &mut Value) {
    unit["types"].as_array_mut().unwrap().extend([
        json!({"id":"word","spelling":"word","key":"example:word","kind":"integer",
            "signed":false,"pointer_sized":true,"bits":64}),
        json!({"id":"parameter","spelling":"parameter","kind":"parameter","index":0}),
        json!({"id":"formal","spelling":"formal","kind":"reference","mode":"shared","target":"parameter"}),
        json!({"id":"actual","spelling":"actual","kind":"reference","mode":"shared","target":"group"}),
        json!({"id":"signature","spelling":"signature","kind":"function","parameters":["actual"],
            "result":"word","definition":"measure"}),
    ]);
    unit["definitions"].as_array_mut().unwrap().push(json!({
        "id":"measure","kind":"function","name":"measure","stable_identity":"measure",
        "scope":"library","standard":true,"operation":"example:extent",
        "callable":{"generics":1,"parameters":["formal"],"result":"word"}
    }));
}

fn query(empty: bool) -> Value {
    let mut doc = fixture(empty);
    query_types(&mut doc["unit"]);
    let f = &mut doc["unit"]["functions"][1];
    f["signature"]["result"] = json!("word");
    let mut borrow = node("borrow", "reference", "actual", &["value"]);
    borrow["adjustments"] = json!([
        {"kind":"auto_deref","target":"group"},
        {"kind":"auto_ref","mode":"shared","target":"actual"},
    ]);
    let nodes = f["nodes"].as_array_mut().unwrap();
    for index in [0, 4, 6] {
        nodes[index]["type"] = json!("word");
    }
    nodes[8] = node("tail", "call", "word", &["function", "borrow"]);
    nodes.extend([
        node("function", "identifier", "signature", &[]),
        borrow,
        node("value", "identifier", "group", &[]),
    ]);
    let target = json!({"kind":"definition","id":"measure"});
    f["refs"].as_array_mut().unwrap().extend([
        read("value"),
        json!({"node":"function","target":target,"status":"resolved"}),
        json!({"node":"tail","target":target,"status":"resolved","dispatch":"static",
            "instance_arguments":["group"],"calls_back":{"value":false,"reason":"closed"}}),
    ]);
    f["accesses"]
        .as_array_mut()
        .unwrap()
        .push(json!({"node":"value","mode":"read","symbol":"local"}));
    let bytes = if empty { 0 } else { 2 };
    f["extensions"]["example:node-data"]["tail"] =
        json!({"layout":{"type":"group","size":bytes,"alignment":1}});
    doc
}

#[test]
fn only_a_measured_borrow_of_the_typed_local_supplies_the_size() {
    check(query(true), measurement(), Some(0));
    check(query(false), measurement(), Some(2));
    let mut roles = measurement();
    roles.layout.as_mut().unwrap().borrowed_size = None;
    check(query(false), roles, None);
    let mut doc = query(false);
    doc["unit"]["definitions"]
        .as_array_mut()
        .unwrap()
        .last_mut()
        .unwrap()["standard"] = json!(false);
    check(doc, measurement(), None);
}

#[test]
fn layouts_cannot_bypass_unknown_effects_or_inconsistent_reborrows() {
    for (path, bad) in [
        (
            "/extensions/example:node-data/tail/layout/type",
            json!("word"),
        ),
        ("/extensions/example:node-data/tail/layout", Value::Null),
        ("/nodes/12/adjustments/0/target", json!("word")),
        ("/nodes/12/adjustments/1/mode", json!("exclusive")),
        ("/nodes/12/adjustments", json!([])),
        ("/nodes/12/kind", json!("block")),
        ("/nodes/12/children", json!([])),
        ("/nodes/13/kind", json!("call")),
        ("/refs/1/target/id", json!("missing")),
        ("/refs/3/instance_arguments/0", json!("word")),
        ("/refs/3/calls_back/value", json!(true)),
        ("/accesses/2/mode", json!("write")),
        ("/symbols/0/mutable", json!(true)),
    ] {
        let mut doc = query(false);
        *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = bad;
        check(doc, measurement(), None);
    }
}

#[test]
fn a_rest_cannot_hide_a_nested_local_product() {
    let mut doc = fixture(false);
    let unit = &mut doc["unit"];
    let types = unit["types"].as_array_mut().unwrap();
    types.last_mut().unwrap()["items"] = json!(["type:u32", "inner"]);
    types.push(json!({"id":"inner","kind":"tuple","spelling":"single","items":["type:u32"]}));
    let nodes = unit["functions"][1]["nodes"].as_array_mut().unwrap();
    nodes[3]["children"] = json!(["x", "nested"]);
    nodes.push(node("nested", "tuple", "inner", &["y"]));
    check(doc, contract(), None);
}

#[test]
fn an_empty_product_read_needs_tuple_storage_and_the_unit_role() {
    use super::super::{Evaluator, Scalar};
    let parsed: Document = serde_json::from_value(fixture(true)).unwrap();
    with_facts(&parsed, "top", |facts| {
        let input = facts.body.node("input").unwrap();
        let read = |roles: PureExpressions, value| {
            let eval = Evaluator {
                facts,
                profile: &roles,
                locals: [("bind".to_owned(), value)].into(),
                parameters: Default::default(),
            };
            eval.tuple_local(input)
        };
        let empty = Scalar::Tuple(Vec::new());
        assert_eq!(read(contract(), empty.clone()), Some(vec![]));
        assert_eq!(read(contract(), Scalar::Int(0)), None);
        let disabled = PureExpressions {
            tuple_locals: false,
            ..contract()
        };
        assert_eq!(read(disabled, empty.clone()), None);
        let ordinary = PureExpressions {
            unit_tuple: false,
            ..contract()
        };
        assert_eq!(read(ordinary, empty), None);
    });
}
