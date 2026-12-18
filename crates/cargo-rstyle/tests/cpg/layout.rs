//! The compiler records the queried type's target layout on each direct call.

use super::{captured_and_emitted, function, json, one_crate, parsed};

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
fn size_of<T>() -> usize { 7 }
pub fn shadowed() -> usize { size_of::<u8>() }
"#;

#[test]
fn only_concrete_standard_queries_record_target_layouts() {
    let dir = one_crate(QUERIES);
    let (_, captured, emitted) = captured_and_emitted(dir.path());

    for documents in [parsed(&captured), parsed(&emitted)] {
        for (name, size, alignment) in [("empty", 0, 1), ("pair", 1, 1), ("alignment", 0, 16)] {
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
        for name in ["generic", "array", "dynamic", "shadowed"] {
            let body = function(&documents, name);
            assert!(
                body["extensions"].get("rust:node-observations").is_none(),
                "{name}"
            );
        }
    }
}
