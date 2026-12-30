//! The lexical scope tree is a compiler observation on the graph root.
use super::{Value, captured_and_emitted, function, one_crate, parsed};

const CASES: &str = r#"
pub struct Marker;
impl Drop for Marker { fn drop(&mut self) {} }
pub fn local(_arg: Marker) {
    let _outer = Marker;
    { let _inner = Marker; }
}
pub fn choose(_m: Marker, flag: bool) -> u8 {
    if flag { 0 } else { match flag { x if x => 1, _ => 2 } }
}
pub fn temporary() { Marker; }
pub fn nested() { let _f = || { let _x = Marker; }; }
pub fn visible(_owner: Marker, input: Option<u8>) {
    let Some(_) = input else { return; };
}
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
pub fn labelled(_owner: Marker, input: Option<u8>) {
    unsafe {
        core::arch::asm!("/* {} */", label {
            let Some(_) = input else { return; };
        });
    }
}
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
pub fn opaque_label(_owner: Marker, input: Option<u8>) {
    unsafe {
        core::arch::asm!("/* {} */", label {
            let Some(_) = input else { return; };
        });
        core::arch::asm!("/* {} */", out(reg) _);
    }
}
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
fn condition_scopes_follow_the_source_edition_and_keep_the_arm_guard() {
    for (edition, expected, excluded) in [
        ("2021", "if_then", "if_then_rescope"),
        ("2024", "if_then_rescope", "if_then"),
    ] {
        let dir = one_crate(CASES);
        let manifest = dir.path().join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(manifest, text.replace("2021", edition)).unwrap();
        let (_, captured, emitted) = captured_and_emitted(dir.path());
        for documents in [parsed(&captured), parsed(&emitted)] {
            let choice = observation(function(&documents, "choose"));
            let scopes = choice["scopes"].as_array().unwrap();
            assert_eq!(scopes.iter().filter(|s| s["role"] == expected).count(), 1);
            assert!(!scopes.iter().any(|s| s["role"] == excluded));
            let guard = scopes.iter().find(|s| s["role"] == "match_guard").unwrap();
            assert_eq!(guard["syntax"], "arm");
            assert!(guard["parent"].is_number());
        }
    }
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn check_label_scopes(documents: &[Value]) {
    let missing = |body: &Value| {
        observation(body)["scopes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["role"] == "node" && s["syntax"] == "block" && s["node"].is_null())
            .count()
    };
    assert_eq!(missing(function(documents, "visible")), 0);
    // The later output makes the entire owner ineligible. Neither the
    // hidden label nor its let-else may borrow an assembly node as an anchor.
    let opaque = function(documents, "opaque_label");
    assert_eq!(missing(opaque), 2);
    let sites: Vec<_> = opaque["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|node| node["reason"] == "Inline assembly is not modeled")
        .collect();
    assert_eq!(sites.len(), 2);
    assert!(
        sites
            .iter()
            .all(|site| site["children"].as_array().unwrap().is_empty())
    );
    let body = function(documents, "labelled");
    let nodes = body["nodes"].as_array().unwrap();
    let site = nodes
        .iter()
        .find(|node| node["reason"] == "Inline assembly is not modeled")
        .unwrap();
    let [label] = site["children"].as_array().unwrap().as_slice() else {
        panic!("expected a single label block");
    };
    let get = |id: &Value| nodes.iter().find(|n| n["id"] == *id).unwrap();
    let declaration = get(&get(label)["children"][0]);
    assert_eq!(declaration["kind"], "local_declaration");
    let otherwise = declaration["children"].as_array().unwrap().last().unwrap();
    assert_ne!(label, otherwise);
    let scopes = observation(body)["scopes"].as_array().unwrap();
    for id in [label, otherwise] {
        assert_eq!(get(id)["kind"], "block");
        let anchored = scopes
            .iter()
            .filter(|s| s["role"] == "node" && s["node"] == *id);
        assert_eq!(anchored.count(), 1);
    }
    assert_eq!(missing(body), 0);
}

#[test]
fn drop_scopes_preserve_arguments_bindings_and_closures() {
    let dir = one_crate(CASES);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
        check_label_scopes(&documents);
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
