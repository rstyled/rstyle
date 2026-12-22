//! Only the function pointer's own signature can justify a comparison key.
//! Such a key allows a comparison of types and never a read.

use super::values::value_report;
use super::{Value, captured_and_emitted, function, one_crate, parsed};

const TYPES: &str = r#"
#![feature(splat)]
pub fn plain(_p: *const fn(&'static ())) {}
pub fn quantified(_p: *const for<'a> fn(&'a ())) {}
pub fn implicit(_p: *const fn(&())) {}
pub fn splat_free(_p: *const fn(#[rustc_splat] &'static ())) {}
pub fn splat_bound(_p: *const for<'a> fn(#[rustc_splat] &'a ())) {}
pub fn mutable(_p: *mut fn(&'static ())) {}
pub fn exclusive(_p: *const fn(&'static mut ())) {}
pub fn different_input(_p: *const fn(&'static u8)) {}
pub fn no_input(_p: *const fn()) {}
pub fn two_inputs(_p: *const fn(&'static (), &'static ())) {}
pub fn by_value(_p: *const fn(())) {}
pub fn different_output(_p: *const fn(&'static ()) -> u8) {}
pub fn foreign(_p: *const extern "C" fn(&'static ())) {}
pub fn requires_unsafe(_p: *const unsafe fn(&'static ())) {}
"#;

fn parameter<'a>(documents: &'a [Value], name: &str) -> &'a Value {
    for document in documents {
        let unit = &document["unit"];
        let functions = unit["functions"].as_array().unwrap();
        if let Some(function) = functions.iter().find(|f| f["name"] == name) {
            let id = &function["signature"]["parameters"][0]["type"];
            return unit["types"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| &row["id"] == id)
                .unwrap();
        }
    }
    panic!("missing function {name}")
}

#[test]
fn pointer_keys_require_a_complete_ordinary_signature() {
    let dir = one_crate(TYPES);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for docs in [parsed(&captured), parsed(&emitted)] {
        let pointer = |name| parameter(&docs, name);
        let free = "rust:const_ptr_fn_shared_unit_free";
        let bound = "rust:const_ptr_fn_shared_unit_bound";
        assert_eq!(pointer("plain")["key"], free);
        assert_eq!(pointer("quantified")["key"], bound);
        assert_eq!(pointer("implicit")["key"], bound);
        for case in [
            "splat_free",
            "splat_bound",
            "mutable",
            "exclusive",
            "different_input",
            "no_input",
            "two_inputs",
            "by_value",
            "different_output",
            "foreign",
            "requires_unsafe",
        ] {
            let ty = pointer(case);
            assert_eq!(ty["kind"], "pointer", "{case}");
            assert!(ty.get("key").is_none(), "{case}: {ty}");
        }
    }
}

/// The compiler prints only the lifetimes a type uses, so both types share one
/// record. They have different binders, and the record then has no key.
#[test]
fn a_lifetime_missing_from_the_spelling_withholds_the_key() {
    let single = "pub fn single(_p: *const for<'a> fn(&'a ())) {}\n";
    let spare = "pub fn spare(_p: *const for<'a, 'b> fn(&'a ())) {}\n";
    for source in [
        spare.to_owned(),
        format!("{single}{spare}"),
        format!("{spare}{single}"),
    ] {
        let dir = one_crate(&source);
        let (_, captured, emitted) = captured_and_emitted(dir.path());
        for docs in [parsed(&captured), parsed(&emitted)] {
            let ty = parameter(&docs, "spare");
            assert_eq!(ty["kind"], "pointer");
            assert!(ty.get("key").is_none(), "{source}: {ty}");
            if source.contains("single") {
                assert_eq!(parameter(&docs, "single"), ty);
            }
        }
    }
}

const CALLS: &str = r#"
unsafe extern "C" fn fixed(_first: i32, mut tail: ...) {
    let _ = unsafe { tail.next_arg::<*const fn(&'static ())>() };
}
unsafe extern "C" fn every(_first: i32, mut tail: ...) {
    let _ = unsafe { tail.next_arg::<*const for<'a> fn(&'a ())>() };
}
pub unsafe fn fixed_as_fixed(p: *const fn(&'static ())) { unsafe { fixed(17i32, p) } }
pub unsafe fn every_as_every(p: *const fn(&())) { unsafe { every(17i32, p) } }
pub unsafe fn fixed_as_every(p: *const fn(&'static ())) { unsafe { every(17i32, p) } }
pub unsafe fn every_as_fixed(p: *const for<'b> fn(&'b ())) { unsafe { fixed(17i32, p) } }
pub unsafe fn of_the_caller<'a>(p: *const fn(&'a ())) { unsafe { fixed(17i32, p) } }
"#;

fn node(function: &Value, kind: &str) -> String {
    let nodes = function["nodes"].as_array().unwrap();
    let mut found = nodes.iter().filter(|n| n["kind"] == kind);
    let id = found.next_back().unwrap()["id"].as_str().unwrap();
    id.to_owned()
}

/// The pair names both occurrences, and the caller has no other new fact.
fn check_pair(documents: &[Value], row: &Value, (reader, outcome): (&str, &str)) -> String {
    let name = row["name"].as_str().unwrap();
    let (caller, callee) = (function(documents, name), function(documents, reader));
    let (call, operand) = (node(caller, "call"), node(caller, "identifier"));
    let request = node(callee, "call");
    let pair = &row["argument_type_pair"];
    for (field, value) in [
        ("caller", &caller["id"]),
        ("callee", &callee["definition"]),
        ("body", &callee["id"]),
        ("compatibility", &Value::from(outcome.to_ascii_lowercase())),
        ("call", &Value::from(call.as_str())),
        ("operand", &Value::from(operand.as_str())),
        ("request_site", &Value::from(request.as_str())),
    ] {
        assert_eq!(&pair[field], value, "{name}.{field}");
    }
    assert!(row.get("argument_reads").is_none());
    let body = callee["id"].as_str().unwrap();
    format!(
        "{name}  {call}  operand {operand} and request {body} {request}  type compatibility {outcome}"
    )
}

#[test]
fn a_reader_of_function_pointers_is_compared_without_claiming_a_read() {
    let dir = one_crate(CALLS);
    let manifest = dir.path().join("Cargo.toml");
    let source = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(manifest, source.replace("2021", "2024")).unwrap();
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for paths in [captured, emitted] {
        let docs = parsed(&paths);
        let report: Value = serde_json::from_str(&value_report(&paths, "json")).unwrap();
        let rows = report["functions"].as_array().unwrap();
        let compared = rows
            .iter()
            .filter(|r| r.get("argument_type_pair").is_some());
        let text = value_report(&paths, "text");
        let lines: Vec<_> = text
            .lines()
            .filter(|s| s.contains("type compatibility"))
            .collect();
        if docs[0]["unit"]["target"]["triple"] != "aarch64-unknown-linux-gnu" {
            assert_eq!((compared.count(), lines.len()), (0, 0));
            continue;
        }
        let expected = |row: &Value| match row["name"].as_str().unwrap() {
            "fixed_as_fixed" => ("fixed", "Compatible"),
            "every_as_every" => ("every", "Compatible"),
            "fixed_as_every" => ("every", "Incompatible"),
            "every_as_fixed" => ("fixed", "Incompatible"),
            other => panic!("unexpected comparison in {other}"),
        };
        let wanted: Vec<_> = compared
            .map(|row| check_pair(&docs, row, expected(row)))
            .collect();
        assert_eq!(wanted.len(), 4);
        assert_eq!(lines, wanted);
    }
}
