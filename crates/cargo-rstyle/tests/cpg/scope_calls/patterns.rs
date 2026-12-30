//! A flat pattern gives each part of a value its own owner. The parts close in
//! the reverse of their written order, not of their field or payload order.
use super::{Value, captured_and_emitted, function, one_crate, order, parsed};
use tempfile::TempDir;

const SOURCE: &str = r#"
pub struct Mark(pub u16);
impl Drop for Mark { fn drop(&mut self) {} }
pub struct Pair { pub left: Mark, pub right: Mark }
pub struct Duo(pub Mark, pub Mark);
pub struct Pack<T> { pub one: T, pub two: T }
pub type Both = Pair;
pub fn fake() -> Mark { Mark(1) }
pub fn base() -> Pair { Pair { left: Mark(8), right: Mark(9) } }

pub fn record() { let Pair { left: _a, right: _b } = Pair { left: Mark(1), right: Mark(2) }; }
pub fn swapped() { let Pair { right: _b, left: _a } = Pair { left: Mark(1), right: Mark(2) }; }
pub fn built() { let Pair { left: _a, right: _b } = Pair { right: Mark(2), left: Mark(1) }; }
pub fn renamed() { let Pair { left: _b, right: _a } = Pair { left: Mark(1), right: Mark(2) }; }
pub fn tuple() { let (_a, _b) = (Mark(1), Mark(2)); }
pub fn between() {
    let _z = Mark(3);
    let (_a, _b) = (Mark(1), Mark(2));
    let _y = Mark(4);
}
pub fn record_param(Pair { left: _a, right: _b }: Pair) {}
pub fn swapped_param(Pair { right: _b, left: _a }: Pair) {}
pub fn tuple_param((_a, _b): (Mark, Mark)) {}
pub fn among(_a: Mark, (_b, _c): (Mark, Mark), _d: Mark) {}
pub fn returning((_a, _b): (Mark, Mark)) {
    let (_c, _d) = (Mark(1), Mark(2));
    { let _e = Mark(3); return; };
}

pub fn rest() { let (_a, ..) = (Mark(1), Mark(2)); }
pub fn unnamed() { let (_a, _) = (Mark(1), Mark(2)); }
pub fn borrowed() { let (ref _a, _b) = (Mark(1), Mark(2)); }
pub fn changeable() { let (mut _a, _b) = (Mark(1), Mark(2)); }
pub fn also() { let (_a @ _, _b) = (Mark(1), Mark(2)); }
pub fn nested_parts() { let ((_a, _b), _c) = ((Mark(1), Mark(2)), Mark(3)); }
pub fn typed() { let (_a, _b): (Mark, Mark) = (Mark(1), Mark(2)); }
pub fn shorthand() { let Pair { left, right } = Pair { left: Mark(1), right: Mark(2) }; }
pub fn aliased() { let Both { left: _a, right: _b } = Pair { left: Mark(1), right: Mark(2) }; }
pub fn aliased_value() { let Pair { left: _a, right: _b } = Both { left: Mark(1), right: Mark(2) }; }
pub fn generic_parts() { let Pack { one: _a, two: _b } = Pack { one: Mark(1), two: Mark(2) }; }
pub fn unlike() { let (_a, _n) = (Mark(1), 7_u8); }
pub fn produced() { let (_a, _b) = (fake(), Mark(2)); }
pub fn based() { let Pair { left: _a, right: _b } = Pair { left: Mark(1), ..base() }; }
pub fn stored() { let p = (Mark(1), Mark(2)); let (_a, _b) = p; }
pub fn positional() { let Duo(_a, _b) = Duo(Mark(1), Mark(2)); }
pub fn otherwise() { let (_a, _b) = (Mark(1), Mark(2)) else { return; }; }
pub fn used() { let (_a, _b) = (Mark(1), Mark(2)); drop(_a); }
pub fn rest_param((_a, ..): (Mark, Mark)) {}
pub fn record_rest_param(Pair { left: _a, .. }: Pair) {}
pub fn positional_param(Duo(_a, _b): Duo) {}
pub fn used_param((_a, _b): (Mark, Mark)) { drop(_a); }
"#;

const SPLIT: [(&str, bool, &[&str]); 12] = [
    ("record", false, &["_b", "_a"]),
    ("swapped", false, &["_a", "_b"]),
    ("built", false, &["_b", "_a"]),
    ("renamed", false, &["_a", "_b"]),
    ("tuple", false, &["_b", "_a"]),
    ("between", false, &["_y", "_b", "_a", "_z"]),
    ("record_param", false, &["_b", "_a"]),
    ("swapped_param", false, &["_a", "_b"]),
    ("tuple_param", false, &["_b", "_a"]),
    ("among", false, &["_d", "_c", "_b", "_a"]),
    ("returning", true, &["_e", "_d", "_c", "_b", "_a"]),
    ("stored", false, &["_b", "_a"]),
];

/// The optimizer may split a value that is only built and taken apart again.
const LETS: [&str; 8] = [
    "record",
    "swapped",
    "built",
    "renamed",
    "tuple",
    "between",
    "returning",
    "stored",
];

/// Every part must have one plain binding and one known constructor or argument.
/// Only a named value keeps the part of a wildcard, see `parts`, or a parameter, see
/// `fields`.
const WHOLE: [&str; 21] = [
    "rest",
    "unnamed",
    "borrowed",
    "changeable",
    "also",
    "nested_parts",
    "typed",
    "shorthand",
    "aliased",
    "aliased_value",
    "generic_parts",
    "unlike",
    "produced",
    "based",
    "positional",
    "otherwise",
    "used",
    "rest_param",
    "record_rest_param",
    "positional_param",
    "used_param",
];

pub(super) fn scheduled(documents: &[Value], name: &str) -> bool {
    let nodes = function(documents, name)["nodes"].as_array().unwrap();
    nodes
        .iter()
        .any(|n| n["provenance"]["construct"] == "scope")
}

pub(super) fn unscheduled(documents: &[Value], name: &str) {
    assert!(!scheduled(documents, name), "{name}");
}

/// The captured and the emitted documents of a source under one compiler flag.
pub(super) fn built_with(source: &str, flag: &str) -> [Vec<Value>; 2] {
    rebuilt(&one_crate(source), flag)
}

pub(super) fn rebuilt(dir: &TempDir, flag: &str) -> [Vec<Value>; 2] {
    let cargo = dir.path().join(".cargo");
    std::fs::create_dir_all(&cargo).unwrap();
    let config = format!("[build]\nrustflags=['{flag}']\n");
    std::fs::write(cargo.join("config.toml"), config).unwrap();
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    [parsed(&captured), parsed(&emitted)]
}

#[test]
fn each_part_of_a_flat_pattern_closes_in_reverse_written_order() {
    let dir = one_crate(SOURCE);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        let unit = &documents[0]["unit"];
        for (name, returning, expected) in SPLIT {
            let found = order(unit, function(&documents, name), returning);
            assert_eq!(found, expected, "{name}");
        }
        for name in WHOLE {
            unscheduled(&documents, name);
        }
    }
}

#[test]
fn parts_without_local_identities_are_not_scheduled() {
    for documents in built_with(SOURCE, "-Zmir-strip-debuginfo=all-locals") {
        // A part of a parameter is an ordinary local, unlike a plain parameter.
        for (name, ..) in SPLIT {
            unscheduled(&documents, name);
        }
    }
}

/// An optimized body can lose the whole value, or gain statements that say
/// nothing about ownership. The order must be exact, or absent.
#[test]
fn optimized_bodies_are_scheduled_exactly_or_not_at_all() {
    for documents in built_with(SOURCE, "-Copt-level=2") {
        for name in SPLIT.map(|(name, ..)| name).iter().chain(&WHOLE) {
            unscheduled(&documents, name);
        }
    }
    for documents in built_with(SOURCE, "-Zmir-opt-level=3") {
        let unit = &documents[0]["unit"];
        for (name, returning, expected) in SPLIT {
            if scheduled(&documents, name) {
                let found = order(unit, function(&documents, name), returning);
                assert_eq!(found, expected, "{name}");
            }
        }
        for name in LETS.iter().chain(&WHOLE) {
            unscheduled(&documents, name);
        }
    }
}
