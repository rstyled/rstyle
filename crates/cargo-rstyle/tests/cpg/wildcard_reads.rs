//! A direct wildcard keeps the name and its evaluation site without a value read.

use super::{Value, captured_and_emitted, function, one_crate, parsed};

const USES: &str = r#"
#![feature(never_type)]
pub fn read(x: !) -> ! { let _x = x; }
pub fn ignore(x: !) { let _ = x; }
pub fn discard(x: String) -> String { let _ = x; x }
pub fn reborrow(x: &mut u8) { let _: &u8 = x; }
pub fn annotated(x: u8) { let _: u8 = x; }
pub fn nested(x: u8) { let f = move || { let _: u8 = x; }; f(); }
pub fn bind(x: u8) { let _x = x; }
pub fn argument(x: u8) { let _ = std::hint::black_box(x); }
pub fn call() -> ! { let _ = std::process::abort(); }
"#;

fn has_successor(body: &Value, node: &Value) -> bool {
    body["cfg"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .any(|edge| edge["source"] == node["id"])
}

fn reads(body: &Value) -> Vec<bool> {
    let mut names = body["refs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["target"]["kind"] == "symbol")
        .collect::<Vec<_>>();
    let nodes = body["nodes"].as_array().unwrap();
    let sites = |item: &&Value| {
        nodes
            .iter()
            .find(|node| node["id"] == item["node"])
            .unwrap()
    };
    names.sort_by_key(|item| sites(item)["span"]["start"].as_u64());
    let accesses = body["accesses"].as_array().unwrap();
    names
        .iter()
        .map(|item| {
            accesses.iter().any(|access| {
                access["node"] == item["node"]
                    && access["symbol"] == item["target"]["id"]
                    && access["mode"] == "read"
            })
        })
        .collect()
}

fn assert_normal_edge(body: &Value, kind: &str, continued: bool) {
    let nodes = body["nodes"].as_array().unwrap();
    let site = nodes.iter().find(|node| node["kind"] == kind).unwrap();
    let edges = body["cfg"]["edges"].as_array().unwrap();
    assert!(edges.iter().any(|edge| edge["target"] == site["id"]));
    assert_eq!(has_successor(body, site), continued);
}

#[test]
fn wildcard_reads_distinguish_local_places_from_values() {
    let dir = one_crate(USES);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        let get = |name| function(&documents, name);
        assert_eq!(reads(get("read")), [true]);
        assert_eq!(reads(get("ignore")), [false]);
        assert_eq!(reads(get("reborrow")), [true]);
        assert_eq!(reads(get("annotated")), [false]);
        assert_eq!(reads(get("nested")), [false, true]);
        assert_eq!(reads(get("bind")), [true]);
        assert_eq!(reads(get("argument")), [true]);
        assert_eq!(reads(get("discard")), [false, true]);
        assert_normal_edge(get("read"), "identifier", false);
        assert_normal_edge(get("ignore"), "identifier", true);
        assert_normal_edge(get("call"), "call", false);
    }
}

const PATTERNS: &str = r#"
pub struct S(u8);
pub enum E { A(u8) }
#[non_exhaustive]
pub enum Future { A(u8) }
pub fn local_future(x: Future) { let f = || { let Future::A(_) = x; }; f(); }
pub fn computed(x: &[u8]) { let f = || { let [..] = *std::hint::black_box(x); }; f(); }
pub fn separate(x: (u8,), y: u8) { let f = || { let (..) = x; let used = y; }; f(); }
pub struct Custom([u8; 2]);
impl std::ops::Deref for Custom {
    type Target = [u8];
    fn deref(&self) -> &[u8] { &self.0 }
}
pub fn specialize(x: (for<'a> fn(&'a u8) -> bool,)) -> fn(&'static u8) -> bool {
    let f = || {
        let (call,): (fn(&'static u8) -> bool,) = x;
        call
    };
    f()
}
pub fn tuple_skip(x: (u8,)) { let f = || { let (..) = x; }; f(); }
pub fn struct_skip(x: S) { let f = || { let S(..) = x; }; f(); }
pub fn single(x: E) { let f = || { let E::A(_) = x; }; f(); }
pub fn array(x: [u8; 2]) { let f = || { let [_, _] = x; }; f(); }
pub fn array_rest(x: [u8; 2]) { let f = || { let [..] = x; }; f(); }
pub fn slice_rest(x: &[u8]) { let f = || { let [..] = *x; }; f(); }
pub fn whole_array(x: [u8; 2]) -> [u8; 2] {
    let f = || { let [all @ ..] = x; all };
    f()
}
const SEED: (u8,) = (5,);
pub fn named_constant() { let f = || { let (..) = SEED; }; f(); }
pub fn shadowed(x: (u8,), input: (u8,)) -> (u8,) {
    let (..) = input;
    let f = || {
        let (..) = x;
        let x = input;
        let (..) = x;
        x
    };
    f()
}
pub fn element(x: [u8; 2]) { let f = || { let [y, _] = x; }; f(); }
pub fn borrowed_element(x: &[u8; 2]) -> u8 {
    let f = || { let [first, ..] = x; *first };
    f()
}
pub fn length(x: &[u8]) { let f = || { if let [_, ..] = *x {} }; f(); }
pub fn variant(x: Option<u8>) { let f = || { if let Some(_) = x {} }; f(); }
pub fn empty_variant(x: Result<u8, core::convert::Infallible>) {
    let f = || { let Ok(_) = x; };
    f();
}
pub fn range(x: u8) { let f = || { let 0..=255 = x; }; f(); }
pub fn overloaded(x: Custom) { let f = || { let [..] = *x; }; f(); }
pub fn argument_used(x: (u8,)) { let f = || { let (..) = std::hint::black_box(x); }; f(); }
pub fn dead_binding(x: u8) { let f = || { return; let y = x; }; f(); }
"#;

fn captures(body: &Value) -> &[Value] {
    let nodes = body["nodes"].as_array().unwrap();
    let closure = nodes.iter().find(|node| node["kind"] == "closure").unwrap();
    closure["captures"].as_array().unwrap()
}

fn capture_count(body: &Value) -> usize {
    captures(body).len()
}

fn assert_ignored_parameter(body: &Value) {
    let symbol = &body["signature"]["parameters"][0]["symbol"];
    assert!(symbol.is_string());
    let accesses = body["accesses"].as_array().unwrap();
    assert!(accesses.iter().all(|access| &access["symbol"] != symbol));
}

fn assert_pattern_roots(documents: &[Value]) {
    let array = function(documents, "whole_array");
    assert_eq!(capture_count(array), 1);
    assert_eq!(reads(array), [true, true, true]);

    let constant = function(documents, "named_constant");
    assert_eq!(capture_count(constant), 0);
    assert!(constant["refs"].as_array().unwrap().iter().any(|item| {
        item["status"] == "resolved"
            && item["target"]["kind"] == "definition"
            && item["target"]["id"]
                .as_str()
                .is_some_and(|id| id.ends_with("::SEED"))
    }));

    // The outer x is ignored. Its namesake inside the closure comes from input.
    let shadow = function(documents, "shadowed");
    assert_ignored_parameter(shadow);
    assert_eq!(capture_count(shadow), 1);
    assert_eq!(
        captures(shadow)[0]["symbol"],
        shadow["signature"]["parameters"][1]["symbol"]
    );
}

#[test]
fn ignored_upvar_patterns_do_not_read_their_parameter() {
    let dir = one_crate(PATTERNS);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        assert_pattern_roots(&documents);
        let ignored = [
            "tuple_skip",
            "struct_skip",
            "single",
            "array",
            "array_rest",
            "slice_rest",
        ];
        for name in ignored {
            let body = function(&documents, name);
            assert_ignored_parameter(body);
            assert_eq!(capture_count(body), 0, "{name}");
            assert_eq!(reads(body), [false, true], "{name}");
        }
        let separate = function(&documents, "separate");
        assert_ignored_parameter(separate);
        assert_eq!(capture_count(separate), 1);
        assert_eq!(reads(separate), [false, true, true]);
        let used = [
            "element",
            "length",
            "variant",
            "empty_variant",
            "range",
            "overloaded",
            "argument_used",
            "local_future",
            "computed",
        ];
        for name in used {
            let body = function(&documents, name);
            assert_eq!(capture_count(body), 1, "{name}");
            assert_eq!(reads(body), [true, true], "{name}");
        }
        // Substituting 'static for a bound lifetime changes the tuple type
        // without inserting a borrow. The extracted callback is still read.
        let specialized = function(&documents, "specialize");
        assert_eq!(capture_count(specialized), 1);
        assert_eq!(reads(specialized), [true, true, true]);
        let adjusted = function(&documents, "borrowed_element");
        assert_eq!(capture_count(adjusted), 1);
        assert_eq!(reads(adjusted), [true, true, true]);
        assert_eq!(reads(function(&documents, "dead_binding")), [true, true]);
    }
}

const CLOSURES: &str = r#"
pub struct Record { pub a: u8, pub b: u8 }
pub struct Unit;
pub enum Single { A { a: u8 } }
pub fn matched(x: u8) { let f = || match x { _ => () }; f(); }
pub fn assigned(x: u8) { let f = || { _ = x; }; f(); }
pub fn member(x: (u8, u8)) { let f = || { let _ = x.0; }; f(); }
pub fn member_behind(x: &(u8, u8)) { let f = || { let _ = x.0; }; f(); }
pub fn target(x: &u8) { let f = || { let _ = *x; }; f(); }
pub fn matched_rest(x: (u8, u8)) { let f = || match x { (..) => () }; f(); }
pub fn inner_rest(x: ((u8, u8),)) { let f = || { let ((..),) = x; }; f(); }
pub fn record(x: Record) { let f = || { let Record { .. } = x; }; f(); }
pub fn unit(x: Unit) { let f = || { let Unit = x; }; f(); }
pub fn single(x: Single) { let f = || { let Single::A { .. } = x; }; f(); }
pub fn task(x: u8) { let f = async { match x { _ => () } }; drop(f); }

pub fn matched_name(x: u8) { let f = || match x { _y => () }; f(); }
pub fn member_used(x: (u8, u8)) { let f = || { let _y = x.0; }; f(); }
pub fn record_used(x: Record) { let f = || { let Record { a: _y, .. } = x; }; f(); }
pub fn task_used(x: u8) { let f = async { let _y = x; }; drop(f); }

pub fn inner_skip(x: u8) { let f = || { let _y = x; let g = || match x { _ => () }; g(); }; f(); }
pub fn inner_use(x: u8) { let f = || { match x { _ => () } let g = || { let _y = x; }; g(); }; f(); }
pub fn twice(x: u8) { let f = || { match x { _ => () } let _y = x; }; f(); }
pub fn own(x: u8) { let f = |y: u8| match y { _ => () }; f(x); }
"#;

#[test]
fn a_name_that_its_closure_does_not_capture_reads_nothing() {
    let dir = one_crate(CLOSURES);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        let ignored = [
            "matched",
            "assigned",
            "member",
            "member_behind",
            "target",
            "matched_rest",
            "inner_rest",
            "record",
            "unit",
            "single",
            "task",
        ];
        for name in ignored {
            let body = function(&documents, name);
            assert_eq!(capture_count(body), 0, "{name}");
            assert_ignored_parameter(body);
            assert_eq!(reads(body), [false, true], "{name}");
        }
        for name in ["matched_name", "member_used", "record_used", "task_used"] {
            let body = function(&documents, name);
            assert_eq!(capture_count(body), 1, "{name}");
            assert_eq!(reads(body), [true, true], "{name}");
        }
    }
}

/// Each closure has captures of its own. A binding that a closure captures for another use
/// keeps its read at every name, and so does a binding of the closure's own.
#[test]
fn the_nearest_closure_decides_whether_a_name_reads() {
    let dir = one_crate(CLOSURES);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        let get = |name| reads(function(&documents, name));
        assert_eq!(get("inner_skip"), [true, false, true, true]);
        assert_eq!(get("inner_use"), [true, true, true, true]);
        assert_eq!(get("twice"), [true, true, true]);
        assert_eq!(get("own"), [true, true, true]);
    }
}
