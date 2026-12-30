//! A scope releases no value inside `ManuallyDrop` and no field of a union, and
//! a type without a destructor needs no release. A planned function names each
//! release, so it also says which places its scope leaves alone. What a destructor
//! does with a value below its own type is not part of that.
use super::{Value, captured_and_emitted, function, one_crate, parsed};
use super::{assignments::releases, patterns::built_with, patterns::unscheduled};

const SOURCE: &str = r#"
use std::mem::ManuallyDrop;
pub struct Mark(pub u16);
impl Drop for Mark { fn drop(&mut self) {} }
pub struct Pair { pub left: Mark, pub right: Mark }
pub struct Half { pub kept: ManuallyDrop<Mark>, pub own: Mark }
pub struct Shell { pub kept: ManuallyDrop<Mark>, pub own: Mark }
impl Drop for Shell { fn drop(&mut self) {} }
pub enum Choice { First(ManuallyDrop<Mark>, Mark), Second(Mark) }
pub union Plain { pub one: u8 }
pub union Own { pub one: u8 }
impl Drop for Own { fn drop(&mut self) {} }
pub union Slot { pub one: ManuallyDrop<Mark> }
pub union Closed { pub one: ManuallyDrop<Mark> }
impl Drop for Closed { fn drop(&mut self) {} }
pub struct Hand { pub kept: ManuallyDrop<Mark>, pub own: Mark }
impl Drop for Hand { fn drop(&mut self) { unsafe { ManuallyDrop::drop(&mut self.kept); } } }
pub union HandSlot { pub one: ManuallyDrop<Mark> }
impl Drop for HandSlot { fn drop(&mut self) { unsafe { ManuallyDrop::drop(&mut self.one); } } }
pub type Named = Own;
macro_rules! undo { ($kept:ident) => { unsafe { ManuallyDrop::drop(&mut $kept); } } }
pub struct Around { pub part: Own, pub own: Mark }
pub struct Beside { pub part: Plain, pub own: Mark }

pub fn variable() { let _x = ManuallyDrop::new(Mark(1)); let _b = Mark(2); }
pub fn record() {
    let _x = ManuallyDrop::new(Pair { left: Mark(1), right: Mark(2) });
    let _b = Mark(3);
}
pub fn field() { let _h = Half { kept: ManuallyDrop::new(Mark(1)), own: Mark(2) }; }
pub fn tuple() { let _t = (Mark(1), ManuallyDrop::new(Mark(2)), Mark(3)); }
pub fn array() { let _a = [ManuallyDrop::new(Mark(1)), ManuallyDrop::new(Mark(2))]; let _b = Mark(3); }
pub fn variant() { let _c = Choice::First(ManuallyDrop::new(Mark(1)), Mark(2)); }
pub fn above() { let _s = Shell { kept: ManuallyDrop::new(Mark(1)), own: Mark(2) }; }
pub fn plain() { let _u = Plain { one: 1 }; let _b = Mark(2); }
pub fn own() { let _u = Own { one: 1 }; let _b = Mark(2); }
pub fn slot() { let _u = Slot { one: ManuallyDrop::new(Mark(1)) }; let _b = Mark(2); }
pub fn closed() { let _u = Closed { one: ManuallyDrop::new(Mark(1)) }; let _b = Mark(2); }
pub fn around() { let _a = Around { part: Own { one: 1 }, own: Mark(2) }; }
pub fn beside() { let _a = Beside { part: Plain { one: 1 }, own: Mark(2) }; }
pub fn slot_again() {
    let mut _u = Slot { one: ManuallyDrop::new(Mark(1)) };
    let _b = Mark(3);
    _u.one = ManuallyDrop::new(Mark(2));
}
pub fn closed_again() {
    let mut _u = Closed { one: ManuallyDrop::new(Mark(1)) };
    let _b = Mark(3);
    _u.one = ManuallyDrop::new(Mark(2));
}
pub fn again() {
    let mut _x = ManuallyDrop::new(Mark(1));
    let _b = Mark(2);
    _x = ManuallyDrop::new(Mark(3));
}
pub fn field_again() {
    let mut _h = Half { kept: ManuallyDrop::new(Mark(1)), own: Mark(2) };
    _h.kept = ManuallyDrop::new(Mark(3));
    _h.own = Mark(4);
}
pub fn taken() { let _h = Half { kept: ManuallyDrop::new(Mark(1)), own: Mark(2) }; let _y = _h.kept; }
pub fn back() {
    let mut _x = ManuallyDrop::new(Mark(1));
    let _b = Mark(2);
    let _t = _x;
    _x = _t;
}
pub fn later() { let _x; _x = ManuallyDrop::new(Mark(1)); let _b = Mark(2); }
pub fn below() {
    let _x = ManuallyDrop::new(Mark(1));
    let mut _h = Hand { kept: ManuallyDrop::new(Mark(2)), own: Mark(3) };
    _h.kept = _x;
}
pub fn below_union() {
    let _x = ManuallyDrop::new(Mark(1));
    let mut _u = HandSlot { one: ManuallyDrop::new(Mark(2)) };
    _u.one = _x;
}
pub fn leaving() {
    let _x = ManuallyDrop::new(Mark(1));
    let _b = Mark(2);
    { let _c = Mark(3); return; };
}
pub fn reference() { let _t = Mark(1); let _b = Mark(2); let _r = &_t; }
pub fn whole_reference() { let _p = Pair { left: Mark(1), right: Mark(2) }; let _r = &_p; }
pub fn kept_reference() { let _x = ManuallyDrop::new(Mark(1)); let _b = Mark(2); let _r = &_x; }
pub fn literals() { let _t = Mark(1); let _n = 1; let _o = true; let _c = 'x'; }
pub fn reference_beside(_a: Mark) { let _b = Mark(1); let _r = &_a; }

pub fn dropped() { let mut _x = ManuallyDrop::new(Mark(1)); let _b = Mark(2); unsafe { ManuallyDrop::drop(&mut _x); } }
pub fn macro_dropped() { let mut _x = ManuallyDrop::new(Mark(1)); let _b = Mark(2); undo!(_x); }
pub fn slot_dropped() {
    let mut _u = Slot { one: ManuallyDrop::new(Mark(1)) };
    let _b = Mark(2);
    unsafe { ManuallyDrop::drop(&mut _u.one); }
}
pub fn slot_read() {
    let _u = Slot { one: ManuallyDrop::new(Mark(1)) };
    let _b = Mark(2);
    let _y = unsafe { ManuallyDrop::into_inner(_u.one) };
}
pub fn unwrapped() { let _x = ManuallyDrop::new(Mark(1)); let _y = ManuallyDrop::into_inner(_x); }
pub fn copied_out() { let mut _x = ManuallyDrop::new(Mark(1)); let _y = unsafe { ManuallyDrop::take(&mut _x) }; }
pub fn sometimes(_a: Mark) {
    let mut _x = ManuallyDrop::new(Mark(1));
    if _a.0 == 1 { unsafe { ManuallyDrop::drop(&mut _x); } }
}
pub fn forgotten() { let _x = Mark(1); let _b = Mark(2); std::mem::forget(_x); }
pub fn from_name() { let _t = Mark(1); let _x = ManuallyDrop::new(_t); }
pub fn whole_moved() { let _x = ManuallyDrop::new(Mark(1)); let _b = Mark(2); let _y = _x; }
pub fn twice() { let _x = ManuallyDrop::new(ManuallyDrop::new(Mark(1))); let _b = Mark(2); }
pub fn number() { let _x = ManuallyDrop::new(1_u8); let _b = Mark(2); }
pub fn own_number_again() { let mut _u = Own { one: 1 }; let _b = Mark(2); _u.one = 3; }
pub fn union_moved() { let _u = Own { one: 1 }; let _b = Mark(2); let _v = _u; }
pub fn union_again() { let mut _u = Own { one: 1 }; let _b = Mark(2); _u = Own { one: 3 }; }
pub fn exclusive() { let mut _t = Mark(1); let _r = &mut _t; }
pub fn slot_address() {
    let _u = Slot { one: ManuallyDrop::new(Mark(1)) };
    let _r = &raw const _u.one;
    let _b = Mark(2);
}
pub fn temporary_reference() { let _b = Mark(2); let _r = &ManuallyDrop::new(Mark(1)); }
pub fn temporary_parts() {
    let _b = Mark(3);
    let _r = &Half { kept: ManuallyDrop::new(Mark(1)), own: Mark(2) };
}
pub fn union_alias() { let _u = Named { one: 1 }; let _b = Mark(2); }
pub fn part_reference() { let _p = Pair { left: Mark(1), right: Mark(2) }; let _r = &_p.left; }
pub fn kept_param(_x: ManuallyDrop<Mark>, _o: Mark) {}
pub fn half_param(_h: Half, _o: Mark) {}
pub fn slot_param(_u: Slot, _o: Mark) {}
pub fn own_param(_u: Own, _o: Mark) {}
pub fn reference_param(_r: &Mark, _o: Mark) {}
pub fn number_param(_n: u8, _o: Mark) {}

pub mod other {
    pub struct ManuallyDrop { pub value: super::Mark }
    impl ManuallyDrop { pub fn new(value: super::Mark) -> Self { Self { value } } }
}
pub trait Make { fn new(mark: Mark) -> Self; }
impl Make for ManuallyDrop<Mark> {
    fn new(mark: Mark) -> Self { drop(mark); ManuallyDrop::new(Mark(7)) }
}
pub fn same_name() { let _x = other::ManuallyDrop::new(Mark(1)); let _b = Mark(2); }
pub fn same_type() { let _x = <ManuallyDrop<Mark> as Make>::new(Mark(1)); let _b = Mark(2); }
"#;

/// The variables whose type needs no release, and the releases on the normal
/// path in the notation of `assignments`. In `below` and `below_union` the first
/// value ends under a destructor that releases it. The graph has the call of that
/// destructor, and the variable that held the value before still gets no release.
const CLOSED: [(&str, &[&str], &[&str]); 28] = [
    ("variable", &["_x"], &["_b"]),
    ("record", &["_x"], &["_b"]),
    ("field", &[], &["_h.own"]),
    ("tuple", &[], &["_t.0", "_t.2"]),
    ("array", &["_a"], &["_b"]),
    ("variant", &[], &["_c.First.1"]),
    ("above", &[], &["_s", "_s.own"]),
    ("plain", &["_u"], &["_b"]),
    ("own", &[], &["_b", "_u"]),
    ("slot", &["_u"], &["_b"]),
    ("closed", &[], &["_b", "_u"]),
    ("around", &[], &["_a.part", "_a.own"]),
    ("beside", &[], &["_a.own"]),
    ("slot_again", &["_u"], &["_b"]),
    ("closed_again", &[], &["_b", "_u"]),
    ("again", &["_x"], &["_b"]),
    ("field_again", &[], &["=_h.own", "_h.own"]),
    ("taken", &["_y"], &["_h.own"]),
    ("back", &["_x", "_t"], &["_b"]),
    ("later", &["_x"], &["_b"]),
    ("below", &["_x"], &["_h", "_h.own"]),
    ("below_union", &["_x"], &["_u"]),
    ("leaving", &["_x"], &["_c", "_b"]),
    ("reference", &["_r"], &["_b", "_t"]),
    ("whole_reference", &["_r"], &["_p.left", "_p.right"]),
    ("kept_reference", &["_x", "_r"], &["_b"]),
    ("literals", &["_n", "_o", "_c"], &["_t"]),
    ("reference_beside", &["_r"], &["_b", "_a"]),
];

/// A kept value can be released by hand, or may never have been kept. No other
/// call, no `unsafe` block and no branch is followed, and a parameter does not
/// tell what was done to it before. A release in a macro is one by hand. A
/// temporary has no name to follow, and a union must be built by its own name.
const OPEN: [&str; 29] = [
    "dropped",
    "macro_dropped",
    "slot_dropped",
    "slot_read",
    "unwrapped",
    "copied_out",
    "sometimes",
    "forgotten",
    "from_name",
    "whole_moved",
    "twice",
    "number",
    "own_number_again",
    "union_moved",
    "union_again",
    "exclusive",
    "slot_address",
    "temporary_reference",
    "temporary_parts",
    "union_alias",
    "part_reference",
    "kept_param",
    "half_param",
    "slot_param",
    "own_param",
    "reference_param",
    "number_param",
    "same_name",
    "same_type",
];

/// Only a struct, enum or union has the mark itself. A tuple or an array needs a
/// release if a part of it does, so a missing mark says nothing there.
fn needs_release(unit: &Value, id: &Value) -> bool {
    let mut types = unit["types"].as_array().unwrap().iter();
    let ty = types.find(|ty| ty["id"] == *id).unwrap();
    let mut parts = ty["items"].as_array().into_iter().flatten();
    let mut marks = ty["modifiers"].as_array().into_iter().flatten();
    match ty["kind"].as_str().unwrap() {
        "tuple" => parts.any(|part| needs_release(unit, part)),
        "sequence" => needs_release(unit, &ty["element"]),
        "record" | "sum" => marks.any(|mark| mark == "rust:needs-drop"),
        "reference" | "integer" | "bool" | "char" => false,
        kind => panic!("no rule for {kind}"),
    }
}

/// The variables of a function whose types need no release, as declared.
pub(super) fn silent<'a>(unit: &Value, body: &'a Value) -> Vec<&'a str> {
    let mut symbols: Vec<_> = body["symbols"].as_array().unwrap().iter().collect();
    symbols.sort_by_key(|symbol| symbol["declared"]["start"].as_u64());
    symbols.retain(|symbol| !needs_release(unit, &symbol["type"]));
    let names = symbols.into_iter().map(|symbol| symbol["name"].as_str());
    names.map(Option::unwrap).collect()
}

fn check(documents: &[Value], (name, quiet, expected): (&str, &[&str], &[&str])) {
    let unit = &documents[0]["unit"];
    let body = function(documents, name);
    assert_eq!(silent(unit, body), quiet, "{name}");
    let found = releases(unit, body, name == "leaving");
    assert_eq!(found, expected, "{name}");
}

#[test]
fn a_scope_leaves_kept_values_and_union_fields_alone() {
    let dir = one_crate(SOURCE);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        for row in CLOSED {
            check(&documents, row);
        }
        for name in OPEN {
            unscheduled(&documents, name);
        }
    }
}

/// An optimized body has no call of `ManuallyDrop::new`, and an empty destructor
/// disappears. Without the optional MIR passes the output has another form again.
/// No function gets a release that the compiler's output lacks.
#[test]
fn kept_values_are_not_scheduled_at_other_levels() {
    for flag in ["-Copt-level=2", "-Zmir-opt-level=3", "-Zmir-opt-level=0"] {
        for documents in built_with(SOURCE, flag) {
            for name in CLOSED.map(|row| row.0).into_iter().chain(OPEN) {
                unscheduled(&documents, name);
            }
        }
    }
}
