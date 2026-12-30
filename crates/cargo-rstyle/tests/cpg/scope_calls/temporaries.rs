//! A value without a name is released where the compiler ends its region: with its
//! statement, with the tail of a block, or with the block that a `let` extends it to.
//! The call wraps the expression that ends there, and its receiver comes last.
mod calls;
mod destructured;
mod joined;

use super::{Value, captured_and_emitted, function, one_crate, parsed};
use super::{patterns::rebuilt, patterns::scheduled, patterns::unscheduled};
use calls::{nameless, schedule};
use tempfile::TempDir;

const SOURCE: &str = r#"
pub struct Mark(pub u16);
impl Drop for Mark { fn drop(&mut self) {} }
impl Mark { pub fn look(&self) {} }
pub struct Pair { pub left: Mark, pub right: Mark }
pub struct Couple(pub Mark, pub Mark);
pub struct Shell { pub inner: Mark }
impl Drop for Shell { fn drop(&mut self) {} }
#[repr(C, packed)]
pub struct Tight { pub one: Mark }
#[repr(C, packed)]
pub struct Whole { pub one: Mark, pub two: Mark }
pub struct Wrap<T>(pub T);
impl<T> Drop for Wrap<T> { fn drop(&mut self) {} }
pub fn look(_m: &Mark) {}
macro_rules! twice { ($($t:tt)*) => { $($t)* $($t)* } }

pub fn temporary(_a: Mark) { Mark(10); }
pub fn between() { let _a = Mark(1); Mark(2); let _c = Mark(3); }
pub fn after_assignment() { let mut _x = Mark(1); _x = Mark(2); Mark(3); }
pub fn grouped() { (&Mark(1), &Mark(2)); }
pub fn tuple() { (Mark(1), Mark(2)); }
pub fn own_first() { Shell { inner: Mark(1) }; }
pub fn read() { Mark(1).0; }
pub fn shared() { &Mark(1); Mark(2); }
pub fn exclusive() { &mut Mark(1); Mark(2); }
pub fn exclusive_name() { let mut _t = Mark(1); &mut _t; Mark(2); }

pub fn number() { let _n = Mark(1).0; Mark(2); }
pub fn number_behind() { let _n = (**&&Mark(1)).0; Mark(2); }
pub fn number_in_array() { let _n = [Mark(1), Mark(2)][0].0; Mark(3); }
pub fn part_taken() { let _x = (Mark(1), Mark(2)).0; Mark(3); }
pub fn field_taken() { let _x = Pair { left: Mark(1), right: Mark(2) }.right; Mark(3); }
pub fn member_taken() { let _x = Couple(Mark(1), Mark(2)).0; }
pub fn tight_taken() { let _x = Tight { one: Mark(1) }.one; Mark(2); }

pub fn extended() { let _r = &Mark(1); Mark(2); }
pub fn extended_twice() { let _r = &&Mark(1); Mark(2); }
pub fn extended_field() { let _r = &Pair { left: Mark(1), right: Mark(2) }.left.0; Mark(3); }
pub fn extended_element() { let _r = &[Mark(1), Mark(2)][0].0; Mark(3); }
pub fn extended_tail() { let _r = { &Mark(1) }; Mark(2); }
pub fn extended_inside() { { let _r = &Mark(1); Mark(2); }; Mark(3); }
pub fn extended_leaving(_a: Mark) { let _r = &Mark(1); { Mark(2); return; }; }
pub fn constant() { let _r = &7; Mark(1); }

pub fn matched() { match Mark(1) { Mark(_n) => { let _b = Mark(2); } }; Mark(3); }
pub fn matched_inside() { (match Mark(1).0 { _ => { let _b = Mark(2); } }, &Mark(3)); }
pub fn unfinished(_a: Mark) { (Mark(1), Mark(2), return); }
pub fn unfinished_deeper() { (Mark(1), (Mark(2), return)); }
pub fn unfinished_early() { (Mark(1), return, Mark(2)); }

pub fn tail() { (&Mark(1), { Mark(2).0 }, &Mark(3)); }
pub fn tail_number() { let _n = { Mark(1).0 }; Mark(2); }
pub fn tail_matched() { match { Mark(1).0 } { _ => { let _b = Mark(2); } }; }

pub fn generic() { Wrap(1u8); Mark(2); }
pub fn tight() { Tight { one: Mark(1) }; Mark(2); }
pub fn tight_half() { let _x = Whole { one: Mark(1), two: Mark(2) }.one; Mark(3); }
pub fn tight_borrowed() { let _r = &Tight { one: Mark(1) }; Mark(2); }
pub fn argument() { look(&Mark(1)); Mark(2); }
pub fn given() { drop(Mark(1)); Mark(2); }
pub fn method() { Mark(1).look(); Mark(2); }
pub fn wildcard() { let _ = Mark(1); Mark(2); }
pub fn lazy() { let _b = Mark(1).0 == 1 && Mark(2).0 == 2; Mark(3); }
pub fn condition() { if Mark(1).0 == 1 { let _b = Mark(2); }; }
pub fn arms() { match Mark(1).0 { 1 => { let _b = Mark(2); } _ => {} }; Mark(3); }
pub fn guard() { match Mark(1).0 { _ if Mark(2).0 == 2 => {} _ => {} }; Mark(3); }
pub fn leaving_arm() { match Mark(1).0 { _ => { return; } }; }
pub fn if_let() { if let 1 = Mark(1).0 { let _a = Mark(2); } else { let _b = Mark(3); }; }
pub fn let_else() { let 1 = Mark(1).0 else { return; }; Mark(2); }
pub fn looping() { loop { Mark(1); break; } Mark(2); }
pub fn own_tail() { let _a = Mark(1); match Mark(2) { _ => { let _b = Mark(3); } } }
pub fn number_copied() { let _n = Mark(1).0; let _m = _n; Mark(2); }
pub fn number_given() { let _n = 1; Mark(_n); Mark(2); }
pub fn number_assigned() { let mut _n = Mark(1).0; _n = Mark(2).0; }
pub fn written_through() { let _r = &mut Mark(1); _r.0 = 2; }
pub fn split() { let (_a, _r) = (Mark(1), &Mark(2)); Mark(3); }
pub fn written_twice() { twice! { Mark(1); } }
"#;

/// The releases on the normal path. `after` gives the expression that a call wraps.
const ENDED: [(&str, bool, &[&str]); 29] = [
    ("temporary", false, &["Mark(10) after Mark(10)", "_a"]),
    ("between", false, &["Mark(2) after Mark(2)", "_c", "_a"]),
    (
        "after_assignment",
        false,
        &["=_x", "Mark(3) after Mark(3)", "_x"],
    ),
    (
        "grouped",
        false,
        &[
            "Mark(2) after (&Mark(1), &Mark(2))",
            "Mark(1) after (&Mark(1), &Mark(2))",
        ],
    ),
    (
        "tuple",
        false,
        &[
            "(Mark(1), Mark(2)).0 after (Mark(1), Mark(2))",
            "(Mark(1), Mark(2)).1 after (Mark(1), Mark(2))",
        ],
    ),
    (
        "own_first",
        false,
        &[
            "Shell { inner: Mark(1) } after Shell { inner: Mark(1) }",
            "Shell { inner: Mark(1) }.inner after Shell { inner: Mark(1) }",
        ],
    ),
    ("read", false, &["Mark(1) after Mark(1).0"]),
    (
        "shared",
        false,
        &["Mark(1) after &Mark(1)", "Mark(2) after Mark(2)"],
    ),
    (
        "exclusive",
        false,
        &["Mark(1) after &mut Mark(1)", "Mark(2) after Mark(2)"],
    ),
    ("exclusive_name", false, &["Mark(2) after Mark(2)", "_t"]),
    (
        "number",
        false,
        &["Mark(1) after Mark(1).0", "Mark(2) after Mark(2)"],
    ),
    (
        "number_behind",
        false,
        &["Mark(1) after (**&&Mark(1)).0", "Mark(2) after Mark(2)"],
    ),
    (
        "number_in_array",
        false,
        &[
            "[Mark(1), Mark(2)][0] after [Mark(1), Mark(2)][0].0",
            "[Mark(1), Mark(2)][1] after [Mark(1), Mark(2)][0].0",
            "Mark(3) after Mark(3)",
        ],
    ),
    (
        "part_taken",
        false,
        &[
            "(Mark(1), Mark(2)).1 after (Mark(1), Mark(2)).0",
            "Mark(3) after Mark(3)",
            "_x",
        ],
    ),
    (
        "field_taken",
        false,
        &[
            "Pair { left: Mark(1), right: Mark(2) }.left after Pair { left: Mark(1), right: Mark(2) }.right",
            "Mark(3) after Mark(3)",
            "_x",
        ],
    ),
    (
        "member_taken",
        false,
        &[
            "Couple(Mark(1), Mark(2)).1 after Couple(Mark(1), Mark(2)).0",
            "_x",
        ],
    ),
    ("tight_taken", false, &["Mark(2) after Mark(2)", "_x"]),
    ("extended", false, &["Mark(2) after Mark(2)", "Mark(1)"]),
    (
        "extended_twice",
        false,
        &["Mark(2) after Mark(2)", "Mark(1)"],
    ),
    (
        "extended_field",
        false,
        &[
            "Mark(3) after Mark(3)",
            "Pair { left: Mark(1), right: Mark(2) }.left",
            "Pair { left: Mark(1), right: Mark(2) }.right",
        ],
    ),
    (
        "extended_element",
        false,
        &[
            "Mark(3) after Mark(3)",
            "[Mark(1), Mark(2)][0]",
            "[Mark(1), Mark(2)][1]",
        ],
    ),
    (
        "extended_inside",
        false,
        &["Mark(2) after Mark(2)", "Mark(1)", "Mark(3) after Mark(3)"],
    ),
    (
        "extended_leaving",
        true,
        &["Mark(2) after Mark(2)", "Mark(1)", "_a"],
    ),
    ("constant", false, &["Mark(1) after Mark(1)"]),
    (
        "matched",
        false,
        &[
            "_b",
            "Mark(1) after match Mark(1) { Mark(_n) => { let _b = Mark(2); } }",
            "Mark(3) after Mark(3)",
        ],
    ),
    (
        "matched_inside",
        false,
        &[
            "_b",
            "Mark(3) after (match Mark(1).0 { _ => { let _b = Mark(2); } }, &Mark(3))",
            "Mark(1) after (match Mark(1).0 { _ => { let _b = Mark(2); } }, &Mark(3))",
        ],
    ),
    ("unfinished", true, &["Mark(2)", "Mark(1)", "_a"]),
    ("unfinished_deeper", true, &["Mark(2)", "Mark(1)"]),
    ("unfinished_early", true, &["Mark(1)"]),
];

/// The tail of a block ends its own values only since edition 2024. Before that a
/// function with such a block gets no release.
const TAILS: [(&str, bool, &[&str]); 4] = [
    (
        "extended_tail",
        false,
        &["Mark(2) after Mark(2)", "Mark(1)"],
    ),
    (
        "tail",
        false,
        &[
            "Mark(2) after Mark(2).0",
            "Mark(3) after (&Mark(1), { Mark(2).0 }, &Mark(3))",
            "Mark(1) after (&Mark(1), { Mark(2).0 }, &Mark(3))",
        ],
    ),
    (
        "tail_number",
        false,
        &["Mark(1) after Mark(1).0", "Mark(2) after Mark(2)"],
    ),
    ("tail_matched", false, &["Mark(1) after Mark(1).0", "_b"]),
];

/// Every value and step must have its closed form, and each value a place of its own in
/// the source. A macro that writes its tokens twice makes two values at one place.
const OPEN: [&str; 23] = [
    "generic",
    "tight",
    "tight_half",
    "tight_borrowed",
    "argument",
    "given",
    "method",
    "wildcard",
    "lazy",
    "condition",
    "arms",
    "guard",
    "leaving_arm",
    "if_let",
    "let_else",
    "looping",
    "own_tail",
    "number_copied",
    "number_given",
    "number_assigned",
    "written_through",
    "split",
    "written_twice",
];

/// The unnamed values of a function, each with the kind of the node that uses its
/// place, if any does, and of the node whose end releases it.
const NAMELESS: [(&str, &[[&str; 3]]); 7] = [
    ("temporary", &[["Mark(10)", "", "expression_statement"]]),
    (
        "number_behind",
        &[
            ["Mark(1)", "reference", "local_declaration"],
            ["&Mark(1)", "reference", "local_declaration"],
            ["&&Mark(1)", "operator", "local_declaration"],
            ["Mark(2)", "", "expression_statement"],
        ],
    ),
    (
        "number_in_array",
        &[
            ["[Mark(1), Mark(2)]", "index_access", "local_declaration"],
            ["Mark(3)", "", "expression_statement"],
        ],
    ),
    (
        "extended_twice",
        &[
            ["Mark(1)", "reference", "block"],
            ["&Mark(1)", "reference", "block"],
            ["Mark(2)", "", "expression_statement"],
        ],
    ),
    ("constant", &[["Mark(1)", "", "expression_statement"]]),
    (
        "matched",
        &[
            ["Mark(1)", "match", "expression_statement"],
            ["Mark(3)", "", "expression_statement"],
        ],
    ),
    (
        "unfinished_deeper",
        &[["Mark(1)", "", "tuple"], ["Mark(2)", "", "tuple"]],
    ),
];

fn check(documents: &[Value], closed: &[(&str, bool, &[&str])]) {
    let unit = &documents[0]["unit"];
    for (name, returning, expected) in closed {
        let body = function(documents, name);
        let found = schedule(SOURCE, (unit, body), *returning);
        assert_eq!(&found, expected, "{name}");
    }
}

fn check_nameless(documents: &[Value]) {
    for (name, expected) in NAMELESS {
        let mut expected = expected.to_vec();
        expected.sort();
        let found = nameless(SOURCE, function(documents, name));
        assert_eq!(found, expected, "{name}");
    }
}

fn edition_2024(source: &str) -> TempDir {
    let dir = one_crate(source);
    let manifest = dir.path().join("Cargo.toml");
    let written = std::fs::read_to_string(&manifest).unwrap();
    assert!(written.contains("2021"));
    std::fs::write(&manifest, written.replace("2021", "2024")).unwrap();
    dir
}

#[test]
fn an_unnamed_value_is_released_where_its_region_ends() {
    for (dir, tails) in [(one_crate(SOURCE), false), (edition_2024(SOURCE), true)] {
        let (_, captured, emitted) = captured_and_emitted(dir.path());
        for documents in [parsed(&captured), parsed(&emitted)] {
            check(&documents, &ENDED);
            check_nameless(&documents);
            for name in OPEN {
                unscheduled(&documents, name);
            }
            if tails {
                check(&documents, &TAILS);
                continue;
            }
            for (name, ..) in TAILS {
                unscheduled(&documents, name);
            }
        }
    }
}

/// Optimized bodies hold each of these values as a constant today, so no function gets
/// a call. If one does, its releases must be exact.
#[test]
fn optimized_unnamed_values_are_released_exactly_or_not_at_all() {
    for flag in ["-Copt-level=2", "-Zmir-opt-level=3"] {
        for documents in rebuilt(&edition_2024(SOURCE), flag) {
            let closed = ENDED.into_iter().chain(TAILS);
            let found: Vec<_> = closed.filter(|at| scheduled(&documents, at.0)).collect();
            check(&documents, &found);
            for name in OPEN {
                unscheduled(&documents, name);
            }
        }
    }
}
