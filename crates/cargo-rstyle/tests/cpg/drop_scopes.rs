//! The lexical scope tree is a compiler observation on the graph root.
use super::{Value, captured_and_emitted, function, one_crate, parsed};

const CASES: &str = r#"
pub struct Marker;
impl Drop for Marker { fn drop(&mut self) {} }
pub fn local(_arg: Marker) {
    let _outer = Marker;
    { let _inner = Marker; }
}
pub fn temporary() { Marker; }
pub fn nested() { let _f = || { let _x = Marker; }; }
pub fn inlined(_m: Marker) { let _k = const { 1u8 }; }
pub fn ordinary(_n: u8) { let _y = _n; }
pub fn library(_s: String) {}
"#;

fn observation(body: &Value) -> &Value {
    let root = body["root"].as_str().unwrap();
    &body["extensions"]["rust:node-observations"][root]["drop_scopes"]
}

fn binding<'a>(body: &'a Value, name: &str) -> &'a Value {
    let record = observation(body);
    let id = body["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == name)
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let index = record["bindings"][id].as_u64().unwrap() as usize;
    &record["scopes"][index]
}

fn assert_bindings(body: &Value) {
    let argument = binding(body, "_arg");
    let outer = binding(body, "_outer");
    let inner = binding(body, "_inner");
    assert_eq!(argument["role"], "arguments");
    assert_eq!(argument["hir"], observation(body)["root"]);
    for local in [inner, outer] {
        assert_eq!(local["role"], "remainder");
        assert_eq!(local["first_statement"], 0);
        assert_eq!(local["syntax"], "block");
        assert!(local["node"].is_string());
    }
    assert_ne!(inner["node"], outer["node"]);
    assert_eq!(outer["node"], body["root"]);
}

fn assert_nested(body: &Value) {
    let record = observation(body);
    let scopes = record["scopes"].as_array().unwrap();
    let calls: Vec<_> = scopes.iter().filter(|s| s["role"] == "call_site").collect();
    assert_eq!(calls.len(), 2);
    let root = calls.iter().find(|s| s["parent"].is_null()).unwrap();
    assert_eq!(root["hir"], record["root"]);
    let nested = calls.iter().find(|s| s["parent"].is_number()).unwrap();
    assert_ne!(nested["hir"], root["hir"]);
    let args = scopes
        .iter()
        .find(|s| s["hir"] == nested["hir"] && s["role"] == "arguments")
        .unwrap();
    let parent = args["parent"].as_u64().unwrap() as usize;
    assert_eq!(scopes[parent], **nested);
}

fn assert_anchors(body: &Value) {
    let nodes = body["nodes"].as_array().unwrap();
    let scopes = observation(body)["scopes"].as_array().unwrap();
    assert!(nodes.iter().any(|n| n["modifiers"][0] == "const"));
    for row in scopes {
        let anchor = &row["node"];
        assert!(anchor.is_null() || nodes.iter().any(|n| n["id"] == *anchor));
    }
}

#[test]
fn drop_scopes_preserve_arguments_bindings_and_closures() {
    let dir = one_crate(CASES);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        assert_bindings(function(&documents, "local"));
        assert_nested(function(&documents, "nested"));
        assert_anchors(function(&documents, "inlined"));
        let temporary = observation(function(&documents, "temporary"));
        assert!(temporary["scopes"].is_array());
        assert!(temporary["bindings"].as_object().unwrap().is_empty());
        for name in ["ordinary", "library"] {
            assert!(observation(function(&documents, name)).is_null());
        }
    }
}
