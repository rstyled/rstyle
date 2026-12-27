//! The arm of a `match` takes parts out of a variable or parameter, and releases them at
//! its own end. The variable keeps the other parts, and can be filled again.
use super::{Value, assignments::releases, captured_and_emitted, function, one_crate, parsed};
use super::{find, json, target};
use super::{kept::silent, patterns::built_with, patterns::scheduled, patterns::unscheduled};

const SOURCE: &str = r#"
use std::mem::ManuallyDrop;
pub struct Mark(pub u16);
impl Drop for Mark { fn drop(&mut self) {} }
pub struct Pair { pub left: Mark, pub right: Mark }
pub struct Own { pub left: Mark, pub right: Mark }
impl Drop for Own { fn drop(&mut self) {} }
pub struct Duo(pub Mark, pub Mark);
pub struct Half { pub kept: ManuallyDrop<Mark>, pub own: Mark }
#[repr(C, packed)]
pub struct Tight { pub one: Mark, pub two: Mark }
pub enum Choice { Two { left: Mark, right: Mark } }
pub type Other = Pair;

pub fn first() { let _v = (Mark(1), Mark(2)); match _v { (_a, _) => {} }; let _b = Mark(3); }
pub fn neither() { let _v = (Mark(1), Mark(2)); match _v { (_, _) => {} }; let _b = Mark(3); }
pub fn second() { let _v = (Mark(1), Mark(2)); match _v { (_, _a) => {} }; let _b = Mark(3); }
pub fn both() { let _v = (Mark(1), Mark(2)); match _v { (_a, _c) => {} }; let _b = Mark(3); }
pub fn after_locals() { let _v = (Mark(1), Mark(2)); match _v { (_a, _c) => { let _d = Mark(4); } }; let _b = Mark(3); }
pub fn middle() { let _v = (Mark(1), Mark(2), Mark(4)); match _v { (_, _a, _) => {} }; let _b = Mark(3); }
pub fn record() { let _p = Pair { left: Mark(1), right: Mark(2) }; match _p { Pair { left: _x, right: _ } => {} }; let _b = Mark(3); }
pub fn turned() { let _p = Pair { left: Mark(1), right: Mark(2) }; match _p { Pair { right: _y, left: _x } => {} }; let _b = Mark(3); }
pub fn with_ref() { let _v = (Mark(1), Mark(2)); match _v { (_a, ref _r) => {} }; let _b = Mark(3); }
pub fn only_ref() { let _v = (Mark(1), Mark(2)); match _v { (ref _r, _) => {} }; let _b = Mark(3); }
pub fn own_ref() { let _o = Own { left: Mark(1), right: Mark(2) }; match _o { Own { left: ref _r, right: _ } => {} }; let _b = Mark(3); }
pub fn kept_left() { let _h = Half { kept: ManuallyDrop::new(Mark(1)), own: Mark(2) }; match _h { Half { kept: _, own: _y } => {} }; let _b = Mark(3); }
pub fn from_param(_v: (Mark, Mark)) { match _v { (_a, _) => {} }; let _b = Mark(3); }
pub fn leaving(_v: (Mark, Mark)) { match _v { (_a, _) => {} }; { let _b = Mark(3); return; }; }
pub fn replaced_inside() { let mut _v = (Mark(1), Mark(2)); match _v { (_a, _) => { _v.1 = Mark(4); } }; let _b = Mark(3); }
pub fn filled_inside() { let mut _v = (Mark(1), Mark(2)); match _v { (_a, _) => { _v.0 = Mark(4); } }; let _b = Mark(3); }
pub fn filled_after() { let mut _v = (Mark(1), Mark(2)); match _v { (_a, _) => {} }; _v.0 = Mark(4); let _b = Mark(3); }
pub fn rest_taken() { let _v = (Mark(1), Mark(2)); match _v { (_a, _) => {} }; let _c = _v.1; let _b = Mark(3); }
pub fn one_by_one() { let _v = (Mark(1), Mark(2)); match _v { (_a, _) => {} }; match _v { (_, _c) => {} }; let _b = Mark(3); }
pub fn arm_in_arm() { let _v = (Mark(1), Mark(2)); match _v { (_a, _) => { match _v { (_, _c) => {} }; } }; let _b = Mark(3); }
pub fn rest_inside() { let _v = (Mark(1), Mark(2)); match _v { (_a, _) => { let _c = _v.1; } }; let _b = Mark(3); }
pub fn put_back() { let mut _v = (Mark(1), Mark(2)); match _v { (_a, _) => { _v.0 = _a; } }; let _b = Mark(3); }
pub fn moved_inside() { let _v = (Mark(1), Mark(2)); match _v { (_a, _) => { let _c = _a; } }; let _b = Mark(3); }
pub fn moved_out() { let _o; let _v = (Mark(1), Mark(2)); match _v { (_a, _) => { _o = _a; } }; let _b = Mark(3); }
pub fn matched_again() { let _v = (Mark(1), Mark(2)); match _v { (_a, _) => { match _a { Mark(_n) => {} }; } }; let _b = Mark(3); }
pub fn inner() { let _v = (Mark(1), Mark(2)); { match _v { (_a, _) => {} }; let _c = Mark(4); }; let _b = Mark(3); }
pub fn tight_emptied() { let _t = Tight { one: Mark(1), two: Mark(2) }; match _t { Tight { one: _x, two: _y } => {} }; let _b = Mark(3); }

pub fn of_literal() { match (Mark(1), Mark(2)) { (_a, _) => {} }; let _b = Mark(3); }
pub fn of_block() { let _v = (Mark(1), Mark(2)); match { _v } { (_a, _) => {} }; let _b = Mark(3); }
pub fn of_field() { let _w = ((Mark(1), Mark(2)), Mark(4)); match _w.0 { (_a, _) => {} }; let _b = Mark(3); }
pub fn of_reference() { let _v = (Mark(1), Mark(2)); let _r = &_v; match _r { (_a, _) => {} }; let _b = Mark(3); }
pub fn of_pointee() { let _v = (Mark(1), Mark(2)); let _r = &_v; match *_r { (ref _a, _) => {} }; let _b = Mark(3); }
pub fn of_borrow() { let _v = (Mark(1), Mark(2)); match &_v { &(ref _a, _) => {} }; let _b = Mark(3); }
pub fn named() { let _v = Mark(1); match _v { _a => {} }; let _b = Mark(3); }
pub fn named_pair() { let _v = (Mark(1), Mark(2)); match _v { _a => {} }; let _b = Mark(3); }
pub fn changeable() { let _v = (Mark(1), Mark(2)); match _v { (mut _a, _) => {} }; let _b = Mark(3); }
pub fn exclusive() { let mut _v = (Mark(1), Mark(2)); match _v { (_a, ref mut _r) => {} }; let _b = Mark(3); }
pub fn also() { let _v = (Mark(1), Mark(2)); match _v { (_a @ _, _) => {} }; let _b = Mark(3); }
pub fn nested() { let _v = ((Mark(1), Mark(2)), Mark(4)); match _v { ((_a, _), _) => {} }; let _b = Mark(3); }
pub fn larger() { let _v = ((Mark(1), Mark(2)), Mark(4)); match _v { (_a, _) => {} }; let _b = Mark(3); }
pub fn rest() { let _v = (Mark(1), Mark(2)); match _v { (_a, ..) => {} }; let _b = Mark(3); }
pub fn shorthand() { let _p = Pair { left: Mark(1), right: Mark(2) }; match _p { Pair { left, right: _ } => {} }; let _b = Mark(3); }
pub fn alias() { let _p = Pair { left: Mark(1), right: Mark(2) }; match _p { Other { left: _x, right: _ } => {} }; let _b = Mark(3); }
pub fn duo() { let _d = Duo(Mark(1), Mark(2)); match _d { Duo(_a, _) => {} }; let _b = Mark(3); }
pub fn variant() { let _c = Choice::Two { left: Mark(1), right: Mark(2) }; match _c { Choice::Two { left: _x, right: _ } => {} }; let _b = Mark(3); }
pub fn elements() { let _v = [Mark(1), Mark(2)]; match _v { [_a, _] => {} }; let _b = Mark(3); }
pub fn kept_taken() { let _h = Half { kept: ManuallyDrop::new(Mark(1)), own: Mark(2) }; match _h { Half { kept: _x, own: _ } => {} }; let _b = Mark(3); }
pub fn tight_left() { let _t = Tight { one: Mark(1), two: Mark(2) }; match _t { Tight { one: _x, two: _ } => {} }; let _b = Mark(3); }
pub fn guard() { let _v = (Mark(1), Mark(2)); match _v { (_a, _) if true => {} _ => {} }; let _b = Mark(3); }
pub fn two_arms() { let _v = (Mark(1), Mark(2)); match _v { (_a, _) => {} _ => {} }; let _b = Mark(3); }
pub fn arm_returns() { let _v = (Mark(1), Mark(2)); match _v { (_a, _) => { return; } }; }
pub fn arm_returns_inside() { let _v = (Mark(1), Mark(2)); match _v { (_a, _) => { let _c = Mark(4); { return; }; } }; }
pub fn arm_value() { let _v = (Mark(1), Mark(2)); match _v { (_a, _) => { () } }; let _b = Mark(3); }
pub fn no_block() { let _v = (Mark(1), Mark(2)); match _v { (_a, _) => () }; let _b = Mark(3); }
pub fn tail() { let _v = (Mark(1), Mark(2)); { match _v { (_a, _) => {} } }; let _b = Mark(3); }
pub fn filled_whole() { let mut _v = (Mark(1), Mark(2)); match _v { (_a, _) => {} }; _v = (Mark(4), Mark(5)); let _b = Mark(3); }
pub fn no_semicolon() { let _v = (Mark(1), Mark(2)); match _v { (_a, _) => {} } let _b = Mark(3); }
"#;

/// The variables that hold nothing to release, and the releases on the only path in
/// the notation of `assignments`.
type Row = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
);

/// `_b` starts after the `match`. What an arm took is released before it, and what the
/// scrutinee kept after it.
const TAKEN: [Row; 27] = [
    ("first", &[], &["_a", "_b", "_v.1"]),
    ("neither", &[], &["_b", "_v.0", "_v.1"]),
    ("second", &[], &["_a", "_b", "_v.0"]),
    ("both", &[], &["_c", "_a", "_b"]),
    ("after_locals", &[], &["_d", "_c", "_a", "_b"]),
    ("middle", &[], &["_a", "_b", "_v.0", "_v.2"]),
    ("record", &[], &["_x", "_b", "_p.right"]),
    ("turned", &[], &["_x", "_y", "_b"]),
    ("with_ref", &["_r"], &["_a", "_b", "_v.1"]),
    ("only_ref", &["_r"], &["_b", "_v.0", "_v.1"]),
    ("own_ref", &["_r"], &["_b", "_o", "_o.left", "_o.right"]),
    ("kept_left", &[], &["_y", "_b"]),
    ("from_param", &[], &["_a", "_b", "_v.1"]),
    ("leaving", &[], &["_a", "_b", "_v.1"]),
    ("replaced_inside", &[], &["=_v.1", "_a", "_b", "_v.1"]),
    ("filled_inside", &[], &["_a", "_b", "_v.0", "_v.1"]),
    ("filled_after", &[], &["_a", "_b", "_v.0", "_v.1"]),
    ("rest_taken", &[], &["_a", "_b", "_c"]),
    ("one_by_one", &[], &["_a", "_c", "_b"]),
    ("arm_in_arm", &[], &["_c", "_a", "_b"]),
    ("rest_inside", &[], &["_c", "_a", "_b"]),
    ("put_back", &[], &["_b", "_v.0", "_v.1"]),
    ("moved_inside", &[], &["_c", "_b", "_v.1"]),
    ("moved_out", &[], &["_b", "_v.1", "_o"]),
    ("matched_again", &["_n"], &["_a", "_b", "_v.1"]),
    ("inner", &[], &["_a", "_c", "_b", "_v.1"]),
    ("tight_emptied", &[], &["_y", "_x", "_b"]),
];

/// Every other scrutinee and pattern, more than one arm, and an arm that is not a plain
/// block or leaves the function.
const OPEN: [&str; 30] = [
    "of_literal",
    "of_block",
    "of_field",
    "of_reference",
    "of_pointee",
    "of_borrow",
    "named",
    "named_pair",
    "changeable",
    "exclusive",
    "also",
    "nested",
    "larger",
    "rest",
    "shorthand",
    "alias",
    "duo",
    "variant",
    "elements",
    "kept_taken",
    "tight_left",
    "guard",
    "two_arms",
    "arm_returns",
    "arm_returns_inside",
    "arm_value",
    "no_block",
    "tail",
    "filled_whole",
    "no_semicolon",
];

/// Both arms of one_by_one have the text `{}`. Identify each by its own byte range,
/// then follow its pattern binding through to the receiver in that very block.
fn arm_site(body: &Value, text: &str, field: usize, name: &str) {
    let start = SOURCE.find("pub fn one_by_one()").unwrap();
    let at = start + SOURCE[start..].find(text).unwrap();
    let end = at + text.len();
    let span = |start: usize| json!({"file": body["span"]["file"], "start": start, "end": end});
    let arm = find(&body["nodes"], "span", &span(at));
    assert_eq!(arm["kind"], "match_arm");
    let child = |node: &Value, i: usize| find(&body["nodes"], "id", &node["children"][i]);
    let pattern = child(arm, 0);
    assert_eq!(pattern["kind"], "pattern_tuple");
    let binding = child(pattern, field);
    let symbol = find(&body["symbols"], "node", &binding["id"]);
    assert_eq!(binding["binding_mode"], "value");
    assert_eq!(symbol["name"], name);
    assert_eq!(symbol["declared"], binding["span"]);

    let block = child(arm, 1);
    assert_eq!(block["kind"], "block");
    assert_eq!(block["span"], span(end - 2));
    let statement = child(block, 0);
    let call = child(statement, 0);
    assert_eq!(statement["original_kind"], "scope_statement");
    assert_eq!(call["original_kind"], "scope_call");
    for generated in [statement, call] {
        assert_eq!(generated["provenance"]["call_site"], block["span"]);
    }
    assert_eq!(target(body, child(call, 1))["id"], symbol["id"]);
}

fn check(documents: &[Value], (name, quiet, expected): Row) {
    let unit = &documents[0]["unit"];
    let body = function(documents, name);
    assert_eq!(silent(unit, body), quiet, "{name}");
    let found = releases(unit, body, name == "leaving");
    assert_eq!(found, expected, "{name}");
    if name == "one_by_one" {
        arm_site(body, "(_a, _) => {}", 0, "_a");
        arm_site(body, "(_, _c) => {}", 1, "_c");
    }
}

#[test]
fn an_arm_releases_what_it_took_out_of_the_scrutinee() {
    let dir = one_crate(SOURCE);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        for row in TAKEN {
            check(&documents, row);
        }
        for name in OPEN {
            unscheduled(&documents, name);
        }
    }
}

/// An optimized body can lose a value on its way between two places. The releases must
/// be exact, or absent.
#[test]
fn optimized_arms_are_scheduled_exactly_or_not_at_all() {
    for flag in ["-Copt-level=2", "-Zmir-opt-level=3", "-Zmir-opt-level=0"] {
        for documents in built_with(SOURCE, flag) {
            for row in TAKEN.into_iter().filter(|row| scheduled(&documents, row.0)) {
                check(&documents, row);
            }
            for name in OPEN {
                unscheduled(&documents, name);
            }
        }
    }
}
