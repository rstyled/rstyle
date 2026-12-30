use super::super::tests::{expression, profile};
use super::super::{ExactValue, PureExpressions, result};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::FieldPatterns;
use serde_json::{Value, json};

fn node(id: &str, kind: &str, children: &[&str], ty: &str) -> Value {
    json!({"id":id, "kind":kind, "children":children, "type":ty,
           "original_kind":kind, "synthetic":false, "adjustments":[], "provenance":{"origin":"source"}})
}

fn declaration(nodes: &mut Vec<Value>, id: &str, fields: [(&str, i32); 2]) {
    let binding = format!("{id}.binding");
    let init = format!("{id}.init");
    nodes.push(node(id, "local_declaration", &[&binding, &init], "pair"));
    let mut pattern = node(&binding, "pattern_binding", &[], "pair");
    pattern["binding_mode"] = json!("value");
    nodes.push(pattern);
    let [first, last] = fields.map(|(name, _)| format!("{id}.{name}"));
    let mut record = node(&init, "record_construction", &[&first, &last], "pair");
    record["members"] = json!(fields.map(|(name, _)| name));
    nodes.push(record);
    for (name, value) in fields {
        let mut literal = node(&format!("{id}.{name}"), "literal", &[], "type:u32");
        literal["value"] = json!({"kind":"integer","value":value.to_string()});
        nodes.push(literal);
    }
}

fn compare(nodes: &mut Vec<Value>, member: &str, index: u32) {
    let mut eq = node(
        member,
        "operator",
        &[&format!("x-{member}"), &format!("y-{member}")],
        "type:bool",
    );
    eq["operator"] = json!("eq");
    nodes.push(eq);
    for id in ["x", "y"] {
        let base = format!("read-{id}-{member}");
        let mut field = node(
            &format!("{id}-{member}"),
            "field_access",
            &[&base],
            "type:u32",
        );
        field["member"] = json!(member);
        field["member_index"] = json!(index);
        nodes.push(field);
        nodes.push(node(&base, "identifier", &[], "pair"));
    }
}

fn symbols(f: &mut Value) {
    f["symbols"] = json!(["x", "y"].map(|id| json!({
        "id":id,"node":format!("{id}.binding"),"type":"pair",
        "name":id,"kind":"local","mutable":false,"scope":"top"
    })));
    let mut refs = Vec::new();
    let mut accesses = Vec::new();
    for id in ["x", "y"] {
        accesses.push(json!({"node":format!("{id}.binding"), "symbol":id, "mode":"write"}));
        for name in ["a", "b"] {
            let read = format!("read-{id}-{name}");
            refs.push(json!({"node":read,"status":"resolved","target":{"kind":"symbol","id":id}}));
            accesses.push(json!({"node":read,"symbol":id,"mode":"read"}));
        }
    }
    f["refs"] = json!(refs);
    f["accesses"] = json!(accesses);
}

fn fixture() -> Value {
    let mut doc = expression("add", 2, 4);
    let unit = &mut doc["unit"];
    unit["types"][2]["key"] = json!("example:truth");
    unit["types"].as_array_mut().unwrap().push(json!({
        "id":"pair","spelling":"example","kind":"record","definition":"pair-decl",
        "fields":[{"name":"a","type":"type:u32"},{"name":"b","type":"type:u32"}]
    }));
    unit["definitions"].as_array_mut().unwrap().push(json!({
        "id":"pair-decl","name":"example","kind":"type","scope":"library",
        "stable_identity":"example:pair","compilation":"abc","standard":true,
        "extensions":{"example:identity":{"category":"product"}}
    }));
    let mut nodes = vec![node("top.block", "block", &["x", "y", "both"], "type:bool")];
    declaration(&mut nodes, "x", [("b", 4), ("a", 2)]);
    declaration(&mut nodes, "y", [("a", 2), ("b", 4)]);
    let mut both = node("both", "operator", &["a", "b"], "type:bool");
    both["operator"] = json!("and");
    nodes.push(both);
    compare(&mut nodes, "a", 0);
    compare(&mut nodes, "b", 1);
    let f = &mut unit["functions"][1];
    f["signature"]["parameters"] = json!([]);
    f["signature"]["result"] = json!("type:bool");
    f["nodes"] = json!(nodes);
    f["places"] = json!([]);
    symbols(f);
    doc
}

fn roles() -> PureExpressions {
    PureExpressions {
        local_bindings: true,
        record_locals: true,
        projections: ["record_field".into()].into(),
        operators: ["and".into(), "eq".into()].into(),
        types: ["example:truth".into(), "example:number".into()].into(),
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

fn check(doc: Value, contract: PureExpressions, expected: Option<bool>) {
    let parsed: Document = serde_json::from_value(doc).unwrap();
    with_facts(&parsed, "top", |facts| {
        let want = expected.map(|v| ("top.block".to_owned(), ExactValue::Boolean(v)));
        assert_eq!(result(facts, &contract), want);
    });
}

#[test]
fn two_immutable_records_keep_distinct_named_fields_in_declaration_order() {
    check(fixture(), roles(), Some(true));
    let mut doc = fixture();
    doc["unit"]["functions"][1]["nodes"][10]["value"]["value"] = json!("5");
    check(doc, roles(), Some(false));
    check(
        fixture(),
        PureExpressions {
            record_locals: false,
            ..roles()
        },
        None,
    );
    check(
        fixture(),
        PureExpressions {
            field_patterns: None,
            ..roles()
        },
        None,
    );
    check(
        fixture(),
        PureExpressions {
            projections: Default::default(),
            ..roles()
        },
        None,
    );
}

#[test]
fn reads_require_an_unambiguous_immutable_binding_and_a_typed_field() {
    for (path, bad) in [
        ("/symbols/1/mutable", json!(true)),
        ("/symbols/0/type", json!("type:u32")),
        ("/accesses/1/mode", json!("write")),
        ("/refs/2/target/id", json!("x")),
        ("/refs/3/status", json!("unresolved")),
        ("/nodes/2/binding_mode", json!("reference")),
        ("/nodes/3/members", json!(["b", "b"])),
        ("/nodes/4/value/value", json!("128")),
        ("/nodes/13/member", json!("b")),
        ("/nodes/13/member_index", json!(1)),
        ("/nodes/13/type", json!("type:bool")),
        ("/nodes/14/adjustments", json!([{"kind":"deref"}])),
        ("/nodes/21/synthetic", json!(true)),
        (
            "/places",
            json!([{"id":"p","node":"x-a","root":{"symbol":"x"},"path":[],
            "access":"write","mode":"value","type":"type:u32"}]),
        ),
    ] {
        let mut doc = fixture();
        *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = bad;
        check(doc, roles(), None);
    }
}

#[test]
fn records_with_unknown_or_overlapping_storage_are_rejected() {
    for (field, bad) in [
        ("kind", json!("other")),
        ("destructor", json!(true)),
        (
            "extensions",
            json!({"example:identity":{"category":"overlay"}}),
        ),
        ("extensions", json!({})),
    ] {
        let mut doc = fixture();
        doc["unit"]["definitions"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap()[field] = bad;
        check(doc, roles(), None);
    }
}
