//! Parameter observations belong on a real node and account for the whole signature.

use super::{Value, captured_and_emitted, function, json, one_crate, parsed};

const CASES: &str = r#"
#![allow(unused)]
pub struct S { pub a: u8, pub b: u8 }
pub struct Pair(pub u8,pub u8);
pub fn mixed((a,b):(u8,u8), n:u8) -> u8 { a+b+n }
pub fn reverse(S{b:x,a:y}:S) -> u8 { x+y }
pub fn pair(Pair(_,b):Pair) -> u8 { b }
pub fn rest((a,..,b):(u8,u8,u8)) -> u8 { a+b }
pub fn nested(w @ (a,(_,b)):(u8,(u8,u8))) -> u8 { w.0+a+b }
pub fn skip(_:u8, (_,b):(u8,u8)) -> u8 { b }
pub fn simple(a:u8) {}
pub fn ignored((_,_):(u8,u8), n:u8) {}
pub fn borrowed((a,b):&(u8,u8)) {}
pub fn partial((a,b):(u8,u8), &(c,d):&(u8,u8)) {}
pub fn by_ref((a,ref b):(u8,u8)) {}
pub fn array([a,b]:[u8;2]) {}
pub fn either((Ok(a)|Err(a)):Result<u8,u8>) {}
pub fn binding(a @ b:u8) {}
macro_rules! make { () => { pub fn expanded((a,b):(u8,u8)) {} } }
make!();
"#;

pub(super) fn check_parts(body: &Value, paths: Value) {
    let root = body["root"].as_str().unwrap();
    let observed = &body["extensions"]["rust:node-observations"][root]["parameter_parts"];
    let params = body["signature"]["parameters"].as_array().unwrap();
    assert_eq!(params.len(), paths.as_array().unwrap().len());
    assert_eq!(params.len(), observed.as_object().unwrap().len());
    for (i, p) in params.iter().enumerate() {
        let bindings = p["bindings"].as_array().unwrap();
        assert_eq!(bindings.len(), paths[i].as_array().unwrap().len());
        let expected: Vec<_> = bindings
            .iter()
            .enumerate()
            .map(|(j, s)| json!({"symbol":s,"path":paths[i][j]}))
            .collect();
        assert_eq!(observed[p["pattern"].as_str().unwrap()], json!(expected));
    }
}

#[test]
fn parameter_parts_include_simple_names_and_stop_at_unsupported_patterns() {
    let deep = |s: &str| format!("{}{}{}", "(".repeat(33), s, ",)".repeat(33));
    let source = format!("{CASES}\npub fn deep({}:{}) {{}}", deep("x"), deep("u8"));
    let dir = one_crate(&source);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for docs in [parsed(&captured), parsed(&emitted)] {
        check_parts(function(&docs, "mixed"), json!([[[0], [1]], [[]]]));
        check_parts(function(&docs, "reverse"), json!([[[1], [0]]]));
        check_parts(function(&docs, "pair"), json!([[[1]]]));
        check_parts(function(&docs, "rest"), json!([[[0], [2]]]));
        check_parts(function(&docs, "nested"), json!([[[], [0], [1, 1]]]));
        check_parts(function(&docs, "skip"), json!([[], [[1]]]));
        for name in [
            "simple", "ignored", "borrowed", "partial", "by_ref", "array", "either", "binding",
            "expanded", "deep",
        ] {
            let body = function(&docs, name);
            let observations = &body["extensions"]["rust:node-observations"];
            assert!(
                !observations.to_string().contains("parameter_parts"),
                "{name} {observations}"
            );
        }
    }
}
