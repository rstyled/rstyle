//! Inline assembly dispatch is possible only after the operands have completed.
//! These library functions are compiled for their graphs and never called.

use super::{Value, captured_and_emitted, function, one_crate, parsed};

const EXITS: &str = r#"
#![feature(try_blocks, yeet_expr, guard_patterns, unsafe_binders)]
use core::arch::asm;

pub fn erased() -> usize {
    let _any = unsafe { core::unsafe_binder::wrap_binder!(&42u8; unsafe<'a> &'a u8) };
    unsafe { asm!("/* {} */", label {}, options(noreturn)); }
    5
}

pub fn offset() -> usize {
    core::mem::offset_of!((usize, usize), 1)
}

pub fn alternative(value: Option<u8>) -> usize {
    match value {
        None | Some(_ if unsafe { asm!("", options(noreturn)) }) => (),
        _ => loop {},
    }
    5
}

pub fn residual() -> usize {
    unsafe { asm!("/* {} */", label {
        let _: Option<()> = try { do yeet; };
    }, options(noreturn)); }
    5
}

pub fn short_circuit(x: Option<()>) -> usize {
    unsafe { asm!("/* {} */", label {
        let _: Option<()> = try { x?; loop {} };
    }, options(noreturn)); }
    5
}

pub fn nested_future() -> usize {
    unsafe { asm!("/* {} */", label {
        let _f = || { let _g = async { loop {} }; 5 };
    }, options(noreturn)); }
    5
}

macro_rules! shadow {
    ($leave:expr) => { 'a: loop { $leave; } };
}

pub fn hygienic() -> usize {
    'a: loop {
        unsafe { asm!("/* {} */", label { shadow!(break 'a); loop {} }, options(noreturn)); }
        break;
    }
    5
}

pub fn named_again(flag: bool) -> usize {
    'again: loop {
        unsafe { asm!("/* {} */", label { if flag { continue 'again; } }); }
        break;
    }
    5
}

pub fn unnamed() -> usize {
    loop {
        unsafe { asm!("/* {} */", label { break; }, options(noreturn)); }
    }
    5
}
pub fn chained(flag: bool) -> usize {
    unsafe {
        asm!("/* {} */", in(reg) if flag { return 7; } else { 9usize });
        asm!("", options(noreturn))
    }
}
pub fn label_future() -> usize {
    unsafe { asm!("/* {} */", label { let _future = async { loop {} }; }, options(noreturn)); }
    5
}
pub fn ordered(first: usize, second: usize) {
    unsafe { asm!("/* {} {} {} */", in(reg) first, in(reg) second, label {}, options(noreturn)); }
}

pub fn halt() -> ! {
    unsafe { asm!("", options(noreturn)) }
}
pub fn input(flag: bool) -> usize {
    unsafe { asm!("/* {} */", in(reg) if flag { return 7; } else { 9usize }, options(noreturn)) }
}
pub fn deferred() -> usize {
    let _future = async { unsafe { asm!("", options(noreturn)) } };
    5
}
pub fn closed() -> usize {
    let _task = || unsafe { asm!("", options(noreturn)) };
    9
}
pub fn branch(word: usize) {
    unsafe { asm!("/* {} {} */", in(reg) word, label {}, options(noreturn)); }
}
pub fn nested() {
    unsafe {
        asm!("/* {} */", label {
            unsafe { asm!("/* {} */", label {}); }
        });
    }
}
"#;

fn successors<'a>(body: &'a Value, id: &Value) -> Vec<&'a Value> {
    body["cfg"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|edge| edge["source"] == *id)
        .collect()
}

fn sites(body: &Value) -> Vec<&Value> {
    body["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|node| node["reason"] == "Inline assembly is not modeled")
        .collect()
}

fn has_exit(body: &Value) -> bool {
    body["cfg"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .any(|edge| edge["target"] == "exit")
}

fn assert_reachable(documents: &[Value], name: &str) {
    let body = function(documents, name);
    assert_eq!(sites(body).len(), 1);
    assert!(has_exit(body), "{name} must retain its normal exit");
}

fn assert_dispatch(body: &Value, count: usize, fallthrough: bool) {
    let invocations = sites(body);
    assert_eq!(invocations.len(), count);
    for site in invocations {
        let next = successors(body, &site["id"]);
        assert_eq!(next.len(), 1 + usize::from(fallthrough));
        assert_eq!(next.iter().filter(|edge| edge["kind"] == "case").count(), 1);
    }
}

fn assert_early_return(body: &Value, count: usize) {
    assert_eq!(sites(body).len(), count);
    let node = body["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["kind"] == "return")
        .unwrap();
    let exits: Vec<_> = body["cfg"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|edge| edge["target"] == "exit")
        .collect();
    assert_eq!(exits.len(), 1);
    assert_eq!(exits[0]["source"], node["id"]);
    assert_eq!(exits[0]["kind"], "return");
}

fn assert_final_five(body: &Value) {
    let five = body["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["kind"] == "literal" && n["value"]["value"] == "5")
        .unwrap();
    assert_eq!(successors(body, &five["id"])[0]["target"], body["root"]);
    let next = successors(body, &body["root"]);
    assert_eq!(next.len(), 1);
    assert_eq!(next[0]["target"], "exit");
    assert_eq!(next[0]["kind"], "normal");
}

fn assert_input_order(body: &Value) {
    let site = sites(body)[0];
    let inputs = site["children"].as_array().unwrap();
    assert_eq!(inputs.len(), 3);
    assert_eq!(successors(body, &inputs[0])[0]["target"], inputs[1]);
    assert_eq!(successors(body, &inputs[1])[0]["target"], site["id"]);
    assert_dispatch(body, 1, false);
}

fn assert_opaque_continuation(body: &Value) {
    let invocations = sites(body);
    assert_eq!(invocations.len(), 1);
    assert!(invocations[0]["children"].as_array().unwrap().is_empty());
    assert!(
        successors(body, &invocations[0]["id"])
            .iter()
            .all(|edge| edge["kind"] != "case")
    );
    assert_final_five(body);
}

fn unsupported_leaf(body: &Value, reason: &str) {
    let found: Vec<_> = body["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|node| node["reason"] == reason)
        .collect();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["kind"], "unsupported");
    assert!(found[0]["children"].as_array().unwrap().is_empty());
    assert!(has_exit(body));
}

fn assert_ownership(docs: &[Value]) {
    for name in [
        "label_future",
        "nested_future",
        "erased",
        "hygienic",
        "named_again",
        "residual",
        "short_circuit",
        "alternative",
    ] {
        assert_opaque_continuation(function(docs, name));
    }
    let body = function(docs, "unnamed");
    assert_dispatch(body, 1, false);
    assert_final_five(body);
}

#[test]
fn dispatch_after_evaluating_inputs_in_the_current_body() {
    let dir = one_crate(EXITS);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for docs in [parsed(&captured), parsed(&emitted)] {
        assert!(!has_exit(function(&docs, "halt")));
        for name in ["deferred", "closed", "label_future"] {
            assert_reachable(&docs, name);
        }
        assert_early_return(function(&docs, "input"), 1);
        assert_early_return(function(&docs, "chained"), 2);
        assert_ownership(&docs);
        unsupported_leaf(
            function(&docs, "erased"),
            "Unsafe binder casts are not modeled",
        );
        unsupported_leaf(function(&docs, "offset"), "Expression kind is not modeled");
        assert_input_order(function(&docs, "ordered"));
        assert_dispatch(function(&docs, "branch"), 1, false);
        assert_dispatch(function(&docs, "nested"), 2, true);
    }
}

const MIXED: &str = r#"
use core::arch::asm;

static MARKER: usize = 1;
fn marker() {}

pub fn split(input: usize) {
    unsafe {
        asm!(
            "/* {0} {1} {2} {3} {4} {5} */",
            in(reg) input, const 1usize, sym marker, sym MARKER,
            label { 17u8; }, label { 23u8; },
        )
    }
}

pub fn outputs() -> usize {
    unsafe {
        asm!("/* {} */", out(reg) _);
        asm!("/* {} */", label {});
    }
    5
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[unsafe(naked)]
pub extern "C" fn naked_return() {
    core::arch::naked_asm!("ret");
}
"#;

fn node<'a>(body: &'a Value, id: &Value) -> &'a Value {
    let nodes = body["nodes"].as_array().unwrap();
    nodes.iter().find(|node| node["id"] == *id).unwrap()
}

fn normal<'a>(body: &'a Value, id: &Value) -> &'a Value {
    let next = successors(body, id);
    assert_eq!(next.len(), 1);
    assert_eq!(next[0]["kind"], "normal");
    &next[0]["target"]
}

fn first_in_label<'a>(body: &'a Value, label: &Value, value: &str) -> &'a Value {
    let block = node(body, label);
    assert_eq!(block["kind"], "block");
    let statement = node(body, &block["children"][0]);
    assert_eq!(statement["kind"], "expression_statement");
    let first = node(body, &statement["children"][0]);
    assert_eq!(first["value"]["value"], value);
    assert_eq!(normal(body, &first["id"]), &statement["id"]);
    assert_eq!(normal(body, &statement["id"]), label);
    &first["id"]
}

fn assert_label_entries(body: &Value) {
    let site = sites(body)[0];
    let children = site["children"].as_array().unwrap();
    let [input, left, right] = children.as_slice() else {
        panic!("expected the input and both blocks");
    };
    assert_eq!(normal(body, input), &site["id"]);
    let next = successors(body, &site["id"]);
    assert_eq!(next.len(), 3);
    let direct = next.iter().find(|edge| edge["kind"] == "normal").unwrap();
    for (label, value) in [(left, "17"), (right, "23")] {
        let first = first_in_label(body, label, value);
        assert!(
            next.iter()
                .any(|e| e["kind"] == "case" && &e["target"] == first)
        );
        assert_eq!(normal(body, label), &direct["target"]);
    }
    let tail = &direct["target"];
    assert_eq!(node(body, tail)["kind"], "block");
    assert_eq!(normal(body, tail), &body["root"]);
    assert_eq!(normal(body, &body["root"]), "exit");
}

fn assert_opaque(body: &Value, count: usize) {
    let invocations = sites(body);
    assert_eq!(invocations.len(), count);
    for site in invocations {
        assert!(site["children"].as_array().unwrap().is_empty());
        assert!(
            successors(body, &site["id"])
                .iter()
                .all(|e| e["kind"] != "case")
        );
    }
}

#[test]
fn label_entries_rejoin_fallthrough_only_for_supported_operands() {
    let dir = one_crate(MIXED);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for docs in [parsed(&captured), parsed(&emitted)] {
        assert_label_entries(function(&docs, "split"));
        let outputs = function(&docs, "outputs");
        assert_opaque(outputs, 2);
        assert_final_five(outputs);
        #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
        assert_opaque(function(&docs, "naked_return"), 1);
    }
}
