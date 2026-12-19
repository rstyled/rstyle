//! Empty inline declarations expose discarded register outputs, never
//! instruction semantics. These library functions are captured but not called.

use super::{Value, captured_and_emitted, function, json, one_crate, parsed};

const SITES: &str = r#"
use core::arch::asm;
pub fn empty() { unsafe { asm!(""); } }
pub fn text() { unsafe { asm!(" "); } }
pub fn joined() { unsafe { asm!("", ""); } }
pub fn flagged() { unsafe { asm!("", options(nostack)); } }

#[cfg(target_arch = "aarch64")]
pub fn ordered() {
    unsafe {
        asm!("", clobber_abi("C"));
        asm!("", out("w0") _, lateout("x20") _);
        asm!("");
        asm!("", out("x0") _, clobber_abi("C"));
    }
}
#[cfg(target_arch = "aarch64")]
pub fn excluded() {
    unsafe {
        asm!("", in("x0") 1u64, clobber_abi("C"));
        asm!("", out("v0") _);
        let _stored: u64;
        asm!("", out("x0") _stored);
    }
}

#[cfg(target_arch = "x86_64")]
pub fn conventions() {
    unsafe {
        asm!("", clobber_abi("win64"));
        asm!("", clobber_abi("sysv64"));
        asm!("", clobber_abi("win64"), clobber_abi("sysv64"));
        asm!("", out("rax") _, clobber_abi("win64"));
    }
}
"#;

fn observations(body: &Value) -> Vec<Value> {
    let table = &body["extensions"]["rust:node-observations"];
    let mut sites = body["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|node| node["reason"] == "Inline assembly is not modeled")
        .collect::<Vec<_>>();
    sites.sort_by_key(|site| site["span"]["start"].as_u64());
    sites
        .into_iter()
        .map(|site| {
            assert_eq!(site["kind"], "unsupported");
            assert_eq!(site["children"], json!([]));
            table[site["id"].as_str().unwrap()]["resource_writes"].clone()
        })
        .collect()
}

#[cfg(target_arch = "aarch64")]
fn check_target(documents: &[Value]) {
    let rows = observations(function(documents, "ordered"));
    assert_eq!(rows.len(), 4);
    let first = rows[0]["implicit"].as_array().unwrap();
    assert!(first.contains(&json!("x0")));
    assert!(!first.contains(&json!("x20")));
    assert_eq!(rows[0]["explicit"], json!([]));
    assert_eq!(rows[1], json!({"implicit": [], "explicit": ["x0", "x20"]}));
    assert_eq!(rows[2], json!({"implicit": [], "explicit": []}));
    let late: Vec<_> = first.iter().filter(|v| v.as_str() != Some("x0")).collect();
    assert_eq!(rows[3], json!({"implicit": late, "explicit": ["x0"]}));
    assert_eq!(
        observations(function(documents, "excluded")),
        vec![Value::Null; 3]
    );
}

#[cfg(target_arch = "x86_64")]
fn check_target(documents: &[Value]) {
    let rows = observations(function(documents, "conventions"));
    assert_eq!(rows.len(), 4);
    let win = rows[0]["implicit"].as_array().unwrap();
    let sysv = rows[1]["implicit"].as_array().unwrap();
    assert_eq!((win.len(), sysv.len()), (71, 73));
    assert!(win.contains(&json!("zmm16")));
    assert!(!win.contains(&json!("di")));
    assert!(sysv.contains(&json!("di")));
    assert_eq!(rows[1], rows[2]);
    assert!(rows[3].is_null());
}

#[test]
fn resource_writes_only_cover_complete_discarded_output_lists() {
    let dir = one_crate(SITES);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        assert_eq!(
            observations(function(&documents, "empty")),
            vec![json!({"implicit": [], "explicit": []})]
        );
        for name in ["text", "joined", "flagged"] {
            assert_eq!(observations(function(&documents, name)), vec![Value::Null]);
        }
        check_target(&documents);
    }
}
