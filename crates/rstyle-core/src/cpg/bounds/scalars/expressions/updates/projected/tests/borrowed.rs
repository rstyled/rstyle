use super::fixtures::{literal, node};
use super::{PureExpressions, Record, document, evaluate, projected_profile};
use crate::runtime_bounds::contracts::FieldPatterns;
use serde_json::{Value, json};

fn roles(enabled: bool) -> PureExpressions {
    let mut profile = PureExpressions {
        ordered_patterns: true,
        field_patterns: Some(FieldPatterns {
            fields: "mapping".into(),
            sequence_rest: "gap".into(),
            identity: "example:identity".into(),
            kind: "shape".into(),
            product: "product".into(),
            overlay: "overlay".into(),
            product_constructor: "make.record".into(),
            variant_constructor: "make.case".into(),
        }),
        ..projected_profile(true, false)
    };
    profile.projected_writes.as_mut().unwrap().shared_field_read =
        enabled.then(|| "example:load".into());
    profile.operators.insert("sub".to_owned());
    profile
}

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    evaluate(doc, roles(enabled), expected);
}

fn binding(id: &str, ty: &str, mode: &str) -> Value {
    let mut site = node(id, "pattern_binding", Some(ty), &[]);
    site["binding_mode"] = json!(mode);
    site
}

fn nodes(input: u32) -> Vec<Value> {
    let number = Some("scalar");
    let record = Some("product");
    let reference = Some("shared");
    let mut initial = node("init", "record_construction", record, &["left", "right"]);
    initial["members"] = json!(["b", "a"]);
    let mut load = node("load", "operator", number, &["read"]);
    load["operator"] = json!("example:load");
    let mut update = node(
        "update",
        "compound_assignment",
        Some("type:unit"),
        &["write", "load"],
    );
    update["operator"] = json!("add");
    vec![
        node("top.block", "block", number, &["decl", "store", "result"]),
        node("decl", "local_declaration", record, &["pattern", "init"]),
        node(
            "pattern",
            "pattern_constructor",
            record,
            &["borrow", "slot"],
        ),
        binding("borrow", "shared", "shared"),
        binding("slot", "scalar", "value"),
        initial,
        literal("left", "scalar", 2),
        literal("right", "scalar", input),
        node("store", "expression_statement", None, &["update"]),
        update,
        node("write", "identifier", number, &[]),
        load,
        node("read", "identifier", reference, &[]),
        node("result", "identifier", number, &[]),
    ]
}

fn bindings(f: &mut Value) {
    f["symbols"] = json!([
        {"id":"out","kind":"local","name":"sum","type":"scalar","node":"slot",
            "scope":"top","mutable":true},
        {"id":"in","kind":"local","name":"part","type":"shared","node":"borrow",
            "scope":"top","mutable":false}
    ]);
    let site = |id: &str, symbol: &str| json!({"node":id,"status":"resolved","target":{"kind":"symbol","id":symbol}});
    f["refs"] = json!([
        {"node":"pattern","status":"resolved","target":{"kind":"definition","id":"def:product"}},
        site("read","in"), site("write","out"), site("result","out")
    ]);
    f["extensions"] = json!({"example:node-data":{"pattern":{
        "mapping":{"members":["a","b"],"rest":false}
    }}});
}

fn storage(f: &mut Value) {
    bindings(f);
    f["accesses"] = json!([
        {"node":"borrow","symbol":"in","mode":"write"},
        {"node":"slot","symbol":"out","mode":"write"},
        {"node":"read","symbol":"in","mode":"read"},
        {"node":"write","symbol":"out","mode":"read_write"},
        {"node":"result","symbol":"out","mode":"read"}
    ]);
    f["places"] = json!([{"id":"direct","mode":"value","access":"write","escapes":false,
        "type":"scalar","node":"write","root":{"symbol":"out"},"path":[]}]);
}

fn fixture(input: u32) -> Value {
    let mut doc = document(Record, 0);
    let unit = &mut doc["unit"];
    unit["types"].as_array_mut().unwrap().push(json!({
        "id":"shared","spelling":"ref","kind":"reference","mode":"shared","target":"scalar"
    }));
    let f = &mut unit["functions"][1];
    f["nodes"] = json!(nodes(input));
    storage(f);
    let path = [
        "start",
        "left",
        "right",
        "init",
        "decl",
        "borrow",
        "slot",
        "pattern",
        "read",
        "load",
        "write",
        "update",
        "store",
        "result",
        "top.block",
        "end",
    ];
    let edges: Vec<_> = path.windows(2).enumerate().map(|(n,pair)|
        json!({"id":format!("e{n}"),"source":pair[0],"target":pair[1],"kind":"normal"})
    ).collect();
    f["cfg"] = json!({"entry":"start","exits":[{"id":"end","kind":"normal"}],"edges":edges});
    doc
}

#[test]
fn a_load_uses_the_original_disjoint_field_and_checked_arithmetic() {
    check(fixture(3), true, Some(5));
    check(fixture(4), true, Some(6));
    check(fixture(3), false, None);
    check(fixture(126), true, None);
    let mut doc = fixture(4);
    let f = &mut doc["unit"]["functions"][1];
    f["nodes"][9]["operator"] = json!("sub");
    f["cfg"]["edges"].as_array_mut().unwrap().reverse();
    check(doc.clone(), true, Some(-2));
    doc["unit"]["functions"][1]["extensions"]["example:node-data"]["pattern"]["mapping"]["members"] =
        json!(["b", "a"]);
    check(doc, true, Some(2));
}

#[test]
fn a_load_requires_known_field_and_binding_origins() {
    for (path, bad) in [
        ("/nodes/3/binding_mode", json!("exclusive")),
        ("/nodes/4/binding_mode", json!("shared")),
        ("/nodes/5/members", json!(["b", "b"])),
        ("/nodes/5/kind", json!("identifier")),
        ("/nodes/6/kind", json!("call")),
        ("/nodes/11/operator", json!("example:other")),
        ("/nodes/12/type", json!("scalar")),
        ("/refs/0/target/id", json!("other")),
        ("/refs/1/status", json!("dependent")),
        ("/symbols/1/scope", json!("outer")),
        ("/refs/1/target/id", json!("out")),
        ("/refs/3/target/id", json!("in")),
        ("/symbols/1/mutable", json!(true)),
        (
            "/extensions/example:node-data/pattern/mapping/members",
            json!(["a", "a"]),
        ),
        (
            "/extensions/example:node-data/pattern/mapping/rest",
            json!(true),
        ),
        ("/extensions", Value::Null),
    ] {
        reject(path, bad);
    }
}

#[test]
fn a_load_requires_a_plain_shared_reference_and_disjoint_storage() {
    let mut stale = fixture(3);
    stale["unit"]["functions"][1]["extensions"]["example:node-data"]["update"] =
        json!({"transfers":[]});
    check(stale, true, None);
    let mut adjusted = fixture(3);
    adjusted["unit"]["functions"][1]["nodes"][12]["adjustments"] =
        json!([{"kind":"auto_deref","target":"scalar"}]);
    check(adjusted, true, None);
    for (key, bad) in [("mode", json!("exclusive")), ("target", json!("product"))] {
        let mut doc = fixture(3);
        doc["unit"]["types"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap()[key] = bad;
        check(doc, true, None);
    }
    for (key, bad) in [
        ("destructor", json!(true)),
        (
            "extensions",
            json!({"example:identity":{"shape":"overlay"}}),
        ),
    ] {
        let mut doc = fixture(3);
        doc["unit"]["definitions"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap()[key] = bad;
        check(doc, true, None);
    }
}

fn reject(path: &str, bad: Value) {
    let mut doc = fixture(3);
    *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = bad;
    check(doc, true, None);
}

#[test]
fn any_escaped_place_hidden_write_or_bypass_invalidates_the_snapshot() {
    for (path, bad) in [
        ("/accesses/0/symbol", json!("out")),
        ("/accesses/2/mode", json!("read_write")),
        ("/accesses/3/symbol", json!("in")),
        ("/accesses/3/mode", json!("write")),
        ("/places/0/escapes", json!(true)),
        ("/places/0/root/symbol", json!("in")),
        ("/places/0/path", json!([{"deref":true}])),
        ("/cfg/edges/7/target", json!("write")),
        ("/cfg/edges/9/kind", json!("true")),
        ("/cfg/edges/10/id", json!("e1")),
    ] {
        reject(path, bad);
    }
    let mut doc = fixture(3);
    let f = &mut doc["unit"]["functions"][1];
    let mut extra = f["places"][0].clone();
    extra["id"] = json!("unexpected");
    extra["node"] = json!("read");
    f["places"].as_array_mut().unwrap().push(extra);
    check(doc, true, None);
    let mut doc = fixture(3);
    let f = &mut doc["unit"]["functions"][1];
    f["refs"].as_array_mut().unwrap().push(json!({
        "node":"load","status":"resolved","target":{"kind":"definition","id":"method"},
        "dispatch":"overloaded"
    }));
    check(doc, true, None);
}

#[test]
fn only_an_inert_declaration_can_precede_the_local() {
    let mut doc = fixture(3);
    let f = &mut doc["unit"]["functions"][1];
    f["nodes"][0]["children"] = json!(["item", "decl", "store", "result"]);
    let item = node("item", "item_declaration", None, &[]);
    f["nodes"].as_array_mut().unwrap().push(item);
    check(doc.clone(), true, Some(5));
    doc["unit"]["functions"][1]["nodes"][14]["type"] = json!("scalar");
    check(doc, true, None);
}

#[test]
fn only_simple_operand_and_statement_shapes_support_a_shared_load() {
    for (path, bad) in [
        ("/nodes/0/children", json!(["decl", "result"])),
        ("/cfg/exits", json!([])),
        ("/accesses/2/node", json!("unrecorded")),
        ("/nodes/6/type", json!("shared")),
        ("/nodes/8/children", json!([])),
        ("/nodes/8/type", json!("type:unit")),
        ("/nodes/11/children", json!([])),
    ] {
        reject(path, bad);
    }
    let mut profile = roles(true);
    profile.ordered_patterns = false;
    evaluate(fixture(3), profile, None);
}

#[test]
fn a_nested_binding_cannot_certify_a_whole_disjoint_field() {
    let mut doc = fixture(3);
    let f = &mut doc["unit"]["functions"][1];
    let nodes = f["nodes"].as_array_mut().unwrap();
    nodes[3]["children"] = json!(["nested"]);
    nodes.push(node("nested", "pattern_wildcard", Some("shared"), &[]));
    let edges = f["cfg"]["edges"].as_array_mut().unwrap();
    let into = edges
        .iter_mut()
        .find(|edge| edge["target"] == "borrow")
        .unwrap();
    into["target"] = json!("nested");
    edges.push(json!({"id":"extra","source":"nested","target":"borrow","kind":"normal"}));
    check(doc, true, None);
}

#[test]
fn the_shared_load_proof_requires_exactly_two_symbols_even_without_dispatch() {
    use crate::cpg::bounds::scalars::expressions::Evaluator;
    use crate::cpg::bounds::scalars::test_support::with_facts;
    use crate::cpg::model::Document;

    let mut doc: Document = serde_json::from_value(fixture(3)).unwrap();
    let profile = roles(true);
    let possible = |doc: &Document, expected: bool| {
        with_facts(doc, "top", |facts| {
            let evaluator = Evaluator {
                facts,
                profile: &profile,
                locals: Default::default(),
                parameters: Default::default(),
            };
            let root = facts.body.root().unwrap();
            assert_eq!(
                evaluator.borrowed_field_result(root, 32).is_some(),
                expected
            );
        });
    };
    possible(&doc, true);
    let unit = doc.unit.as_mut().unwrap();
    unit.functions.as_mut().unwrap()[1].symbols.pop().unwrap();
    possible(&doc, false);
}
