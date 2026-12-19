//! The compiler records the queried type's target layout on each direct call.

use super::{Value, captured_and_emitted, function, json, one_crate, parsed};

const QUERIES: &str = r#"
use core::mem::size_of as bytes;
enum Void {}
#[repr(align(16))]
struct Aligned;
pub fn empty() -> usize { bytes::<Void>() }
pub fn pair() -> usize { bytes::<(u8, Void)>() }
pub fn alignment() -> usize { core::mem::align_of::<Aligned>() }
pub fn generic<T>() -> usize { bytes::<T>() }
pub fn array<const N: usize>() -> usize { bytes::<[u16; N]>() }
pub fn dynamic(slice: &[u8]) -> usize { core::mem::size_of_val(slice) }
pub fn unit_value() -> usize { let v = (); core::mem::size_of_val(&v) }
pub fn product_value() -> usize { let v = (1u8, 2u8, 3u8); core::mem::size_of_val(&v) }
pub fn generic_value<T>(v: (T, T)) -> usize { core::mem::size_of_val(&v) }
pub fn expression() -> usize { core::mem::size_of_val(&(1u8, 2u8)) }
pub fn scalar_value() -> usize { let n = 1u8; core::mem::size_of_val(&n) }
fn size_of_val<T>(_: &T) -> usize { 11 }
pub fn shadowed_value() -> usize { let v = (); size_of_val(&v) }
fn size_of<T>() -> usize { 7 }
pub fn shadowed() -> usize { size_of::<u8>() }
"#;

#[test]
fn only_concrete_standard_queries_record_target_layouts() {
    let dir = one_crate(QUERIES);
    let (_, captured, emitted) = captured_and_emitted(dir.path());

    for documents in [parsed(&captured), parsed(&emitted)] {
        for (name, size, alignment) in [
            ("empty", 0, 1),
            ("pair", 1, 1),
            ("alignment", 0, 16),
            ("unit_value", 0, 1),
            ("product_value", 3, 1),
        ] {
            let body = function(&documents, name);
            let call = body["refs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["dispatch"] == "static")
                .unwrap();
            let layouts = body["extensions"]["rust:node-observations"]
                .as_object()
                .unwrap();
            assert_eq!(layouts.len(), 1);
            assert_eq!(
                layouts[call["node"].as_str().unwrap()]["type_layout"],
                json!({"type":call["instance_arguments"][0], "size":size, "alignment":alignment}),
                "{name}"
            );
        }
        for name in [
            "generic",
            "array",
            "dynamic",
            "shadowed",
            "generic_value",
            "expression",
            "scalar_value",
            "shadowed_value",
        ] {
            let body = function(&documents, name);
            assert!(
                body["extensions"].get("rust:node-observations").is_none(),
                "{name}"
            );
        }
    }
}

const CALLBACKS: &str = r#"
use core::mem::size_of as bytes;
pub fn shared() -> usize { bytes::<&dyn Send>() }
pub fn exclusive() -> usize { core::mem::align_of::<&mut dyn Send>() }
pub fn pointer() -> usize { bytes::<*const dyn Send>() }
pub fn mutable() -> usize { core::mem::align_of::<*mut dyn Send>() }
pub fn callable() -> usize { bytes::<fn()>() }
fn size_of<T>() -> usize { 7 }
pub fn shadow() -> usize { size_of::<&dyn Send>() }
pub fn apply(x: Option<u8>, f: fn(u8) -> u8) -> Option<u8> { x.map(f) }
"#;

fn one_call(body: &Value) -> &Value {
    let mut calls = body["refs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["dispatch"].is_string());
    let call = calls.next().unwrap();
    assert!(calls.next().is_none());
    call
}

#[test]
fn a_type_in_a_layout_query_is_never_a_runtime_callback() {
    let dir = one_crate(CALLBACKS);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        for name in ["shared", "exclusive", "pointer", "mutable", "callable"] {
            let body = function(&documents, name);
            let call = one_call(body);
            assert_eq!(call["calls_back"]["value"], false, "{name}");
            assert!(call["calls_back"].get("runs").is_none());
            let id = call["node"].as_str().unwrap();
            let layout = &body["extensions"]["rust:node-observations"][id]["type_layout"];
            assert!(layout["type"].is_string());
            assert_eq!(layout["type"], call["instance_arguments"][0]);
        }
        let apply = one_call(function(&documents, "apply"));
        assert_eq!(apply["calls_back"]["value"], true);
        let shadow = one_call(function(&documents, "shadow"));
        assert!(shadow.get("calls_back").is_none());
    }
}
