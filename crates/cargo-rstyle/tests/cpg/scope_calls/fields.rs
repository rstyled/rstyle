//! A value releases itself first, then each of its parts in declaration order.
//! Only the parts that are still there count, and a wildcard in a parameter
//! leaves its part there.
use super::{Value, captured_and_emitted, function, one_crate, parsed};
use super::{assignments::releases, patterns::built_with};
use super::{patterns::scheduled, patterns::unscheduled};

const SOURCE: &str = r#"
pub struct Mark(pub u16);
impl Drop for Mark { fn drop(&mut self) {} }
pub struct Other(pub u16);
impl Drop for Other { fn drop(&mut self) {} }
pub struct Pair { pub left: Mark, pub right: Mark }
pub struct Turned { pub right: Mark, pub left: Mark }
pub struct Duo(pub Mark, pub Other);
pub struct Bare { pub inner: Pair, pub own: Mark }
pub struct Shell { pub inner: Pair }
impl Drop for Shell { fn drop(&mut self) {} }
pub enum Choice { First { left: Mark, right: Mark }, Second { right: Mark, left: Mark } }
pub enum Kind { One(Mark), Two(Mark, Mark), Nothing }
pub enum Outer { Inner(Kind), Own(Shell), Plain(Mark) }
pub struct Both { pub shell: Shell, pub kind: Kind }
pub struct Pack<T> { pub one: T, pub two: T }
#[repr(C, packed)]
pub struct Packed { pub one: Mark, pub two: Mark }

pub enum Swapped { Before(Mark), After(Other, Other) }
impl Drop for Swapped {
    fn drop(&mut self) {
        std::mem::forget(std::mem::replace(self, Swapped::After(Other(2), Other(3))));
    }
}
pub enum Kept { Before(Mark), After(Other, Other) }
impl Drop for Kept { fn drop(&mut self) {} }
pub struct Swapping { pub inner: Kind }
impl Drop for Swapping {
    fn drop(&mut self) {
        std::mem::forget(std::mem::replace(&mut self.inner, Kind::Two(Mark(2), Mark(3))));
    }
}
pub struct Keeping { pub inner: Kind }
impl Drop for Keeping { fn drop(&mut self) {} }
pub struct Middle { pub inner: Kind, pub own: Mark }
pub struct Nested { pub inner: Middle }
impl Drop for Nested { fn drop(&mut self) {} }
pub struct Tupled { pub inner: (Mark, Kind) }
impl Drop for Tupled { fn drop(&mut self) {} }
pub struct Listed { pub inner: [Kind; 2] }
impl Drop for Listed { fn drop(&mut self) {} }
pub struct Enclosing { pub inner: Outer }
impl Drop for Enclosing { fn drop(&mut self) {} }

pub fn declared() { let _p = Pair { right: Mark(2), left: Mark(1) }; }
pub fn turned() { let _p = Turned { left: Mark(1), right: Mark(2) }; }
pub fn duo() { let _d = Duo(Mark(1), Other(2)); }
pub fn bare() { let _b = Bare { inner: Pair { left: Mark(1), right: Mark(2) }, own: Mark(9) }; }
pub fn shell() { let _s = Shell { inner: Pair { left: Mark(1), right: Mark(2) } }; }
pub fn first() { let _c = Choice::First { left: Mark(1), right: Mark(2) }; }
pub fn second() { let _c = Choice::Second { left: Mark(1), right: Mark(2) }; }
pub fn kind() { let _k = Kind::Two(Mark(1), Mark(2)); }
pub fn inner_kind() { let _o = Outer::Inner(Kind::Two(Mark(1), Mark(2))); }
pub fn above() { let _o = Outer::Own(Shell { inner: Pair { left: Mark(1), right: Mark(2) } }); }
pub fn both() {
    let _b = Both {
        shell: Shell { inner: Pair { left: Mark(1), right: Mark(2) } },
        kind: Kind::One(Mark(3)),
    };
}
pub fn beside() {
    let _s = Shell { inner: Pair { left: Mark(1), right: Mark(2) } };
    let _k = Kind::One(Mark(3));
}
pub fn grid() {
    let _g = [
        Pair { left: Mark(1), right: Mark(2) },
        Pair { left: Mark(3), right: Mark(4) },
    ];
}
pub fn middle() { let _t = (Mark(1), Mark(2), Mark(3)); let _x; _x = _t.1; }
pub fn refilled() {
    let mut _p = Pair { left: Mark(1), right: Mark(2) };
    let _x;
    _x = _p.left;
    _p.left = Mark(3);
}
pub fn replaced() {
    let mut _b = Bare { inner: Pair { left: Mark(1), right: Mark(2) }, own: Mark(9) };
    _b.own = Mark(3);
}
pub fn named_param(_p: Pair, _o: Mark) {}
pub fn unnamed_param(_: Pair, _o: Mark) {}
pub fn half_param((_a, _): (Mark, Mark)) {}
pub fn at_limit(_pair: ([Mark; 32], [Mark; 32]), _extra: Mark) {}
pub fn params((_x, _): (Mark, Mark), (_, _y): (Mark, Mark)) {}
pub fn leaving() {
    let _p = Pair { left: Mark(1), right: Mark(2) };
    { let _t = (Mark(3), Mark(4)); return; };
}
pub fn let_moved() { let _p = Pair { left: Mark(1), right: Mark(2) }; let _x = _p.left; }
pub fn param_first(_p: (Mark, Mark)) { let _x = _p.0; }
pub fn param_second(_p: (Mark, Mark), _c: Mark) { let _x = _p.1; }
pub fn param_seen(_p: (Mark, Mark)) { let _r = &_p; let _x = _p.0; }

pub fn unknown_variant(_c: Choice) {}
pub fn no_parts() { let _k = Kind::Nothing; }
pub fn no_elements(_e: [Mark; 0]) {}
pub fn with_number(_t: (Mark, u8)) {}
pub fn packed(_p: Packed) {}
pub fn generic(_p: Pack<Mark>) {}
pub fn foreign(_o: Option<Mark>) {}
pub fn boxed(_b: Box<Mark>) {}
pub fn slice(_b: Box<[Mark]>) {}
pub fn whole_moved() { let _p = Pair { left: Mark(1), right: Mark(2) }; let _q; _q = _p; }
pub fn borrowed() { let _p = Pair { left: Mark(1), right: Mark(2) }; let _r = &_p.left; }
pub fn repeated(_a: Mark) { let _r = [const { Mark(1) }; 2]; }
pub fn only_named(_p: Pair) {}
pub fn only_unnamed(_: Pair) {}
pub fn over_limit(_pair: ([Mark; 32], [Mark; 33]), _extra: Mark) {}

pub fn swapped() { let _s = Swapped::Before(Mark(1)); }
pub fn kept() { let _k = Kept::Before(Mark(1)); }
pub fn swapping() { let _s = Swapping { inner: Kind::One(Mark(1)) }; }
pub fn keeping() { let _k = Keeping { inner: Kind::One(Mark(1)) }; }
pub fn filled() { let _k = Swapping { inner: Kind::Nothing {} }; }
pub fn nested() { let _n = Nested { inner: Middle { inner: Kind::One(Mark(1)), own: Mark(9) } }; }
pub fn tupled() { let _t = Tupled { inner: (Mark(1), Kind::One(Mark(2))) }; }
pub fn listed() {
    let _l = Listed { inner: [Kind::One(Mark(1)), Kind::Two(Mark(2), Mark(3))] };
}
pub fn enclosing() { let _e = Enclosing { inner: Outer::Inner(Kind::One(Mark(1))) }; }
pub fn enclosing_plain() { let _e = Enclosing { inner: Outer::Plain(Mark(1)) }; }
pub fn part_swapped() { let _t = (Mark(1), Swapped::Before(Mark(2))); }
pub fn with_others() { let _a = Mark(8); let _s = Swapped::Before(Mark(1)); let _b = Mark(9); }

pub fn record_again() {
    let mut _p = Pair { left: Mark(1), right: Mark(2) };
    _p = Pair { left: Mark(3), right: Mark(4) };
}
pub fn rest_again() {
    let mut _p = Pair { left: Mark(1), right: Mark(2) };
    let _x;
    _x = _p.left;
    _p = Pair { left: Mark(3), right: Mark(4) };
}
pub fn moved_again() {
    let mut _p = Pair { left: Mark(1), right: Mark(2) };
    let _q = Pair { left: Mark(3), right: Mark(4) };
    _p = _q;
}
pub fn part_again() {
    let mut _b = Bare { inner: Pair { left: Mark(1), right: Mark(2) }, own: Mark(9) };
    _b.inner = Pair { left: Mark(3), right: Mark(4) };
}
pub fn shell_again() {
    let mut _s = Shell { inner: Pair { left: Mark(1), right: Mark(2) } };
    _s = Shell { inner: Pair { left: Mark(3), right: Mark(4) } };
}
pub fn kind_again() { let mut _k = Kind::Two(Mark(1), Mark(2)); _k = Kind::One(Mark(3)); }
pub fn array_again() { let mut _a = [Mark(1), Mark(2)]; _a = [Mark(3), Mark(4)]; }
pub fn param_again(mut _p: Pair, _o: Mark) { _p = Pair { left: Mark(3), right: Mark(4) }; }
"#;

/// The releases on the normal path, in the notation of `assignments`.
const CLOSED: [(&str, bool, &[&str]); 25] = [
    ("declared", false, &["_p.left", "_p.right"]),
    ("turned", false, &["_p.right", "_p.left"]),
    ("duo", false, &["_d.0", "_d.1"]),
    (
        "bare",
        false,
        &["_b.inner.left", "_b.inner.right", "_b.own"],
    ),
    ("shell", false, &["_s", "_s.inner.left", "_s.inner.right"]),
    ("first", false, &["_c.First.left", "_c.First.right"]),
    ("second", false, &["_c.Second.right", "_c.Second.left"]),
    ("kind", false, &["_k.Two.0", "_k.Two.1"]),
    (
        "inner_kind",
        false,
        &["_o.Inner.0.Two.0", "_o.Inner.0.Two.1"],
    ),
    (
        "above",
        false,
        &["_o.Own.0", "_o.Own.0.inner.left", "_o.Own.0.inner.right"],
    ),
    (
        "both",
        false,
        &[
            "_b.shell",
            "_b.shell.inner.left",
            "_b.shell.inner.right",
            "_b.kind.One.0",
        ],
    ),
    (
        "beside",
        false,
        &["_k.One.0", "_s", "_s.inner.left", "_s.inner.right"],
    ),
    (
        "grid",
        false,
        &["_g[0].left", "_g[0].right", "_g[1].left", "_g[1].right"],
    ),
    ("middle", false, &["_x", "_t.0", "_t.2"]),
    ("refilled", false, &["_x", "_p.left", "_p.right"]),
    (
        "replaced",
        false,
        &["=_b.own", "_b.inner.left", "_b.inner.right", "_b.own"],
    ),
    ("named_param", false, &["_o", "_p.left", "_p.right"]),
    ("unnamed_param", false, &["_o", "_.left", "_.right"]),
    ("half_param", false, &["_a", "_.1"]),
    ("params", false, &["_y", "_.0", "_x", "_.1"]),
    ("leaving", true, &["_t.0", "_t.1", "_p.left", "_p.right"]),
    ("let_moved", false, &["_x", "_p.right"]),
    ("param_first", false, &["_x", "_p.1"]),
    ("param_second", false, &["_x", "_c", "_p.0"]),
    ("param_seen", false, &["_x", "_p.1"]),
];

/// The releases of `at_limit`. One value may hold 64 owners. The other parameter
/// is a value of its own, so it does not count, but without it the function would
/// name no owner by its own type and get no calls, like `only_named`.
fn largest() -> Vec<String> {
    let halves = (0..2).flat_map(|half| (0..32).map(move |at| (half, at)));
    let parts = halves.map(|(half, at)| format!("_pair.{half}[{at}]"));
    std::iter::once("_extra".to_owned()).chain(parts).collect()
}

/// Every part must be known, have a place of its own and lead to an owner, and
/// there may be no more than 64 owners in one value. The function must name an
/// owner by its own type, because the graph records the regions of no other
/// function.
const OPEN: [&str; 15] = [
    "unknown_variant",
    "no_parts",
    "no_elements",
    "with_number",
    "packed",
    "generic",
    "foreign",
    "boxed",
    "slice",
    "whole_moved",
    "borrowed",
    "repeated",
    "only_named",
    "only_unnamed",
    "over_limit",
];

/// A destructor may leave another variant in an enum, whether it is the enum's own
/// or that of a type around it. What the source wrote then does not tell which
/// parts are released. The type decides, whatever the destructor does.
const CHANGEABLE: [&str; 12] = [
    "swapped",
    "kept",
    "swapping",
    "keeping",
    "filled",
    "nested",
    "tupled",
    "listed",
    "enclosing",
    "enclosing_plain",
    "part_swapped",
    "with_others",
];

/// An assignment has one release at most, and the control flow relies on that. A
/// target that can hold several owners leaves the whole function without calls.
const OVERWRITTEN: [&str; 8] = [
    "record_again",
    "rest_again",
    "moved_again",
    "part_again",
    "shell_again",
    "kind_again",
    "array_again",
    "param_again",
];

fn refused() -> impl Iterator<Item = &'static str> {
    OPEN.into_iter().chain(OVERWRITTEN).chain(CHANGEABLE)
}

/// Parameters of the parent's crate: an unnamed one, one that holds another
/// owner, and two of different types.
pub(super) fn owners_of_any_type(unit: &Value, documents: &[Value]) {
    let expected = [
        ("wildcard", ["_a", "_"]),
        ("recursive", ["_o", "_o.0"]),
        ("mixed", ["_b", "_a"]),
    ];
    for (name, expected) in expected {
        let found = releases(unit, function(documents, name), false);
        assert_eq!(found, expected, "{name}");
    }
}

#[test]
fn a_value_releases_itself_and_then_the_parts_it_still_holds() {
    let dir = one_crate(SOURCE);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        let unit = &documents[0]["unit"];
        for (name, returning, expected) in CLOSED {
            let found = releases(unit, function(&documents, name), returning);
            assert_eq!(found, expected, "{name}");
        }
        let found = releases(unit, function(&documents, "at_limit"), false);
        assert_eq!(found, largest());
        for name in refused() {
            unscheduled(&documents, name);
        }
    }
}

/// An optimized body can take a value apart. The releases must be exact, or
/// absent.
#[test]
fn optimized_parts_are_scheduled_exactly_or_not_at_all() {
    for flag in ["-Copt-level=2", "-Zmir-opt-level=3"] {
        for documents in built_with(SOURCE, flag) {
            let unit = &documents[0]["unit"];
            for (name, returning, expected) in CLOSED {
                if scheduled(&documents, name) {
                    let found = releases(unit, function(&documents, name), returning);
                    assert_eq!(found, expected, "{flag} {name}");
                }
            }
            for name in refused() {
                unscheduled(&documents, name);
            }
        }
    }
}

#[test]
fn an_async_destructor_leaves_the_whole_function_unscheduled() {
    let source = r#"
#![feature(async_drop)]
pub struct Mark(pub u16);
impl Drop for Mark { fn drop(&mut self) {} }
pub struct Later(pub u16);
impl Drop for Later { fn drop(&mut self) {} }
impl std::future::AsyncDrop for Later {
    async fn drop(self: std::pin::Pin<&mut Self>) {}
}
pub fn plain(_pair: (Mark, Mark), _extra: Mark) {}
pub fn suspended(_pair: (Mark, Later), _extra: Mark) {}
pub fn mixed(_later: Later, _extra: Mark) {}
"#;
    let dir = one_crate(source);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        let unit = &documents[0]["unit"];
        let found = releases(unit, function(&documents, "plain"), false);
        assert_eq!(found, ["_extra", "_pair.0", "_pair.1"]);
        for name in ["mixed", "suspended"] {
            let body = function(&documents, name);
            let root = body["root"].as_str().unwrap();
            let notes = &body["extensions"]["rust:node-observations"][root];
            assert!(notes["drop_scopes"].is_object(), "{name}");
            unscheduled(&documents, name);
        }
    }
}
