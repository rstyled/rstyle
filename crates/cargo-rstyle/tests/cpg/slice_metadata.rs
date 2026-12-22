//! Only the standard inherent method on a const raw slice pointer reads
//! metadata under this operation key.

use super::{Value, captured_and_emitted, function, one_crate, parsed};

const CASES: &str = r#"
pub const fn metadata() -> usize { (&[1u8; 7] as *const [u8] as *const [u32]).len() }
pub fn address(p: *const u32) -> usize { p.addr() }
pub fn mutable(p: *mut [u32]) -> usize { p.len() }
pub fn ordinary(s: &[u32]) -> usize { s.len() }
pub fn different(p: *const [u32]) -> bool { p.is_empty() }
pub struct Local;
impl Local { pub fn len(self) -> usize { 42 } }
pub fn local() -> usize { Local.len() }
pub trait Other { fn len(self) -> usize; }
impl Other for *const [u32] { fn len(self) -> usize { 17 } }
pub fn via_trait(p: *const [u32]) -> usize { Other::len(p) }
"#;

fn callee<'a>(documents: &'a [Value], caller: &str) -> &'a Value {
    let body = function(documents, caller);
    let reference = body["refs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|reference| reference["dispatch"].is_string())
        .unwrap();
    let id = &reference["target"]["id"];
    documents
        .iter()
        .flat_map(|doc| doc["unit"]["definitions"].as_array().unwrap())
        .find(|definition| &definition["id"] == id)
        .unwrap()
}

#[test]
fn only_the_standard_const_slice_pointer_length_gets_the_metadata_key() {
    let dir = one_crate(CASES);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for docs in [parsed(&captured), parsed(&emitted)] {
        let expected = "rust:const_slice_ptr.len";
        let definition = callee(&docs, "metadata");
        assert_eq!(definition["standard"], true);
        assert_eq!(definition["operation"], expected);
        assert_eq!(callee(&docs, "ordinary")["operation"], "rust:slice.len");
        assert_eq!(callee(&docs, "address")["standard"], true);
        for other in ["address", "mutable", "different", "local", "via_trait"] {
            assert_ne!(callee(&docs, other)["operation"], expected, "{other}");
        }
    }
}
