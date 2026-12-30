//! A function whose body the program or the compiler may replace by design says so in every record
//! that a reader can start from, and a call of it has neither a value nor a cost.

use super::values::value_report;
use super::{
    Value, bound_rows, captured_and_emitted, crossing_workspace, function, json, one_crate, parsed,
    route_bounds, routes_over,
};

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

/// Another `chosen`, linked in place of this one, can call `tick` from a loop.
const COSTS: &str = r#"
#![feature(linkage)]
use std::sync::atomic::{AtomicU32, Ordering};

static TICKS: AtomicU32 = AtomicU32::new(0);
pub fn tick() { TICKS.fetch_add(1, Ordering::Relaxed); }

#[linkage = "weak"]
pub fn chosen() -> u8 { 7 }
pub fn fixed() -> u8 { 7 }
pub fn calls_chosen() -> u8 { chosen() }
pub fn calls_fixed() -> u8 { fixed() }
pub fn calls_through() -> u8 { calls_chosen() }

#[linkage = "weak"]
pub fn weak_step(x: u32) -> u32 { x + 1 }
pub fn plain_step(x: u32) -> u32 { x + 1 }
pub fn mapped_weak(n: u32) -> u32 { (0..n).map(weak_step).sum() }
pub fn mapped_plain(n: u32) -> u32 { (0..n).map(plain_step).sum() }
"#;

/// The names of the callees whose own cost is part of a complete result.
fn summarized(row: &Value) -> Vec<&str> {
    let callees = row["composed"]["Proven"]["resolved_callees"].as_array();
    let callees = callees.unwrap_or_else(|| panic!("{row}"));
    let paths = callees.iter().map(|callee| callee.as_str().unwrap());
    paths
        .map(|path| path.rsplit("::").next().unwrap())
        .collect()
}

/// `callee` is the one whose cost isn't known in this result, and nothing is taken from its body.
fn left_open(row: &Value, callee: &str) {
    let composed = &row["composed"]["Partial"];
    let factors = composed["opaque_factors"].as_array();
    let factors = factors.unwrap_or_else(|| panic!("{row}"));
    let kinds: Vec<_> = factors.iter().map(|it| it["kind"].as_str()).collect();
    assert_eq!(kinds, [Some("Call"), Some("Invocations")], "{composed}");
    for factor in factors {
        let reason = factor["reason"].as_str().unwrap();
        assert!(reason.starts_with("Another body may run in place of "));
        assert!(reason.ends_with(callee), "{reason}");
    }
    let resolved = composed["resolved_callees"].to_string();
    assert!(!resolved.contains(callee), "{resolved}");
}

#[test]
fn a_call_of_a_replaceable_function_has_no_complete_cost() {
    let dir = one_crate(COSTS);
    let (route, documents) = routes_over(dir.path(), &["--complexity"]);
    let rows = route_bounds(&route);
    assert_eq!(rows, bound_rows(&documents["runtime_bounds"]));
    for name in ["calls_chosen", "calls_through"] {
        left_open(&rows[name], "::chosen");
    }
    left_open(&rows["mapped_weak"], "::weak_step");
    assert_eq!(summarized(&rows["calls_fixed"]), ["fixed"]);
    assert_eq!(summarized(&rows["mapped_plain"]), ["plain_step"]);
    // Each body's own cost is still known.
    for name in ["chosen", "weak_step"] {
        assert!(summarized(&rows[name]).is_empty(), "{name}");
    }
}

/// The modifier is only in the unit that has the body.
#[test]
fn a_replaceable_function_of_another_unit_has_no_complete_cost_either() {
    let dir = crossing_workspace();
    let library = dir.path().join("io/src/lib.rs");
    let text = std::fs::read_to_string(&library).unwrap();
    let marked = text.replace("pub fn spin", "#[linkage = \"weak\"]\npub fn spin");
    assert_ne!(marked, text);
    std::fs::write(&library, format!("#![feature(linkage)]\n{marked}")).unwrap();

    let (route, documents) = routes_over(dir.path(), &["--complexity"]);
    let rows = route_bounds(&route);
    assert_eq!(rows, bound_rows(&documents["runtime_bounds"]));
    left_open(&rows["twice"], "::spin");
}

const STEPS: &str = r#"
#![feature(linkage)]
#[linkage = "weak"]
pub fn marked(x: u32) -> u32 { x + 3 }
pub fn fixed(x: u32) -> u32 { x + 4 }
"#;

const STAGES: &str = r#"
pub fn calls_marked(n: u32) -> u32 { io::marked(n) }
pub fn calls_fixed(n: u32) -> u32 { io::fixed(n) }
pub fn maps_marked(n: u32) -> u32 { (0..n).map(io::marked).sum() }
pub fn maps_fixed(n: u32) -> u32 { (0..n).map(io::fixed).sum() }
"#;

#[test]
fn an_iterator_over_a_function_of_another_unit_has_a_complete_cost_if_its_body_is_fixed() {
    let dir = crossing_workspace();
    for (name, source) in [("io", STEPS), ("caller", STAGES)] {
        std::fs::write(dir.path().join(name).join("src/lib.rs"), source).unwrap();
    }
    let (route, documents) = routes_over(dir.path(), &["--complexity"]);
    let rows = route_bounds(&route);
    assert_eq!(rows, bound_rows(&documents["runtime_bounds"]));

    for name in ["calls_marked", "maps_marked"] {
        left_open(&rows[name], "/io::marked");
    }
    for name in ["calls_fixed", "maps_fixed"] {
        assert_eq!(summarized(&rows[name]), ["fixed"], "{name}");
        let callee = &rows[name]["composed"]["Proven"]["resolved_callees"][0];
        assert!(callee.as_str().unwrap().ends_with("/io::fixed"), "{callee}");
    }
    // The stage runs once for each item. What that costs is known only for the fixed body.
    let items = json!({"Input": "n"});
    let fixed = &rows["maps_fixed"]["composed"]["Proven"];
    assert_eq!(fixed["loop_body_entries"], items);
    assert_eq!(fixed["workspace_invocations"], items);
    let entries = &rows["maps_marked"]["composed"]["Partial"]["loop_body_entries"];
    let another = json!({"Opaque": {"kind": "Call", "site": "io::marked"}});
    let inside = json!({"Mul": [items, another]});
    assert_eq!(*entries, json!({"Add": [items, inside]}));
}
