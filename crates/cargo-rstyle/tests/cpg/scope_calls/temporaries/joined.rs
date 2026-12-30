//! Kept values, parts of a named value and values without a name in one body. Each form has
//! tests of its own; these rows need two of them at once.
use super::super::{Value, captured_and_emitted, function, one_crate, parsed};
use super::super::{patterns::rebuilt, patterns::scheduled, patterns::unscheduled};
use super::{calls::schedule, edition_2024};

const SOURCE: &str = r#"
use std::mem::ManuallyDrop;
pub struct Mark(pub u16);
impl Drop for Mark { fn drop(&mut self) {} }
pub struct Pair { pub left: Mark, pub right: Mark }
pub struct Half { pub kept: ManuallyDrop<Mark>, pub own: Mark }
pub union Slot { pub one: ManuallyDrop<Mark> }
pub fn kept_statement() { let _x = ManuallyDrop::new(Mark(1)); Mark(2); let _b = Mark(3); }
pub fn kept_borrowed() { let _x = ManuallyDrop::new(Mark(1)); let _r = &_x; Mark(2); }
pub fn referred_statement() { let _t = Mark(1); let _r = &_t; Mark(2); }
pub fn referred_group() { let _t = Mark(1); let _r = &_t; (&_t, &Mark(2)); }
pub fn number_extended() { let _n = 1; let _r = &Mark(2); Mark(3); }
pub fn kept_again() { let mut _x = ManuallyDrop::new(Mark(1)); Mark(2); _x = ManuallyDrop::new(Mark(3)); Mark(4); }
pub fn slot_extended() { let _u = Slot { one: ManuallyDrop::new(Mark(1)) }; let _r = &Mark(2); (Mark(3), Mark(4)); }
pub fn half_grouped() { let _h = Half { kept: ManuallyDrop::new(Mark(1)), own: Mark(2) }; (&Mark(3), &Mark(4)); }
pub fn part_moved() { let _x = (Mark(1), Mark(2)).0; let _y = _x; }
pub fn late_part() { let _y; let _x = (Mark(1), Mark(2)).1; _y = _x; }
pub fn kept_matched() { let _x = ManuallyDrop::new(Mark(1)); match _x { _ => { let _b = Mark(2); } }; }
pub fn all_leaving(_a: Mark) { let _x = ManuallyDrop::new(Mark(1)); let _n = 2; let _t = Mark(3); let _q = &_t; let _r = &Mark(4); { Mark(5); return; }; }
pub fn kept_unfinished(_a: Mark) { let _x = ManuallyDrop::new(Mark(1)); (Mark(2), return); }
pub fn parts_between() { let _v = (Mark(1), Mark(2)); Mark(3); let (_b, ref _r) = _v; Mark(4); }
pub fn arm_grouped() { let _v = (Mark(1), Mark(2)); (match _v { (_a, _) => {} }, &Mark(3)); let _b = Mark(4); }
pub fn arm_statement() { let _v = (Mark(1), Mark(2)); match _v { (_a, ref _r) => { Mark(3); } }; Mark(4); }
pub fn update_statement() { let _p = Pair { left: Mark(1), right: Mark(2) }; Pair { left: Mark(3), .._p }; Mark(4); }
pub fn update_taken() { let _p = Pair { left: Mark(1), right: Mark(2) }; let _x = Pair { left: Mark(3), .._p }.right; let _y = Mark(4); }
pub fn update_extended() { let _p = Pair { left: Mark(1), right: Mark(2) }; let _r = &Pair { left: Mark(3), .._p }; Mark(4); }
pub fn kept_unnamed() { ManuallyDrop::new(Mark(1)); Mark(2); }
pub fn kept_grouped() { (&ManuallyDrop::new(Mark(1)), &Mark(2)); }
pub fn kept_in_reference() { let _x = ManuallyDrop::new(Mark(1)); let _r = (&_x, &Mark(2)); }
pub fn beside_kept() { let _x = (ManuallyDrop::new(Mark(1)), Mark(2)).0; Mark(3); }
pub fn slot_unnamed() { Slot { one: ManuallyDrop::new(Mark(1)) }; Mark(2); }
pub fn kept_reference() { let _x = ManuallyDrop::new(Mark(1)); &_x; Mark(2); }
pub fn part_borrowed() { let _v = (Mark(1), Mark(2)); let _r = &_v.0; Mark(3); }
"#;

/// The releases on the normal path, as in the tests of the unnamed values.
const CLOSED: [(&str, &[&str]); 19] = [
    ("kept_statement", &["Mark(2) after Mark(2)", "_b"]),
    ("kept_borrowed", &["Mark(2) after Mark(2)"]),
    ("referred_statement", &["Mark(2) after Mark(2)", "_t"]),
    ("referred_group", &["Mark(2) after (&_t, &Mark(2))", "_t"]),
    ("number_extended", &["Mark(3) after Mark(3)", "Mark(2)"]),
    (
        "kept_again",
        &["Mark(2) after Mark(2)", "Mark(4) after Mark(4)"],
    ),
    (
        "slot_extended",
        &[
            "(Mark(3), Mark(4)).0 after (Mark(3), Mark(4))",
            "(Mark(3), Mark(4)).1 after (Mark(3), Mark(4))",
            "Mark(2)",
        ],
    ),
    (
        "half_grouped",
        &[
            "Mark(4) after (&Mark(3), &Mark(4))",
            "Mark(3) after (&Mark(3), &Mark(4))",
            "_h.own",
        ],
    ),
    (
        "part_moved",
        &["(Mark(1), Mark(2)).1 after (Mark(1), Mark(2)).0", "_y"],
    ),
    (
        "late_part",
        &["(Mark(1), Mark(2)).0 after (Mark(1), Mark(2)).1", "_y"],
    ),
    ("kept_matched", &["_b"]),
    (
        "all_leaving",
        &["Mark(5) after Mark(5)", "Mark(4)", "_t", "_a"],
    ),
    ("kept_unfinished", &["Mark(2)", "_a"]),
    (
        "parts_between",
        &[
            "Mark(3) after Mark(3)",
            "Mark(4) after Mark(4)",
            "_b",
            "_v.1",
        ],
    ),
    (
        "arm_grouped",
        &[
            "_a",
            "Mark(3) after (match _v { (_a, _) => {} }, &Mark(3))",
            "_b",
            "_v.1",
        ],
    ),
    (
        "arm_statement",
        &[
            "Mark(3) after Mark(3)",
            "_a",
            "Mark(4) after Mark(4)",
            "_v.1",
        ],
    ),
    (
        "update_statement",
        &[
            "Pair { left: Mark(3), .._p }.left after Pair { left: Mark(3), .._p }",
            "Pair { left: Mark(3), .._p }.right after Pair { left: Mark(3), .._p }",
            "Mark(4) after Mark(4)",
            "_p.left",
        ],
    ),
    (
        "update_taken",
        &[
            "Pair { left: Mark(3), .._p }.left after Pair { left: Mark(3), .._p }.right",
            "_y",
            "_x",
            "_p.left",
        ],
    ),
    (
        "update_extended",
        &[
            "Mark(4) after Mark(4)",
            "Pair { left: Mark(3), .._p }.left",
            "Pair { left: Mark(3), .._p }.right",
            "_p.left",
        ],
    ),
];

/// An unnamed kept value, a reference into a named value, and a kept part of an unnamed value.
const OPEN: [&str; 7] = [
    "kept_unnamed",
    "kept_grouped",
    "kept_in_reference",
    "beside_kept",
    "slot_unnamed",
    "kept_reference",
    "part_borrowed",
];

fn check(documents: &[Value], (name, expected): (&str, &[&str])) {
    let unit = &documents[0]["unit"];
    let returning = ["all_leaving", "kept_unfinished"].contains(&name);
    let found = schedule(SOURCE, (unit, function(documents, name)), returning);
    assert_eq!(found, expected, "{name}");
}

#[test]
fn forms_that_share_a_body_keep_their_releases() {
    for dir in [one_crate(SOURCE), edition_2024(SOURCE)] {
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
}

#[test]
fn optimized_forms_that_share_a_body_are_exact_or_absent() {
    for flag in ["-Copt-level=2", "-Zmir-opt-level=3"] {
        for documents in rebuilt(&edition_2024(SOURCE), flag) {
            for row in CLOSED
                .into_iter()
                .filter(|row| scheduled(&documents, row.0))
            {
                check(&documents, row);
            }
            for name in OPEN {
                unscheduled(&documents, name);
            }
        }
    }
}
