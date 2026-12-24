//! A function whose body the program or the compiler may replace by design says so in every record
//! that a reader can start from, and a call of it has no value.

use super::values::value_report;
use super::{Value, captured_and_emitted, function, json, one_crate, parsed};

const CASES: &str = r#"
#![feature(extern_item_impls, intrinsics, linkage, rustc_attrs)]
#![allow(incomplete_features, internal_features)]

#[linkage = "weak"]
pub fn weak() -> u8 { 3 + 4 }
#[rustc_std_internal_symbol]
pub fn runtime() -> u8 { 3 + 4 }
macro_rules! runtime_symbol {
    ($name:ident) => {
        #[rustc_std_internal_symbol]
        pub fn $name() -> u8 { 3 + 4 }
    };
}
runtime_symbol!(written);
#[rustc_intrinsic]
pub const fn ub_checks() -> bool { false }
#[export_name = "llvm.bswap.i32"]
pub fn swapped(_: u32) -> u32 { 3 + 4 }
#[eii(chosen)]
pub fn chosen() -> u8 { 3 + 4 }
#[eii(wanted)]
pub fn wanted() -> u8;
#[wanted]
pub fn given() -> u8 { 3 + 4 }

#[link_section = ".text.placed"]
pub fn placed() -> u8 { 3 + 4 }
#[no_mangle]
pub fn named() -> u8 { 3 + 4 }
#[export_name = "another_name"]
pub fn exported() -> u8 { 3 + 4 }
pub fn plain() -> u8 { 3 + 4 }

pub struct Owner;
impl Owner {
    #[linkage = "external"]
    pub fn method() -> u8 { 3 + 4 }
    #[export_name = "llvm.bswap.i16"]
    pub fn associated(_: u16) -> u16 { 3 + 4 }
}

pub fn calls_weak() -> u8 { weak() }
pub fn calls_runtime() -> u8 { runtime() }
pub fn calls_written() -> u8 { written() }
pub fn calls_ub_checks() -> bool { ub_checks() }
pub fn calls_swapped() -> u32 { swapped(1) }
pub fn calls_given() -> u8 { given() }
pub fn calls_placed() -> u8 { placed() }
pub fn calls_named() -> u8 { named() }
pub fn calls_exported() -> u8 { exported() }
pub fn calls_plain() -> u8 { plain() }
pub fn calls_method() -> u8 { Owner::method() }
pub fn calls_associated() -> u16 { Owner::associated(1) }
"#;

/// The compiler writes functions with `#[rustc_std_internal_symbol]` for both of the allocator's
/// attributes.
const HANDLERS: &str = r#"
#![feature(alloc_error_handler)]
#![no_std]
use core::alloc::{GlobalAlloc, Layout};

pub struct Refuses;
unsafe impl GlobalAlloc for Refuses {
    unsafe fn alloc(&self, _: Layout) -> *mut u8 { core::ptr::null_mut() }
    unsafe fn dealloc(&self, _: *mut u8, _: Layout) {}
}
#[global_allocator]
static REFUSES: Refuses = Refuses;
#[alloc_error_handler]
fn refused(_: Layout) -> ! { loop {} }
#[panic_handler]
fn stopped(_: &core::panic::PanicInfo) -> ! { loop {} }
"#;

/// The modifiers of a function's definition, of its callable record and of its body's signature.
fn modifiers(documents: &[Value], name: &str) -> Value {
    let body = function(documents, name);
    let definition = documents
        .iter()
        .flat_map(|document| document["unit"]["definitions"].as_array().unwrap())
        .find(|definition| definition["id"] == body["definition"])
        .unwrap();
    json!([
        definition["modifiers"],
        definition["callable"]["modifiers"],
        body["signature"]["modifiers"],
    ])
}

/// Every value that the core knows in a function.
fn known(report: &Value, name: &str) -> Vec<Value> {
    let rows = report["functions"].as_array().unwrap();
    let row = rows.iter().find(|row| row["name"] == name).unwrap();
    let values = row["known"].as_object().unwrap().values();
    values.map(|known| known["value"].clone()).collect()
}

#[test]
fn a_call_of_a_replaceable_function_has_no_value() {
    let dir = one_crate(CASES);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for paths in [captured, emitted] {
        let documents = parsed(&paths);
        let report = serde_json::from_str(&value_report(&paths, "json")).unwrap();
        for (name, body) in [
            ("weak", json!("7")),
            ("Owner::method", json!("7")),
            ("runtime", json!("7")),
            ("written", json!("7")),
            ("_::chosen", json!("7")),
            ("given", json!("7")),
            ("ub_checks", json!(false)),
            ("swapped", json!("7")),
            ("Owner::associated", json!("7")),
        ] {
            let marks = modifiers(&documents, name);
            for marks in marks.as_array().unwrap() {
                let marks = marks.as_array().unwrap();
                assert!(marks.contains(&json!("rust:replaceable")), "{name}");
            }
            assert_eq!(known(&report, name), [body], "{name}: its own body");
            // A call of `chosen` would name the declaration that `#[eii]` writes. That has no body, and
            // the report of a program with such a call is incomplete.
            if name != "_::chosen" {
                let call = format!("calls_{}", name.rsplit("::").next().unwrap());
                assert!(known(&report, &call).is_empty(), "{name}");
            }
        }
        for name in ["placed", "named", "exported", "plain"] {
            assert_eq!(modifiers(&documents, name), json!([[], [], []]), "{name}");
            assert_eq!(known(&report, &format!("calls_{name}")), ["7"], "{name}");
        }
    }
}

#[test]
fn a_handler_and_what_the_compiler_writes_for_it_are_not_replaceable() {
    let dir = one_crate(HANDLERS);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for paths in [captured, emitted] {
        let documents = parsed(&paths);
        for name in [
            "_::__rust_alloc",
            "_::__rust_alloc_error_handler",
            "refused",
            "stopped",
        ] {
            let marks = modifiers(&documents, name).to_string();
            assert!(!marks.contains("rust:replaceable"), "{name}: {marks}");
        }
    }
}
