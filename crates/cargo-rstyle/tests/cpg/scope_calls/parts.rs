//! A pattern takes parts out of a named value or only refers to them, and a struct
//! update takes the fields that it leaves out from its base. What stays in a value is
//! released with it.
use super::{Value, assignments::releases, captured_and_emitted, function, one_crate, parsed};
use super::{kept::silent, patterns::built_with, patterns::scheduled, patterns::unscheduled};

const SOURCE: &str = r#"
#![feature(default_field_values)]
use std::mem::ManuallyDrop;
pub struct Mark(pub u16);
impl Drop for Mark { fn drop(&mut self) {} }
pub struct Pair { pub left: Mark, pub right: Mark }
pub struct Own { pub left: Mark, pub right: Mark }
impl Drop for Own { fn drop(&mut self) {} }
pub struct Three { pub one: Mark, pub two: Mark, pub three: Mark }
pub struct Duo(pub Mark, pub Mark);
pub struct Half { pub kept: ManuallyDrop<Mark>, pub own: Mark }
pub struct Large { pub own: Mark, pub both: (Mark, Mark) }
pub struct Defaulted { pub one: Mark, pub two: Mark = Mark(2) }
pub struct Counted { pub own: Mark, pub count: u8 }
#[repr(C, packed)]
pub struct Tight { pub one: Mark, pub two: Mark }
pub type Other = Three;
pub fn made() -> Three { Three { one: Mark(1), two: Mark(2), three: Mark(3) } }

pub fn second_ref() { let _v = (Mark(1), Mark(2)); let (_a, ref _b) = _v; }
pub fn first_ref() { let _v = (Mark(1), Mark(2)); let (ref _a, _b) = _v; }
pub fn both_taken() { let _v = (Mark(1), Mark(2)); let (_a, _b) = _v; }
pub fn both_refs() { let _v = (Mark(1), Mark(2)); let (ref _a, ref _b) = _v; }
pub fn second_left() { let _v = (Mark(1), Mark(2)); let (_a, _) = _v; }
pub fn first_left() { let _v = (Mark(1), Mark(2)); let (_, _b) = _v; }
pub fn record() { let _p = Pair { left: Mark(1), right: Mark(2) }; let Pair { left: _x, right: ref _y } = _p; }
pub fn turned() { let _p = Pair { left: Mark(1), right: Mark(2) }; let Pair { right: ref _y, left: _x } = _p; }
pub fn own_refs() { let _o = Own { left: Mark(1), right: Mark(2) }; let Own { left: ref _x, right: _ } = _o; }
pub fn kept_ref() { let _h = Half { kept: ManuallyDrop::new(Mark(1)), own: Mark(2) }; let Half { kept: ref _x, own: _y } = _h; }
pub fn kept_left() { let _h = Half { kept: ManuallyDrop::new(Mark(1)), own: Mark(2) }; let Half { kept: _, own: _y } = _h; }
pub fn larger_ref() { let _v = (Mark(1), (Mark(2), Mark(3))); let (_a, ref _b) = _v; }
pub fn twice() { let _v = (Mark(1), Mark(2)); let (ref _a, ref _b) = _v; let (_c, ref _d) = _v; }
pub fn one_by_one() { let _v = (Mark(1), Mark(2)); let (_a, _) = _v; let (_, _b) = _v; }
pub fn filled_again() { let mut _v = (Mark(1), Mark(2)); let (_a, ref _b) = _v; _v.0 = Mark(3); }
pub fn replaced() { let mut _v = (Mark(1), Mark(2)); let (_a, ref _b) = _v; _v.1 = Mark(3); }
pub fn inner() { let _v = (Mark(1), Mark(2)); { let (_a, ref _b) = _v; }; let _c = Mark(3); }
pub fn leaving((_a, ref _b): (Mark, Mark)) { let _c = Mark(3); { return; }; }
pub fn from_param(_v: (Mark, Mark)) { let (_a, ref _b) = _v; }
pub fn param_refs((ref _a, ref _b): (Mark, Mark)) { let _c = Mark(3); }
pub fn tight_emptied() { let _t = Tight { one: Mark(1), two: Mark(2) }; let Tight { one: _a, two: _b } = _t; }

pub fn update() { let _b = made_here!(); let _s = Three { one: Mark(4), .._b }; }
pub fn update_two() { let _b = made_here!(); let _s = Three { one: Mark(4), two: Mark(5), .._b }; }
pub fn update_last() { let _b = made_here!(); let _s = Three { three: Mark(4), .._b }; }
pub fn update_turned() { let _b = made_here!(); let _s = Three { three: Mark(4), one: Mark(5), .._b }; }
pub fn update_all() { let _b = made_here!(); let _s = Three { .._b }; }
pub fn update_none() { let _b = made_here!(); let _s = Three { one: Mark(4), two: Mark(5), three: Mark(6), .._b }; }
pub fn update_own() {
    let _b = Own { left: Mark(1), right: Mark(2) };
    let _o = Own { left: Mark(3), right: Mark(4), .._b };
}
pub fn update_emptied() { let _b = made_here!(); let _x = _b.one; let _s = Three { one: Mark(4), .._b }; }
pub fn update_filled() { let mut _b = made_here!(); let _s = Three { one: Mark(4), .._b }; _b.two = Mark(5); }
pub fn update_twice() {
    let _b = made_here!();
    let _s = Three { one: Mark(4), two: Mark(5), .._b };
    let _t = Three { one: Mark(6), three: Mark(7), .._b };
}
pub fn update_kept() {
    let _b = Half { kept: ManuallyDrop::new(Mark(1)), own: Mark(2) };
    let _h = Half { own: Mark(3), .._b };
}
pub fn update_wrapped() { let _b = made_here!(); let _x = ManuallyDrop::new(Three { one: Mark(4), .._b }); }
pub fn update_inside() { let _b = made_here!(); let _t = (Three { one: Mark(4), .._b }, Mark(5)); }
pub fn update_numbered() { let _b = Duo(Mark(1), Mark(2)); let _d = Duo { 0: Mark(3), .._b }; }
pub fn update_split() { let _b = made_here!(); let Three { one: _x, two: _y, three: _z } = Three { one: Mark(4), .._b }; }
pub fn update_param(_b: Three) { let _s = Three { one: Mark(4), .._b }; }

pub fn param_only_refs((ref _a, ref _b): (Mark, Mark)) {}
pub fn exclusive() { let mut _v = (Mark(1), Mark(2)); let (_a, ref mut _b) = _v; }
pub fn changeable() { let _v = (Mark(1), Mark(2)); let (mut _a, ref _b) = _v; }
pub fn also() { let _v = (Mark(1), Mark(2)); let (_a @ _, ref _b) = _v; }
pub fn nested() { let _v = ((Mark(1), Mark(2)), Mark(3)); let ((_a, ref _b), _c) = _v; }
pub fn rest() { let _v = (Mark(1), Mark(2)); let (_a, ..) = _v; }
pub fn shorthand() { let _p = Pair { left: Mark(1), right: Mark(2) }; let Pair { left, ref right } = _p; }
pub fn unnamed() { let _v = (Mark(1), Mark(2)); let _ = _v; }
pub fn unnamed_parts() { let _v = (Mark(1), Mark(2)); let (_, _) = _v; }
pub fn typed() { let _v = (Mark(1), Mark(2)); let (_a, ref _b): (Mark, Mark) = _v; }
pub fn otherwise() { let _v = (Mark(1), Mark(2)); let (_a, ref _b) = _v else { return; }; }
pub fn of_field() { let _w = ((Mark(1), Mark(2)), Mark(3)); let (_a, ref _b) = _w.0; }
pub fn of_literal() { let (_a, ref _b) = (Mark(1), Mark(2)); }
pub fn of_reference() { let _v = (Mark(1), Mark(2)); let _r = &_v; let (_a, _b) = _r; }
pub fn kept_taken() { let _h = Half { kept: ManuallyDrop::new(Mark(1)), own: Mark(2) }; let Half { kept: _x, own: _y } = _h; }
pub fn reference_again() { let _v = (Mark(1), Mark(2)); let (_a, ref _b) = _v; let _c = _b; }
pub fn duo() { let _d = Duo(Mark(1), Mark(2)); let Duo(_a, ref _b) = _d; }
pub fn tight_left() { let _t = Tight { one: Mark(1), two: Mark(2) }; let Tight { one: _a, two: _ } = _t; }
pub fn update_tight() { let _b = Tight { one: Mark(1), two: Mark(2) }; let _t = Tight { one: Mark(3), .._b }; }
pub fn explicit_fields() { let _s = Defaulted { one: Mark(1), two: Mark(2) }; }
pub fn default_fields() { let _s = Defaulted { one: Mark(1), .. }; }
pub fn base_block() { let _b = made_here!(); let _s = Three { one: Mark(4), ..{ _b } }; }
pub fn base_call() { let _s = Three { one: Mark(4), ..made() }; }
pub fn base_literal() { let _s = Three { one: Mark(4), ..made_here!() }; }
pub fn base_field() { let _w = (made_here!(), Mark(5)); let _s = Three { one: Mark(4), .._w.0 }; }
pub fn base_read() { let _b = made_here!(); let _s = Three { one: _b.one, .._b }; }
pub fn omitted_larger() { let _b = Large { own: Mark(1), both: (Mark(2), Mark(3)) }; let _s = Large { own: Mark(4), .._b }; }
pub fn omitted_number() { let _b = Counted { own: Mark(1), count: 7 }; let _s = Counted { own: Mark(4), .._b }; }
pub fn alias() { let _b = made_here!(); let _s = Other { one: Mark(4), .._b }; }
pub fn assigned() { let _b = made_here!(); let _s; _s = Three { one: Mark(4), .._b }; }
"#;

/// What `made_here!()` stands for. No macro is expanded, because a planned body has
/// only nodes that its function wrote.
const MADE: &str = "Three { one: Mark(1), two: Mark(2), three: Mark(3) }";

/// The variables that hold nothing to release, and the releases on the only path in
/// the notation of `assignments`.
type Row = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
);

/// A name takes its part and is released before the value it came from. A part under
/// `ref` or a wildcard has its release in that value.
const TAKEN: [Row; 21] = [
    ("second_ref", &["_b"], &["_a", "_v.1"]),
    ("first_ref", &["_a"], &["_b", "_v.0"]),
    ("both_taken", &[], &["_b", "_a"]),
    ("both_refs", &["_a", "_b"], &["_v.0", "_v.1"]),
    ("second_left", &[], &["_a", "_v.1"]),
    ("first_left", &[], &["_b", "_v.0"]),
    ("record", &["_y"], &["_x", "_p.right"]),
    ("turned", &["_y"], &["_x", "_p.right"]),
    ("own_refs", &["_x"], &["_o", "_o.left", "_o.right"]),
    ("kept_ref", &["_x"], &["_y"]),
    ("kept_left", &[], &["_y"]),
    ("larger_ref", &["_b"], &["_a", "_v.1.0", "_v.1.1"]),
    ("twice", &["_a", "_b", "_d"], &["_c", "_v.1"]),
    ("one_by_one", &[], &["_b", "_a"]),
    ("filled_again", &["_b"], &["_a", "_v.0", "_v.1"]),
    ("replaced", &["_b"], &["=_v.1", "_a", "_v.1"]),
    ("inner", &["_b"], &["_a", "_c", "_v.1"]),
    ("leaving", &["_b"], &["_c", "_a", "_.1"]),
    ("from_param", &["_b"], &["_a", "_v.1"]),
    ("param_refs", &["_a", "_b"], &["_c", "_.0", "_.1"]),
    ("tight_emptied", &[], &["_b", "_a"]),
];

/// The base keeps exactly the fields that the literal writes itself.
const UPDATED: [Row; 16] = [
    ("update", &[], &["_s.one", "_s.two", "_s.three", "_b.one"]),
    (
        "update_two",
        &[],
        &["_s.one", "_s.two", "_s.three", "_b.one", "_b.two"],
    ),
    (
        "update_last",
        &[],
        &["_s.one", "_s.two", "_s.three", "_b.three"],
    ),
    (
        "update_turned",
        &[],
        &["_s.one", "_s.two", "_s.three", "_b.one", "_b.three"],
    ),
    ("update_all", &[], &["_s.one", "_s.two", "_s.three"]),
    (
        "update_none",
        &[],
        &[
            "_s.one", "_s.two", "_s.three", "_b.one", "_b.two", "_b.three",
        ],
    ),
    (
        "update_own",
        &[],
        &["_o", "_o.left", "_o.right", "_b", "_b.left", "_b.right"],
    ),
    (
        "update_emptied",
        &[],
        &["_s.one", "_s.two", "_s.three", "_x"],
    ),
    (
        "update_filled",
        &[],
        &["_s.one", "_s.two", "_s.three", "_b.one", "_b.two"],
    ),
    (
        "update_twice",
        &[],
        &[
            "_t.one", "_t.two", "_t.three", "_s.one", "_s.two", "_s.three", "_b.one",
        ],
    ),
    ("update_kept", &[], &["_h.own", "_b.own"]),
    ("update_wrapped", &["_x"], &["_b.one"]),
    (
        "update_inside",
        &[],
        &["_t.0.one", "_t.0.two", "_t.0.three", "_t.1", "_b.one"],
    ),
    ("update_numbered", &[], &["_d.0", "_d.1", "_b.0"]),
    ("update_split", &[], &["_z", "_y", "_x", "_b.one"]),
    (
        "update_param",
        &[],
        &["_s.one", "_s.two", "_s.three", "_b.one"],
    ),
];

/// Every other pattern, and every base that is not a whole variable of the same type
/// whose omitted fields are single owners or kept values. A body is also left alone if
/// none of its nodes and symbols has a type with a destructor of this workspace.
const OPEN: [&str; 30] = [
    "param_only_refs",
    "exclusive",
    "changeable",
    "also",
    "nested",
    "rest",
    "shorthand",
    "unnamed",
    "unnamed_parts",
    "typed",
    "otherwise",
    "of_field",
    "of_literal",
    "of_reference",
    "kept_taken",
    "reference_again",
    "duo",
    "tight_left",
    "update_tight",
    "default_fields",
    "base_block",
    "base_call",
    "base_literal",
    "base_field",
    "base_read",
    "omitted_larger",
    "omitted_number",
    "alias",
    "assigned",
    "made",
];

fn source() -> String {
    SOURCE.replace("made_here!()", MADE)
}

fn check(documents: &[Value], (name, quiet, expected): Row) {
    let unit = &documents[0]["unit"];
    let body = function(documents, name);
    assert_eq!(silent(unit, body), quiet, "{name}");
    let found = releases(unit, body, name == "leaving");
    assert_eq!(found, expected, "{name}");
}

#[test]
fn a_named_value_keeps_the_parts_that_nothing_takes() {
    let dir = one_crate(&source());
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        for row in TAKEN.into_iter().chain(UPDATED) {
            check(&documents, row);
        }
        // A bare `..` uses a field default, without a named base to move from.
        check(&documents, ("explicit_fields", &[], &["_s.one", "_s.two"]));
        for name in OPEN {
            unscheduled(&documents, name);
        }
    }
}

/// An optimized body can lose a reference or a value on its way between two places.
/// The releases must be exact, or absent.
#[test]
fn optimized_parts_are_scheduled_exactly_or_not_at_all() {
    for flag in ["-Copt-level=2", "-Zmir-opt-level=3", "-Zmir-opt-level=0"] {
        for documents in built_with(&source(), flag) {
            let rows = TAKEN.into_iter().chain(UPDATED);
            for row in rows.filter(|row| scheduled(&documents, row.0)) {
                check(&documents, row);
            }
            for name in OPEN {
                unscheduled(&documents, name);
            }
        }
    }
}
