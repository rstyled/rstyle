//! An assignment that takes a tuple apart has regions of its own. An unnamed value in its
//! tuple ends before any target is written, and one that it extends ends right after the
//! targets. An assignment to one place has neither, so its unnamed values stay until the
//! statement around it ends. At most the first target gets an owner here, and nothing
//! below depends on the order of the other writes.
use super::super::super::rstyle;
use super::super::assignments::path;
use super::super::{Value, captured_and_emitted, find, function, one_crate, parsed};
use super::super::{patterns::rebuilt, patterns::scheduled, patterns::unscheduled};
use super::{calls::nameless, calls::schedule, calls::text, edition_2024};
use std::path::Path;

const SOURCE: &str = r#"
use std::mem::ManuallyDrop;
pub struct Mark(pub u16);
impl Drop for Mark { fn drop(&mut self) {} }
pub struct Named { pub one: Mark, pub two: u16 }
pub struct Couple(pub Mark, pub u16);
macro_rules! put { ($a:ident, $b:ident) => { ($a, $b) = (Mark(2), Mark(1).0) } }

pub fn number() { let mut _x = Mark(5); let _y; (_x, _y) = (Mark(2), Mark(1).0); }
pub fn number_basic() { let mut _x = Mark(5); let _y; (_x = Mark(2), _y = Mark(1).0); }
pub fn number_inside() { let _x; ((_x,) = (Mark(1).0,), Mark(2).0); }
pub fn number_inside_basic() { let _x; (_x = Mark(1).0, Mark(2).0); }
pub fn extended() { let mut _x = Mark(5); let _y; (_x, _y) = (Mark(2), &Mark(1)); Mark(3); }
pub fn extended_basic() { let mut _x = Mark(5); let _y; (_x = Mark(2), _y = &Mark(1)); Mark(3); }
pub fn extended_inside() { let mut _x = Mark(5); let _y; ((_x, _y) = (Mark(2), &Mark(1)), Mark(3).0); }
pub fn extended_inside_basic() { let mut _x = Mark(5); let _y; ((_x = Mark(2), _y = &Mark(1)), Mark(3).0); }
pub fn both() { let mut _x = Mark(5); let _y; let _z; (_x, _y, _z) = (Mark(2), Mark(1).0, &Mark(4)); }
pub fn unowned() { let _x; let _y; (_x, _y) = (Mark(1).0, &Mark(2)); Mark(3); }
pub fn single() { let mut _x = Mark(5); (_x,) = (Mark(2),); }
pub fn late() { let _x; let _y; (_x, _y) = (Mark(2), Mark(1).0); Mark(3); }
pub fn moved_out() { let mut _x = Mark(5); let _o = _x; let _y; (_x, _y) = (Mark(2), Mark(1).0); }
pub fn parameter(mut _x: Mark) { let _y; (_x, _y) = (Mark(2), Mark(1).0); }
pub fn twice() { let mut _x = Mark(5); let mut _y; (_x, _y) = (Mark(2), Mark(1).0); (_x, _y) = (Mark(4), Mark(3).0); }
pub fn deeper() { let mut _x = Mark(5); let _y; (_x, _y) = (Mark(2), (Mark(1).0, Mark(3).0)); }
pub fn after_another() { let mut _x = Mark(5); let _y; (Mark(3).0, (_x, _y) = (Mark(2), Mark(1).0)); }
pub fn arm() { let mut _x = Mark(5); let _y; match Mark(4).0 { _ => { (_x, _y) = (Mark(2), Mark(1).0); } }; }
pub fn arm_extended() { let mut _x = Mark(5); match Mark(4).0 { _ => { let _y; (_x, _y) = (Mark(2), &Mark(1)); let _b = Mark(3); } }; }
pub fn leaving(_a: Mark) { let mut _x = Mark(5); { let _y; (_x, _y) = (Mark(2), &Mark(1)); return; }; }
pub fn tail() { let mut _x = Mark(5); let _y; let _z; (_x, _y, _z) = (Mark(2), { Mark(1).0 }, Mark(3).0); }

pub fn two_owners() { let mut _x = Mark(5); let mut _y = Mark(6); (_x, _y) = (Mark(2), Mark(1)); }
pub fn owner_second() { let _x; let mut _y = Mark(5); (_x, _y) = (Mark(1).0, Mark(2)); }
pub fn exchanged() { let mut _x = Mark(5); let mut _y = Mark(6); (_x, _y) = (_y, _x); }
pub fn from_name() { let _o = Mark(2); let mut _x = Mark(5); let _y; (_x, _y) = (_o, Mark(1).0); }
pub fn literal() { let mut _x = Mark(5); let _y; (_x, _y) = (Mark(2), 7); }
pub fn from_variable() { let _t = (Mark(2), 1); let mut _x = Mark(5); let _y; (_x, _y) = _t; }
pub fn from_block() { let mut _x = Mark(5); let _y; (_x, _y) = { (Mark(2), Mark(1).0) }; }
pub fn nested() { let mut _x = Mark(5); let _y; ((_x,), _y) = ((Mark(2),), Mark(1).0); }
pub fn named() { let mut _x = Mark(5); let _y; Named { one: _x, two: _y } = Named { one: Mark(2), two: Mark(1).0 }; }
pub fn numbered() { let mut _x = Mark(5); let _y; Couple(_x, _y) = Couple(Mark(2), Mark(1).0); }
pub fn elements() { let _x; let _y; [_x, _y] = [Mark(1).0, Mark(2).0]; Mark(3); }
pub fn wildcard() { let mut _x = Mark(5); (_x, _) = (Mark(2), Mark(1).0); }
pub fn rest() { let mut _x = Mark(5); (_x, ..) = (Mark(2), Mark(1).0); }
pub fn part() { let mut _p = (Mark(5), Mark(6)); let _y; (_p.0, _y) = (Mark(2), Mark(1).0); }
pub fn behind() { let mut _n = 1; let _r = &mut _n; (*_r,) = (Mark(1).0,); Mark(2); }
pub fn pair() { let mut _x = (Mark(5), Mark(6)); let _y; (_x, _y) = ((Mark(2), Mark(3)), Mark(1).0); }
pub fn kept() { let mut _x = ManuallyDrop::new(Mark(5)); let _y; (_x, _y) = (ManuallyDrop::new(Mark(2)), Mark(1).0); }
pub fn condition() { let mut _x = Mark(5); let _y; if { (_x, _y) = (Mark(2), Mark(1).0); true } {} }
pub fn unfinished() { let mut _x = Mark(5); let mut _y = Mark(1).0; (_x, _y) = (Mark(2), return); }
pub fn generated() { let mut _x = Mark(5); let _y; put!(_x, _y); }
pub fn own_tail() { let mut _x = Mark(5); let _y; (_x, _y) = (Mark(2), Mark(1).0) }
pub fn basic_statement() { let _x; _x = Mark(1).0; Mark(2); }
"#;

type Row = (&'static str, &'static [&'static str]);

/// The releases on the normal path, as in the tests of the unnamed values.
const CLOSED: [Row; 20] = [
    (
        "number",
        &["Mark(1) after (Mark(2), Mark(1).0)", "=_x", "_x"],
    ),
    (
        "number_basic",
        &["=_x", "Mark(1) after (_x = Mark(2), _y = Mark(1).0)", "_x"],
    ),
    (
        "number_inside",
        &[
            "Mark(1) after (Mark(1).0,)",
            "Mark(2) after ((_x,) = (Mark(1).0,), Mark(2).0)",
        ],
    ),
    (
        "number_inside_basic",
        &[
            "Mark(2) after (_x = Mark(1).0, Mark(2).0)",
            "Mark(1) after (_x = Mark(1).0, Mark(2).0)",
        ],
    ),
    (
        "extended",
        &[
            "=_x",
            "Mark(1) after (_x, _y) = (Mark(2), &Mark(1))",
            "Mark(3) after Mark(3)",
            "_x",
        ],
    ),
    (
        "extended_basic",
        &[
            "=_x",
            "Mark(1) after (_x = Mark(2), _y = &Mark(1))",
            "Mark(3) after Mark(3)",
            "_x",
        ],
    ),
    (
        "extended_inside",
        &[
            "=_x",
            "Mark(1) after (_x, _y) = (Mark(2), &Mark(1))",
            "Mark(3) after ((_x, _y) = (Mark(2), &Mark(1)), Mark(3).0)",
            "_x",
        ],
    ),
    (
        "extended_inside_basic",
        &[
            "=_x",
            "Mark(3) after ((_x = Mark(2), _y = &Mark(1)), Mark(3).0)",
            "Mark(1) after ((_x = Mark(2), _y = &Mark(1)), Mark(3).0)",
            "_x",
        ],
    ),
    (
        "both",
        &[
            "Mark(1) after (Mark(2), Mark(1).0, &Mark(4))",
            "=_x",
            "Mark(4) after (_x, _y, _z) = (Mark(2), Mark(1).0, &Mark(4))",
            "_x",
        ],
    ),
    (
        "unowned",
        &[
            "Mark(1) after (Mark(1).0, &Mark(2))",
            "Mark(2) after (_x, _y) = (Mark(1).0, &Mark(2))",
            "Mark(3) after Mark(3)",
        ],
    ),
    ("single", &["=_x", "_x"]),
    (
        "late",
        &[
            "Mark(1) after (Mark(2), Mark(1).0)",
            "Mark(3) after Mark(3)",
            "_x",
        ],
    ),
    (
        "moved_out",
        &["Mark(1) after (Mark(2), Mark(1).0)", "_o", "_x"],
    ),
    (
        "parameter",
        &["Mark(1) after (Mark(2), Mark(1).0)", "=_x", "_x"],
    ),
    (
        "twice",
        &[
            "Mark(1) after (Mark(2), Mark(1).0)",
            "=_x",
            "Mark(3) after (Mark(4), Mark(3).0)",
            "=_x",
            "_x",
        ],
    ),
    (
        "deeper",
        &[
            "Mark(3) after (Mark(2), (Mark(1).0, Mark(3).0))",
            "Mark(1) after (Mark(2), (Mark(1).0, Mark(3).0))",
            "=_x",
            "_x",
        ],
    ),
    (
        "after_another",
        &[
            "Mark(1) after (Mark(2), Mark(1).0)",
            "=_x",
            "Mark(3) after (Mark(3).0, (_x, _y) = (Mark(2), Mark(1).0))",
            "_x",
        ],
    ),
    (
        "arm",
        &[
            "Mark(1) after (Mark(2), Mark(1).0)",
            "=_x",
            "Mark(4) after match Mark(4).0 { _ => { (_x, _y) = (Mark(2), Mark(1).0); } }",
            "_x",
        ],
    ),
    (
        "arm_extended",
        &[
            "=_x",
            "Mark(1) after (_x, _y) = (Mark(2), &Mark(1))",
            "_b",
            "Mark(4) after match Mark(4).0 { _ => { let _y; (_x, _y) = (Mark(2), &Mark(1)); let _b = Mark(3); } }",
            "_x",
        ],
    ),
    (
        "leaving",
        &[
            "=_x",
            "Mark(1) after (_x, _y) = (Mark(2), &Mark(1))",
            "_x",
            "_a",
        ],
    ),
];

/// The tail of a block in the tuple ends its own values only since edition 2024. Before
/// that a function with such a block gets no release.
const TAIL: Row = (
    "tail",
    &[
        "Mark(1) after Mark(1).0",
        "Mark(3) after (Mark(2), { Mark(1).0 }, Mark(3).0)",
        "=_x",
        "_x",
    ],
);

/// With an owner in any target but the first, the order of the writes would show. The
/// others have another form of target, value or statement.
const OPEN: [&str; 22] = [
    "two_owners",
    "owner_second",
    "exchanged",
    "from_name",
    "literal",
    "from_variable",
    "from_block",
    "nested",
    "named",
    "numbered",
    "elements",
    "wildcard",
    "rest",
    "part",
    "behind",
    "pair",
    "kept",
    "condition",
    "unfinished",
    "generated",
    "own_tail",
    "basic_statement",
];

/// The unnamed values, with their user and the kind of the node whose end releases them.
/// The compiler makes the `let`. The node of the assignment is also the block around it.
const REGIONS: [(&str, &[[&str; 3]]); 2] = [
    (
        "both",
        &[
            ["Mark(1)", "field_access", "local_declaration"],
            ["Mark(4)", "reference", "assignment"],
        ],
    ),
    (
        "unowned",
        &[
            ["Mark(1)", "field_access", "local_declaration"],
            ["Mark(2)", "reference", "assignment"],
            ["Mark(3)", "", "expression_statement"],
        ],
    ),
];

/// The regions of the unnamed values. A `let` among them is one that no program wrote.
fn check_regions(documents: &[Value]) {
    for (name, expected) in REGIONS {
        let body = function(documents, name);
        assert_eq!(nameless(SOURCE, body), expected, "{name}");
        let symbols = body["symbols"].as_array().unwrap().iter();
        for symbol in symbols.filter(|symbol| symbol["name"] == "_") {
            let end = find(&body["nodes"], "id", &symbol["scope"]);
            let made = end["kind"] == "local_declaration";
            assert_eq!(end["synthetic"] == true, made, "{name}: {end}");
        }
    }
}

/// The release of the old value comes after all children that the assignment has without
/// it. It runs after the value and before the pattern of the targets.
fn check_replacements(documents: &[Value], name: &str, expected: usize) {
    let body = function(documents, name);
    let steps = path(body, name == "leaving");
    let at = |id: &Value| steps.iter().position(|step| &step["id"] == id).unwrap();
    let node = |id: &Value| find(&body["nodes"], "id", id);
    let mut found = 0;
    for assignment in steps.iter().filter(|step| step["kind"] == "assignment") {
        let children = assignment["children"].as_array().unwrap().as_slice();
        let [target, value, lowering @ .., last] = children else {
            continue;
        };
        if node(last)["original_kind"] != "scope_call" {
            continue;
        }
        found += 1;
        assert!(lowering.iter().all(|id| node(id)["synthetic"] == true));
        let order = [value, last, target, &assignment["id"]].map(at);
        assert!(order.is_sorted(), "{name}: {order:?}");
        let leaves = node(target)["children"].as_array().unwrap();
        let mut previous = at(last);
        for leaf in leaves {
            let write = at(leaf);
            assert!(previous < write && write < at(target), "{name}: {leaf}");
            previous = write;
        }
    }
    assert_eq!(found, expected, "{name}");
}

/// The nodes whose writes the core lets reach each release, in the order of `CLOSED`.
const REACHING: [Row; 3] = [
    ("number", &["Mark(1)", "mut _x", "_x"]),
    ("extended_inside", &["mut _x", "Mark(1)", "Mark(3)", "_x"]),
    ("twice", &["Mark(1)", "mut _x", "Mark(3)", "_x", "_x"]),
];

/// Repeated targets can have the same text. Identify the last write by node ID.
fn last_write<'a>(body: &'a Value, steps: &[&Value], receiver: &Value) -> &'a Value {
    let accesses = &body["accesses"];
    let symbol = &find(accesses, "node", receiver)["symbol"];
    let at = steps
        .iter()
        .position(|step| &step["id"] == receiver)
        .unwrap();
    let writes = accesses.as_array().unwrap().iter();
    let writes = writes.filter(|row| row["mode"] == "write" && &row["symbol"] == symbol);
    let order = |row: &Value| {
        steps[..at]
            .iter()
            .position(|step| step["id"] == row["node"])
    };
    writes
        .filter_map(|row| order(row).map(|index| (index, &row["node"])))
        .max_by_key(|(index, _)| *index)
        .unwrap()
        .1
}

fn check_reaching(root: &Path, document: &str) {
    let done = rstyle(root, &["--format", "json", "cpg", "flow", document]);
    assert_eq!(done.status.code(), Some(0), "{done:?}");
    let report: Value = serde_json::from_slice(&done.stdout).unwrap();
    let documents = parsed(&[document.to_owned()]);
    for (name, expected) in REACHING {
        let body = function(&documents, name);
        let row = find(&report["functions"], "name", &body["name"]);
        let edges = row["flow"]["data"].as_array().unwrap();
        let steps = path(body, false);
        let found: Vec<_> = steps
            .iter()
            .filter(|step| step["original_kind"] == "scope_call")
            .map(|call| {
                let receiver = call["children"].as_array().unwrap().last().unwrap();
                let into = edges.iter().filter(|edge| &edge["target"] == receiver);
                let sources: Vec<_> = into.map(|edge| &edge["source"]).collect();
                assert_eq!(
                    sources,
                    [last_write(body, &steps, receiver)],
                    "{name}: {call}"
                );
                text(SOURCE, find(&body["nodes"], "id", sources[0]))
            })
            .collect();
        assert_eq!(found, expected, "{name}");
    }
}

fn check(documents: &[Value], (name, expected): Row) {
    let unit = &documents[0]["unit"];
    let found = schedule(SOURCE, (unit, function(documents, name)), name == "leaving");
    assert_eq!(found, expected, "{name}");
    let replaced = expected.iter().filter(|text| text.starts_with('='));
    check_replacements(documents, name, replaced.count());
}

fn check_open(documents: &[Value]) {
    for name in OPEN {
        unscheduled(documents, name);
    }
}

#[test]
fn a_destructuring_assignment_ends_its_own_unnamed_values() {
    for (dir, tail) in [(one_crate(SOURCE), false), (edition_2024(SOURCE), true)] {
        let (_, captured, emitted) = captured_and_emitted(dir.path());
        check_reaching(dir.path(), &emitted[0]);
        for documents in [parsed(&captured), parsed(&emitted)] {
            for row in CLOSED {
                check(&documents, row);
            }
            check_regions(&documents);
            check_open(&documents);
            if tail {
                check(&documents, TAIL);
            } else {
                unscheduled(&documents, TAIL.0);
            }
        }
    }
}

/// See the test of the other unnamed values: optimized bodies have no call today.
#[test]
fn optimized_destructuring_assignments_are_exact_or_absent() {
    for flag in ["-Copt-level=2", "-Zmir-opt-level=3"] {
        for documents in rebuilt(&edition_2024(SOURCE), flag) {
            let closed = CLOSED.into_iter().chain([TAIL]);
            for row in closed.filter(|row| scheduled(&documents, row.0)) {
                check(&documents, row);
            }
            check_open(&documents);
        }
    }
}
