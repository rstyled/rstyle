//! A release borrows its receiver where it lies. An owner that left a packed value
//! is released at its new place, and one that is still inside gets no call.
use super::{Value, assignments::releases, captured_and_emitted, function, one_crate, parsed};
use super::{patterns::built_with, patterns::scheduled, patterns::unscheduled};

/// `LAYOUT` is the only difference between the crates that are built from this.
const SOURCE: &str = r#"
use std::mem::ManuallyDrop;
pub struct Mark(pub u16);
impl Drop for Mark { fn drop(&mut self) {} }
pub struct Pair { pub left: Mark, pub right: Mark }
pub struct Shell { pub inner: Mark }
impl Drop for Shell { fn drop(&mut self) {} }
#[repr(LAYOUT)]
pub struct Whole { pub one: Mark, pub two: Mark }
#[repr(LAYOUT)]
pub struct Single { pub one: Mark }
#[repr(LAYOUT)]
pub struct Around { pub pair: Pair, pub own: Mark }
#[repr(LAYOUT)]
pub struct Holding { pub shell: Shell }
#[repr(LAYOUT)]
pub struct Closing { pub one: Mark, pub two: Mark }
impl Drop for Closing { fn drop(&mut self) {} }
#[repr(LAYOUT)]
pub struct Tight(pub u16);
impl Drop for Tight { fn drop(&mut self) {} }
#[repr(LAYOUT)]
pub struct Partly { pub own: Mark, pub kept: ManuallyDrop<Mark> }
#[repr(LAYOUT)]
pub struct Nothing { pub one: ManuallyDrop<Mark>, pub two: ManuallyDrop<Mark> }
#[repr(LAYOUT)]
pub struct Watched { pub one: ManuallyDrop<Mark>, pub two: ManuallyDrop<Mark> }
impl Drop for Watched { fn drop(&mut self) {} }
#[repr(LAYOUT)]
pub union Slot { pub one: ManuallyDrop<Mark> }
pub enum Choice { Held(Whole), Plain(Mark) }
pub struct Byte(pub u8);
impl Drop for Byte { fn drop(&mut self) {} }
#[repr(LAYOUT)]
pub struct Bytes { pub one: Byte, pub two: Byte }
#[repr(LAYOUT)]
pub struct Outer { pub w: Whole }

pub fn emptied() {
    let _p = Whole { one: Mark(1), two: Mark(2) };
    let _x;
    _x = _p.one;
    let _y;
    _y = _p.two;
}
pub fn split() { let Whole { one: _a, two: _b } = Whole { one: Mark(1), two: Mark(2) }; }
pub fn split_param(Whole { one: _a, two: _b }: Whole) {}
pub fn named_param(_p: Whole) { let _x; _x = _p.one; let _y; _y = _p.two; }
pub fn leaving() {
    let Whole { one: _a, two: _b } = Whole { one: Mark(1), two: Mark(2) };
    { let _c = Mark(3); return; };
}
pub fn tight(_t: Tight, _o: Mark) {}
pub fn tight_part() { let _t = (Tight(1), Mark(2)); let _x; _x = _t.1; }
pub fn partly_late() {
    let _k = Partly { own: Mark(1), kept: ManuallyDrop::new(Mark(2)) };
    let _x;
    _x = _k.own;
}
pub fn partly_moved() {
    let _k = Partly { own: Mark(1), kept: ManuallyDrop::new(Mark(2)) };
    let _x = _k.own;
}
pub fn watched() {
    let _k = Watched { one: ManuallyDrop::new(Mark(1)), two: ManuallyDrop::new(Mark(2)) };
    let _o = Mark(3);
}
pub fn leaf_wild(Tight { 0: _ }: Tight, _o: Mark) {}

pub fn into_record() {
    let _p = Whole { one: Mark(1), two: Mark(2) };
    let mut _r = Pair { left: Mark(3), right: Mark(4) };
    _r.left = _p.one;
    let _y;
    _y = _p.two;
}
pub fn onto_full() {
    let _p = Whole { one: Mark(1), two: Mark(2) };
    let mut _x = Mark(3);
    _x = _p.one;
    let _y;
    _y = _p.two;
}

pub fn kept() { let _p = Whole { one: Mark(1), two: Mark(2) }; let _o = Mark(3); }
pub fn kept_param(_p: Whole, _o: Mark) {}
pub fn half() { let _p = Whole { one: Mark(1), two: Mark(2) }; let _x; _x = _p.one; }
pub fn half_param(Whole { one: _a, two: _ }: Whole) {}
pub fn early() {
    let _p = Whole { one: Mark(1), two: Mark(2) };
    { let _o = Mark(3); return; };
}
pub fn replaced() {
    let mut _p = Whole { one: Mark(1), two: Mark(2) };
    _p.one = Mark(3);
    let _x;
    _x = _p.one;
    let _y;
    _y = _p.two;
}
pub fn refilled() {
    let mut _s = Single { one: Mark(1) };
    let _x;
    _x = _s.one;
    _s.one = Mark(2);
    let _y;
    _y = _s.one;
}
pub fn in_tuple() { let _t = (Whole { one: Mark(1), two: Mark(2) }, Mark(3)); let _x; _x = _t.1; }
pub fn in_array() { let _l = [Whole { one: Mark(1), two: Mark(2) }]; let _o = Mark(3); }
pub fn in_enum() { let _c = Choice::Held(Whole { one: Mark(1), two: Mark(2) }); let _o = Mark(3); }
pub fn around() {
    let _a = Around { pair: Pair { left: Mark(1), right: Mark(2) }, own: Mark(3) };
    let _x;
    _x = _a.own;
}
pub fn holding() { let _h = Holding { shell: Shell { inner: Mark(1) } }; let _o = Mark(3); }
pub fn closing() { let _c = Closing { one: Mark(1), two: Mark(2) }; let _o = Mark(3); }
pub fn partly() {
    let _k = Partly { own: Mark(1), kept: ManuallyDrop::new(Mark(2)) };
    let _o = Mark(3);
}
pub fn nothing_again() {
    let mut _k = Nothing { one: ManuallyDrop::new(Mark(1)), two: ManuallyDrop::new(Mark(2)) };
    let _o = Mark(3);
    _k.one = ManuallyDrop::new(Mark(4));
}
pub fn slot_again() {
    let mut _u = Slot { one: ManuallyDrop::new(Mark(1)) };
    let _o = Mark(2);
    _u.one = ManuallyDrop::new(Mark(3));
}
pub fn bytes_kept() { let _p = Bytes { one: Byte(1), two: Byte(2) }; let _o = Mark(3); }
pub fn bytes_half() { let _p = Bytes { one: Byte(1), two: Byte(2) }; let _x; _x = _p.one; }
pub fn bytes_refilled() {
    let mut _p = Bytes { one: Byte(1), two: Byte(2) };
    let mut _x;
    _x = _p.one;
    _p.one = Byte(3);
    let _y;
    _y = _p.one;
    _x = _p.two;
}
pub fn outer_kept() {
    let _n = Outer { w: Whole { one: Mark(1), two: Mark(2) } };
    let _o = Mark(3);
}
"#;

/// In the first layout a `Mark` is not aligned, and the compiler drops a copy of
/// it. In the second one it is dropped inside the packed value. A `Byte` is aligned
/// in both, so only the check of the driver keeps its releases out.
const PACKED: [&str; 2] = [UNALIGNED, "C, packed(2)"];
const UNALIGNED: &str = "C, packed";

/// No owner is left in a packed value, at most a kept one. A packed owner in a
/// place of its own, or in a value that is not packed, is no part of a packed value.
const EMPTIED: [(&str, bool, &[&str]); 11] = [
    ("emptied", false, &["_y", "_x"]),
    ("split", false, &["_b", "_a"]),
    ("split_param", false, &["_b", "_a"]),
    ("named_param", false, &["_y", "_x"]),
    ("leaving", true, &["_c", "_b", "_a"]),
    ("tight", false, &["_o", "_t"]),
    ("tight_part", false, &["_x", "_t.0"]),
    ("partly_late", false, &["_x"]),
    ("partly_moved", false, &["_x"]),
    ("watched", false, &["_o", "_k"]),
    ("leaf_wild", false, &["_o", "_"]),
];

/// An owner is still inside when another place releases its old value. If it is not
/// aligned there, the path that unwinds drops a copy of it, and no release is given.
const BETWEEN: [(&str, bool, &[&str]); 2] = [
    (
        "into_record",
        false,
        &["=_r.left", "_y", "_r.left", "_r.right"],
    ),
    ("onto_full", false, &["=_x", "_y", "_x"]),
];

/// The releases if nothing is packed. Otherwise at least one of them, or the
/// target of an assignment, is inside a packed value.
const HELD: [(&str, bool, &[&str]); 20] = [
    ("kept", false, &["_o", "_p.one", "_p.two"]),
    ("kept_param", false, &["_o", "_p.one", "_p.two"]),
    ("half", false, &["_x", "_p.two"]),
    ("half_param", false, &["_a", "_.two"]),
    ("early", true, &["_o", "_p.one", "_p.two"]),
    ("replaced", false, &["=_p.one", "_y", "_x"]),
    ("refilled", false, &["_y", "_x"]),
    ("in_tuple", false, &["_x", "_t.0.one", "_t.0.two"]),
    ("in_array", false, &["_o", "_l[0].one", "_l[0].two"]),
    ("in_enum", false, &["_o", "_c.Held.0.one", "_c.Held.0.two"]),
    ("around", false, &["_x", "_a.pair.left", "_a.pair.right"]),
    ("holding", false, &["_o", "_h.shell", "_h.shell.inner"]),
    ("closing", false, &["_o", "_c", "_c.one", "_c.two"]),
    ("partly", false, &["_o", "_k.own"]),
    ("nothing_again", false, &["_o"]),
    ("slot_again", false, &["_o"]),
    ("bytes_kept", false, &["_o", "_p.one", "_p.two"]),
    ("bytes_half", false, &["_x", "_p.two"]),
    ("bytes_refilled", false, &["=_x", "_y", "_x"]),
    ("outer_kept", false, &["_o", "_n.w.one", "_n.w.two"]),
];

fn source(layout: &str) -> String {
    SOURCE.replace("LAYOUT", layout)
}

fn check(documents: &[Value], closed: &[(&str, bool, &[&str])]) {
    let unit = &documents[0]["unit"];
    for (name, returning, expected) in closed {
        let found = releases(unit, function(documents, name), *returning);
        assert_eq!(&found, expected, "{name}");
    }
}

#[test]
fn the_same_functions_release_every_part_if_nothing_is_packed() {
    let dir = one_crate(&source("C"));
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        for closed in [&EMPTIED[..], &BETWEEN, &HELD] {
            check(&documents, closed);
        }
    }
}

#[test]
fn only_owners_that_left_a_packed_value_are_released() {
    for layout in PACKED {
        let dir = one_crate(&source(layout));
        let (_, captured, emitted) = captured_and_emitted(dir.path());
        for documents in [parsed(&captured), parsed(&emitted)] {
            check(&documents, &EMPTIED);
            for (name, ..) in HELD {
                unscheduled(&documents, name);
            }
            if layout != UNALIGNED {
                check(&documents, &BETWEEN);
                continue;
            }
            for (name, ..) in BETWEEN {
                unscheduled(&documents, name);
            }
        }
    }
}

/// An optimized body can lose the packed value. The releases must be exact, or
/// absent. Plain parameters keep theirs.
#[test]
fn optimized_packed_values_are_scheduled_exactly_or_not_at_all() {
    for layout in PACKED {
        for flag in ["-Copt-level=2", "-Zmir-opt-level=3"] {
            for documents in built_with(&source(layout), flag) {
                assert!(scheduled(&documents, "tight"), "{layout} {flag}");
                let exact = EMPTIED.iter().chain(&BETWEEN).copied();
                let found: Vec<_> = exact.filter(|at| scheduled(&documents, at.0)).collect();
                check(&documents, &found);
                for (name, ..) in HELD {
                    unscheduled(&documents, name);
                }
            }
        }
    }
}
