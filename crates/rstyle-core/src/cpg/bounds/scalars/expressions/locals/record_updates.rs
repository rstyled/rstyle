//! `let x = P { b: 4, a: 2 }; let y = P { a: 7, ..x }; y.a + y.b`, with the
//! base as the last operand of the update and `members` naming only `a`.

use super::super::tests::{expression, profile};
use super::super::{ExactValue, PureExpressions, result};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::FieldPatterns;
use serde_json::{Value, json};

fn node(id: &str, kind: &str, children: &[&str], ty: &str) -> Value {
    json!({"id":id, "kind":kind, "children":children, "type":ty,
           "original_kind":kind, "provenance":{"origin":"source"}})
}

fn literal(id: &str, value: i32) -> Value {
    let mut literal = node(id, "literal", &[], "type:u32");
    literal["value"] = json!({"kind":"integer","value":value.to_string()});
    literal
}

fn declaration(nodes: &mut Vec<Value>, id: &str, operands: &[&str], members: &[&str]) {
    let binding = format!("{id}.binding");
    let init = format!("{id}.init");
    nodes.push(node(id, "local_declaration", &[&binding, &init], "pair"));
    let mut pattern = node(&binding, "pattern_binding", &[], "pair");
    pattern["binding_mode"] = json!("value");
    nodes.push(pattern);
    let mut record = node(&init, "record_construction", operands, "pair");
    record["members"] = json!(members);
    nodes.push(record);
}

fn field(id: &str, member: &str, index: u32, base: &str) -> Value {
    let mut field = node(id, "field_access", &[base], "type:u32");
    field["member"] = json!(member);
    field["member_index"] = json!(index);
    field
}

/// Writes `member = 7` and takes the other field from `x`.
fn fixture(member: &str) -> Value {
    let mut nodes = vec![node("top.block", "block", &["x", "y", "sum"], "type:u32")];
    declaration(&mut nodes, "x", &["x.b", "x.a"], &["b", "a"]);
    nodes.extend([literal("x.b", 4), literal("x.a", 2)]);
    declaration(&mut nodes, "y", &["y.named", "y.base"], &[member]);
    nodes.extend([
        literal("y.named", 7),
        node("y.base", "identifier", &[], "pair"),
    ]);
    let mut sum = node("sum", "operator", &["read.a", "read.b"], "type:u32");
    sum["operator"] = json!("add");
    nodes.extend([
        sum,
        field("read.a", "a", 0, "y.a"),
        field("read.b", "b", 1, "y.b"),
    ]);
    nodes.extend([node("y.a", "identifier", &[], "pair")]);
    nodes.extend([node("y.b", "identifier", &[], "pair")]);

    let mut doc = expression("add", 0, 0);
    let unit = &mut doc["unit"];
    unit["types"].as_array_mut().unwrap().push(json!({
        "id":"pair","spelling":"P","kind":"record","definition":"pair-decl",
        "fields":[{"name":"a","type":"type:u32"},{"name":"b","type":"type:u32"}]
    }));
    unit["definitions"].as_array_mut().unwrap().push(json!({
        "id":"pair-decl","name":"P","kind":"type","scope":"unit","stable_identity":"example:P",
        "extensions":{"example:identity":{"category":"product"}}
    }));
    let f = &mut unit["functions"][1];
    f["nodes"] = json!(nodes);
    f["places"] = json!([]);
    f["symbols"] = json!(["x", "y"].map(|id| json!({
        "id":id,"node":format!("{id}.binding"),"type":"pair",
        "name":id,"kind":"local","mutable":false,"scope":"top"
    })));
    let reads = [("y.base", "x"), ("y.a", "y"), ("y.b", "y")];
    f["refs"] = json!(reads.map(|(node, symbol)| json!({
        "node":node,"status":"resolved","target":{"kind":"symbol","id":symbol}
    })));
    let mut accesses = vec![
        json!({"node":"x.binding","symbol":"x","mode":"write"}),
        json!({"node":"y.binding","symbol":"y","mode":"write"}),
    ];
    accesses.extend(reads.map(|(node, symbol)| json!({"node":node,"symbol":symbol,"mode":"read"})));
    f["accesses"] = json!(accesses);
    doc
}

fn roles() -> PureExpressions {
    PureExpressions {
        local_bindings: true,
        record_locals: true,
        record_update_base: true,
        projections: ["record_field".into()].into(),
        field_patterns: Some(FieldPatterns {
            fields: "members".into(),
            sequence_rest: "rest".into(),
            identity: "example:identity".into(),
            kind: "category".into(),
            product: "product".into(),
            overlay: "overlay".into(),
            product_constructor: "create".into(),
            variant_constructor: "new".into(),
        }),
        ..profile()
    }
}

fn evaluate(doc: Value, contract: &PureExpressions) -> Option<i32> {
    let parsed: Document = serde_json::from_value(doc).unwrap();
    let mut value = None;
    with_facts(&parsed, "top", |facts| {
        let answer = result(facts, contract);
        if let Some((_, ExactValue::Integer(n))) = &answer {
            value = Some(n.parse::<i32>().unwrap());
        }
        let expected = value.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
        assert_eq!(answer, expected);
    });
    value
}

fn function(doc: &mut Value) -> &mut Value {
    &mut doc["unit"]["functions"][1]
}

fn node_mut<'a>(doc: &'a mut Value, id: &str) -> &'a mut Value {
    let nodes = function(doc)["nodes"].as_array_mut().unwrap();
    nodes.iter_mut().find(|n| n["id"] == id).unwrap()
}

fn with_origin(member: &str, origin: &str, value: i32) -> Value {
    let mut doc = fixture(member);
    node_mut(&mut doc, origin)["value"]["value"] = json!(value.to_string());
    doc
}

#[test]
fn each_read_follows_only_the_operand_or_the_base_field_it_names() {
    let roles = roles();
    // a = 7 from the operand, b = 4 from `x`; the mirror keeps a = 2.
    assert_eq!(evaluate(fixture("a"), &roles), Some(11));
    assert_eq!(evaluate(fixture("b"), &roles), Some(9));
    // Only the omitted field of the base reaches the result.
    assert_eq!(evaluate(with_origin("a", "x.b", 5), &roles), Some(12));
    assert_eq!(evaluate(with_origin("a", "x.a", 9), &roles), Some(11));
    assert_eq!(evaluate(with_origin("b", "x.a", 9), &roles), Some(16));
    assert_eq!(evaluate(with_origin("b", "x.b", 5), &roles), Some(9));
}

#[test]
fn a_base_counts_only_under_the_producer_contract() {
    for contract in [
        PureExpressions {
            record_update_base: false,
            ..roles()
        },
        PureExpressions {
            record_locals: false,
            ..roles()
        },
        PureExpressions {
            projections: Default::default(),
            ..roles()
        },
    ] {
        assert_eq!(evaluate(fixture("a"), &contract), None);
    }
}

#[test]
fn a_construction_without_named_fields_copies_the_base() {
    let mut doc = fixture("a");
    let init = node_mut(&mut doc, "y.init");
    init["children"] = json!(["y.base"]);
    init["members"] = json!([]);
    assert_eq!(evaluate(doc, &roles()), Some(6));
}

#[test]
fn a_direct_projection_of_an_update_selects_the_same_field() {
    for (member, read, index, expected) in [("a", "b", 1, 4), ("a", "a", 0, 7), ("b", "a", 0, 2)] {
        let mut doc = fixture(member);
        let f = function(&mut doc);
        f["nodes"][0]["children"] = json!(["x", "direct"]);
        let nodes = f["nodes"].as_array_mut().unwrap();
        nodes.push(field("direct", read, index, "y.init"));
        // The update is now the projected operand, not an initializer.
        let unused = ["y", "y.binding", "sum", "read.a", "read.b", "y.a", "y.b"];
        nodes.retain(|n| !unused.contains(&n["id"].as_str().unwrap()));
        f["symbols"].as_array_mut().unwrap().truncate(1);
        f["refs"].as_array_mut().unwrap().truncate(1);
        f["accesses"] = json!([
            {"node":"x.binding","symbol":"x","mode":"write"},
            {"node":"y.base","symbol":"x","mode":"read"}
        ]);
        assert_eq!(evaluate(doc.clone(), &roles()), Some(expected));
        let off = PureExpressions {
            record_update_base: false,
            ..roles()
        };
        assert_eq!(evaluate(doc, &off), None);
    }
}

#[test]
fn the_base_must_be_one_unadjusted_read_of_an_immutable_local_of_the_same_type() {
    for (path, bad) in [
        ("/symbols/0/mutable", json!(true)),
        ("/symbols/0/kind", json!("parameter")),
        ("/refs/0/status", json!("unresolved")),
        ("/refs/0/target/id", json!("y")),
        ("/refs/0/target/kind", json!("definition")),
        ("/accesses/2/mode", json!("write")),
        ("/accesses/2/mode", json!("read_write")),
    ] {
        let mut doc = fixture("a");
        *function(&mut doc).pointer_mut(path).unwrap() = bad;
        assert_eq!(evaluate(doc, &roles()), None, "{path}");
    }
    for (key, bad) in [
        ("adjustments", json!([{"kind":"deref"}])),
        ("type", json!("type:u32")),
        ("synthetic", json!(true)),
        ("kind", json!("call")),
    ] {
        let mut doc = fixture("a");
        node_mut(&mut doc, "y.base")[key] = bad;
        assert_eq!(evaluate(doc, &roles()), None, "{key}");
    }
}

#[test]
fn a_second_write_or_a_place_of_the_base_keeps_the_update_unknown() {
    let mut doc = fixture("a");
    function(&mut doc)["accesses"]
        .as_array_mut()
        .unwrap()
        .push(json!({"node":"sum","symbol":"x","mode":"write"}));
    assert_eq!(evaluate(doc, &roles()), None);

    let mut doc = fixture("a");
    function(&mut doc)["places"] = json!([{"id":"p","node":"y.base","root":{"symbol":"x"},
        "path":[],"access":"read","mode":"value","type":"pair"}]);
    assert_eq!(evaluate(doc, &roles()), None);
}

#[test]
fn named_operands_must_be_distinct_declared_and_known() {
    for (key, bad) in [
        ("members", Value::Null),
        ("members", json!(["z"])),
        ("members", json!(["a", "a"])),
        ("members", json!(["a", "b"])),
        ("members", json!([])),
        ("synthetic", json!(true)),
        ("adjustments", json!([{"kind":"deref"}])),
    ] {
        let mut doc = fixture("a");
        node_mut(&mut doc, "y.init")[key] = bad;
        assert_eq!(evaluate(doc, &roles()), None, "{key}");
    }
    for (key, bad) in [
        ("type", json!("pair")),
        ("value", json!({"kind":"integer","value":"128"})),
    ] {
        let mut doc = fixture("a");
        node_mut(&mut doc, "y.named")[key] = bad;
        assert_eq!(evaluate(doc, &roles()), None, "{key}");
    }
    // Two operands beyond the names leave no single base.
    let mut doc = fixture("a");
    function(&mut doc)["nodes"]
        .as_array_mut()
        .unwrap()
        .push(literal("extra", 1));
    node_mut(&mut doc, "y.init")["children"] = json!(["y.named", "extra", "y.base"]);
    assert_eq!(evaluate(doc, &roles()), None);
}

#[test]
fn an_unknown_base_field_or_a_partial_origin_keeps_the_update_unknown() {
    assert_eq!(evaluate(with_origin("a", "x.a", 128), &roles()), None);
    let mut doc = fixture("a");
    let ty = doc["unit"]["types"]
        .as_array_mut()
        .unwrap()
        .last_mut()
        .unwrap();
    ty["fields"][1]["embedded"] = json!(true);
    assert_eq!(evaluate(doc, &roles()), None);
    let mut doc = fixture("a");
    let definition = doc["unit"]["definitions"]
        .as_array_mut()
        .unwrap()
        .last_mut()
        .unwrap();
    definition["destructor"] = json!(true);
    assert_eq!(evaluate(doc, &roles()), None);
}

#[test]
fn even_an_explicitly_replaced_field_must_exist_in_the_base() {
    use super::super::{Evaluator, Scalar};
    let doc: Document = serde_json::from_value(fixture("a")).unwrap();
    let profile = roles();
    with_facts(&doc, "top", |facts| {
        let node = facts.body.node("y.init").unwrap();
        let fields = facts.ty(node).unwrap().fields.as_deref().unwrap();
        let mut eval = Evaluator {
            facts,
            profile: &profile,
            locals: Default::default(),
            parameters: Default::default(),
        };
        let mut held = std::collections::BTreeMap::from([("b".to_owned(), Scalar::Int(4))]);
        eval.locals
            .insert("x.binding".into(), Scalar::Record(held.clone().into()));
        assert!(eval.updated_fields(node, fields, 3).is_none());
        held.insert("a".into(), Scalar::Int(2));
        eval.locals
            .insert("x.binding".into(), Scalar::Record(held.into()));
        let updated = eval.updated_fields(node, fields, 3).unwrap();
        assert_eq!(updated["a"], Scalar::Int(7));
        assert_eq!(updated["b"], Scalar::Int(4));
    });
}
