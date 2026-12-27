//! An assignment releases what its target still holds, after its value is
//! evaluated and before the new value moves in. A target that is still empty,
//! or was moved out, releases nothing.
use super::{Value, captured_and_emitted, check_method, find, function, json, parsed, target};
use super::{one_crate, patterns::built_with, patterns::scheduled, patterns::unscheduled};

const SOURCE: &str = r#"
pub struct Mark(pub u16);
impl Drop for Mark { fn drop(&mut self) {} }
pub struct Pair { pub left: Mark, pub right: Mark }
pub fn fake() -> Mark { Mark(1) }

pub fn again() { let mut _x = Mark(1); _x = Mark(2); }
pub fn late() { let _x; _x = Mark(1); }
pub fn later() { let mut _x; _x = Mark(1); _x = Mark(2); }
pub fn waiting() { let _x; let _y = Mark(1); _x = Mark(2); }
pub fn taken() { let mut _x = Mark(1); let _y = Mark(2); _x = _y; }
pub fn refilled() { let mut _x = Mark(1); let _y; _y = _x; _x = Mark(2); }
pub fn rotated() {
    let mut _x = Mark(1);
    let mut _y = Mark(2);
    let _z;
    _z = _x;
    _x = _y;
    _y = _z;
}
pub fn chained() {
    let mut _x = Mark(1);
    let mut _y = Mark(2);
    let _z;
    _z = _x;
    _y = _z;
    _x = _y;
}
pub fn param(mut _a: Mark) { _a = Mark(20); }
pub fn param_taken(mut _a: Mark, _b: Mark) { _a = _b; }
pub fn unwritten(mut _a: Mark) { let mut _b = Mark(1); }
pub fn inner() {
    let mut _x = Mark(1);
    { let _y = Mark(2); _x = _y; };
    { let _z = Mark(3); _x = Mark(4); };
}
pub fn inner_late() { let _x; { _x = Mark(1); }; let _y = Mark(2); }
pub fn leaving() {
    let mut _x = Mark(1);
    { let _y = Mark(2); _x = Mark(3); return; };
}
pub fn part_moved() { let (_a, _b) = (Mark(1), Mark(2)); let _c; _c = _a; }
// rstyle-allow(mutated_targets): every field needs a target of its own
pub fn left_moved() {
    let mut _p = Pair { left: Mark(1), right: Mark(2) };
    let _x;
    _x = _p.left;
    _p.left = Mark(3);
    _p.right = Mark(4);
    let _y;
    _y = _p.left;
    let _z;
    _z = _p.right;
}
// rstyle-allow(mutated_targets): every field needs a target of its own
pub fn right_moved() {
    let mut _p = Pair { left: Mark(1), right: Mark(2) };
    let _x;
    _x = _p.right;
    _p.left = Mark(3);
    _p.right = Mark(4);
    let _y;
    _y = _p.left;
    let _z;
    _z = _p.right;
}
pub fn numbered() {
    let mut _p = (Mark(1), Mark(2));
    _p.1 = Mark(3);
    let _y;
    _y = _p.0;
    let _z;
    _z = _p.1;
}
pub fn param_back(mut _a: Mark, _c: Mark) { let _x = _a; _a = _x; }
pub fn param_seen(mut _a: Mark) { let _r = &_a; _a = Mark(5); }
pub fn itself() { let mut _x = Mark(1); _x = _x; }
pub fn whole_closed() { let _o = Mark(5); let mut _p = (Mark(1), Mark(2)); _p.1 = Mark(3); }
pub fn half_closed() { let _p = (Mark(1), Mark(2)); let _x; _x = _p.0; }
pub fn whole_param(mut _p: (Mark, Mark), _o: Mark) { _p.1 = Mark(3); }
pub fn let_moved() { let mut _x = Mark(1); let _y = _x; _x = Mark(2); }

pub fn let_typed() { let _x: Mark; _x = Mark(1); }
pub fn made() { let mut _x = Mark(1); _x = fake(); }
pub fn blocked() { let mut _x = Mark(1); _x = { Mark(2) }; }
pub fn dropped() { let mut _x = Mark(1); drop(_x); _x = Mark(2); }
pub fn perhaps() { let mut _x = Mark(1); if true { _x = Mark(2); } }
pub fn through() { let mut _x = Mark(1); *&mut _x = Mark(2); }
pub fn payload() { let mut _x = Mark(1); _x.0 = 2; }
pub fn unpacked() { let _a; let _b; (_a, _b) = (Mark(1), Mark(2)); }
pub fn whole_again() { let _o = Mark(5); let mut _p = (Mark(1), Mark(2)); _p = (Mark(3), Mark(4)); }
pub fn deeper() { let _o = Mark(5); let mut _p = ((Mark(1), Mark(2)), Mark(3)); (_p.0).1 = Mark(4); }
pub fn tail() { let mut _x = Mark(1); _x = Mark(2) }
"#;

/// The releases on the normal path. One at an assignment starts with `=`.
const ASSIGNED: [(&str, bool, &[&str]); 25] = [
    ("again", false, &["=_x", "_x"]),
    ("late", false, &["_x"]),
    ("later", false, &["=_x", "_x"]),
    ("waiting", false, &["_y", "_x"]),
    ("taken", false, &["=_x", "_x"]),
    ("refilled", false, &["_y", "_x"]),
    ("rotated", false, &["_y", "_x"]),
    ("chained", false, &["=_y", "_x"]),
    ("param", false, &["=_a", "_a"]),
    ("param_taken", false, &["=_a", "_a"]),
    ("unwritten", false, &["_b", "_a"]),
    ("inner", false, &["=_x", "=_x", "_z", "_x"]),
    ("inner_late", false, &["_y", "_x"]),
    ("leaving", true, &["=_x", "_y", "_x"]),
    ("part_moved", false, &["_c", "_b"]),
    ("left_moved", false, &["=_p.right", "_z", "_y", "_x"]),
    ("right_moved", false, &["=_p.left", "_z", "_y", "_x"]),
    ("numbered", false, &["=_p.1", "_z", "_y"]),
    ("param_back", false, &["_c", "_a"]),
    ("param_seen", false, &["=_a", "_a"]),
    ("itself", false, &["_x"]),
    ("whole_closed", false, &["=_p.1", "_p.0", "_p.1", "_o"]),
    ("half_closed", false, &["_x", "_p.1"]),
    ("whole_param", false, &["=_p.1", "_o", "_p.0", "_p.1"]),
    ("let_moved", false, &["_y", "_x"]),
];

/// Every value, target and step must have its closed form.
const OPEN: [&str; 11] = [
    "let_typed",
    "made",
    "blocked",
    "dropped",
    "perhaps",
    "through",
    "payload",
    "unpacked",
    "whole_again",
    "deeper",
    "tail",
];

/// The name of the root and the steps to a place in it, with each variant.
fn spelled(body: &Value, place: &Value) -> String {
    let children = &place["children"];
    if place["kind"] == "identifier" {
        assert_eq!(children, &json!([]));
        let symbol = find(&body["symbols"], "id", &target(body, place)["id"]);
        assert_eq!(place["type"], symbol["type"]);
        let access = find(&body["accesses"], "node", &place["id"]);
        assert_eq!(access["symbol"], symbol["id"]);
        assert_eq!(access["mode"], "read_write");
        return symbol["name"].as_str().unwrap().to_owned();
    }
    let base = spelled(body, find(&body["nodes"], "id", &children[0]));
    if place["kind"] == "index_access" {
        let index = find(&body["nodes"], "id", &children[1]);
        assert_eq!(index["type"], "type:usize");
        return format!("{base}[{}]", index["value"]["value"].as_str().unwrap());
    }
    assert_eq!(place["kind"], "field_access");
    let id = place["id"].as_str().unwrap();
    let variant = &body["extensions"]["rust:node-observations"][id]["variant"];
    let member = place["member"].as_str().unwrap();
    match variant["name"].as_str() {
        Some(variant) => format!("{base}.{variant}.{member}"),
        None => format!("{base}.{member}"),
    }
}

/// The place that a generated call releases, borrowed as its destructor asks.
pub(super) fn released(unit: &Value, body: &Value, call: &Value) -> String {
    assert_eq!(call["provenance"]["origin"], "desugaring");
    assert_eq!(call["provenance"]["construct"], "scope");
    let callee = find(&body["nodes"], "id", &call["children"][0]);
    let place = find(&body["nodes"], "id", &call["children"][1]);
    check_method(unit, body, call, callee);
    let method = find(&unit["definitions"], "id", &target(body, call)["id"]);
    assert_eq!(method["callable"]["owner_type"], place["type"]);
    let adjustment = json!({
        "kind":"auto_ref", "mode":"exclusive", "target":method["callable"]["receiver"]
    });
    assert_eq!(place["adjustments"], json!([adjustment]));
    spelled(body, place)
}

/// The nodes that run on the only path of a body, in order.
pub(super) fn path(body: &Value, returning: bool) -> Vec<&Value> {
    let edges = &body["cfg"]["edges"];
    let exit = &body["cfg"]["exits"][0]["id"];
    let mut edge = find(edges, "source", &body["cfg"]["entry"]);
    let mut steps = Vec::new();
    while &edge["target"] != exit {
        steps.push(find(&body["nodes"], "id", &edge["target"]));
        assert!(steps.len() <= edges.as_array().unwrap().len());
        edge = find(edges, "source", &edge["target"]);
    }
    assert_eq!(edge["kind"], if returning { "return" } else { "normal" });
    steps
}

/// Whether a program wrote a node, or one that it wraps.
fn written(body: &Value, node: &Value) -> bool {
    let mut children = node["children"].as_array().unwrap().iter();
    node["synthetic"] != true || children.any(|id| written(body, find(&body["nodes"], "id", id)))
}

/// What a lowering adds follows the children that a program wrote.
fn check_children(body: &Value) {
    for node in body["nodes"].as_array().unwrap() {
        let children = node["children"].as_array().unwrap().iter();
        let from_source = children.map(|id| written(body, find(&body["nodes"], "id", id)));
        assert!(
            from_source.is_sorted_by(|before, after| before >= after),
            "{node}"
        );
    }
}

/// A release follows the target and the value in the tree. It runs after the
/// value and before the target, which has the write.
fn check_assignment(steps: &[&Value], assignment: &Value, call: &Value) {
    assert_eq!(call["provenance"]["call_site"], assignment["span"]);
    let at = |id: &Value| steps.iter().position(|step| &step["id"] == id).unwrap();
    let children = &assignment["children"];
    assert_eq!(children.as_array().unwrap().len(), 3);
    assert_eq!(children[2], call["id"]);
    assert!(at(&children[1]) < at(&call["id"]));
    assert!(at(&call["id"]) < at(&children[0]));
    assert!(at(&children[0]) < at(&assignment["id"]));
}

pub(super) fn releases(unit: &Value, body: &Value, returning: bool) -> Vec<String> {
    check_children(body);
    let steps = path(body, returning);
    let nodes = body["nodes"].as_array().unwrap();
    let assignments = || nodes.iter().filter(|n| n["kind"] == "assignment");
    assert_eq!(
        body["places"].as_array().unwrap().len(),
        assignments().count()
    );
    let calls = steps
        .iter()
        .filter(|n| n["kind"] == "call" && n["synthetic"] == true);
    let found: Vec<_> = calls
        .map(|call| {
            let place = released(unit, body, call);
            let site = assignments().find(|n| n["children"][2] == call["id"]);
            match site {
                Some(assignment) => {
                    check_assignment(&steps, assignment, call);
                    format!("={place}")
                }
                None => place,
            }
        })
        .collect();
    let generated = nodes.iter().filter(|n| n["original_kind"] == "scope_call");
    assert_eq!(generated.count(), found.len());
    found
}

#[test]
fn an_assignment_releases_only_what_its_target_still_holds() {
    let dir = one_crate(SOURCE);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        let unit = &documents[0]["unit"];
        for (name, returning, expected) in ASSIGNED {
            let found = releases(unit, function(&documents, name), returning);
            assert_eq!(found, expected, "{name}");
        }
        for name in OPEN {
            unscheduled(&documents, name);
        }
    }
}

/// An optimized body can lose a value on its way between two places. The
/// releases must be exact, or absent. Parameters keep theirs.
#[test]
fn optimized_assignments_are_scheduled_exactly_or_not_at_all() {
    for flag in ["-Copt-level=2", "-Zmir-opt-level=3"] {
        for documents in built_with(SOURCE, flag) {
            let unit = &documents[0]["unit"];
            assert!(scheduled(&documents, "param_taken"), "{flag}");
            for (name, returning, expected) in ASSIGNED {
                if scheduled(&documents, name) {
                    let found = releases(unit, function(&documents, name), returning);
                    assert_eq!(found, expected, "{flag} {name}");
                }
            }
            for name in OPEN {
                unscheduled(&documents, name);
            }
        }
    }
}
