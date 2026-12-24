use super::super::Reach;
use super::super::accesses::Found;
use super::super::tests::{Body, contract, edge, roles, surveyed as outcomes_of};
use super::*;
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::comments::CommentSyntax;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::PureExpressions;
use serde_json::{Value, json};

const ACCESSES: &str = r#"
checked_index = true
index = "example:count"
view = "example:view"
borrow = "&"
[lookups]
"example:view.find" = { written = "find", result = "example:maybe" }
"#;

/// The rules of a language that checks an index, and overflow in an `early` block.
pub(in super::super) fn rules_for_elements() -> PureExpressions {
    let mut rules = roles();
    rules.types.extend(["example:count".to_owned()]);
    rules.element_accesses = Some(toml::from_str(ACCESSES).unwrap());
    rules.required_constants = Some(RequiredConstants {
        modifiers: ["early".to_owned()].into(),
        overflow: Overflow::Checked,
    });
    rules
}

/// What is found in the body `top` of a unit with this overflow mode.
pub(in super::super) fn found_in(doc: &Value, overflow: &str) -> Elements {
    found_with(doc, &rules_for_elements(), (overflow, true))
}

pub(in super::super) fn found_with(
    doc: &Value,
    profile: &PureExpressions,
    (overflow, whole): (&str, bool),
) -> Elements {
    let doc: Document = serde_json::from_value(doc.clone()).unwrap();
    let setting = Setting {
        overflow,
        whole,
        comments: CommentSyntax::of("rust"),
    };
    let mut found = Elements::default();
    with_facts(&doc, "top", |facts| {
        let none = elements(facts, setting);
        let none = none.accesses.is_empty() && none.constants.is_empty();
        assert!(none, "unregistered producer");
        let eval = Evaluator {
            facts,
            profile,
            locals: Default::default(),
            parameters: Default::default(),
        };
        found = surveyed((eval, &contract()), setting);
    });
    found
}

/// `early { [1, 2, 3][n] }`
fn indexes(n: i32) -> Body {
    let body = Body::new().list("items").literal("n", "count", n);
    body.index("found", "items", "n")
        .early("part", "type:u32", &["found"])
        .block("top.block", "type:u32", &["part"])
}

/// `early { x + y }`
fn adds(x: i32, y: i32) -> Body {
    let body = Body::new().literal("x", "type:u32", x);
    body.literal("y", "type:u32", y)
        .sum("sum", &["x", "y"])
        .early("part", "type:u32", &["sum"])
        .block("top.block", "type:u32", &["part"])
}

#[test]
fn an_access_in_a_constant_ends_the_constant() {
    for (n, status, result) in [
        (0, Status::Completes, Some(Found::Element)),
        (2, Status::Completes, Some(Found::Element)),
        (3, Status::Raises, None),
        (4, Status::Raises, None),
    ] {
        let found = indexes(n).found();
        assert!(found.accesses.is_empty(), "{n}");
        assert_eq!(found.constants.len(), 1);
        let part = &found.constants["part"];
        assert_eq!(part.status, status, "{n}");
        assert!(part.integer_outcomes.is_empty());
        let access = &part.element_accesses["found"];
        let ending = (access.status, access.result, access.reach);
        assert_eq!(ending, (status, result, Reach::Always), "{n}");
    }
}

#[test]
fn a_constant_has_its_own_overflow_rule() {
    let mut rules = rules_for_elements();
    for overflow in ["checked", "wrapping", "undefined"] {
        let found = found_in(&adds(127, 1).document(), overflow);
        let part = &found.constants["part"];
        assert_eq!(part.status, Status::Raises, "{overflow}");
        let sum = &part.integer_outcomes["sum"];
        let ending = (sum.status, sum.policy, sum.reach);
        assert_eq!(
            ending,
            (Status::Raises, Some(Policy::Always), Reach::Always)
        );
        let near = found_in(&adds(126, 1).document(), overflow);
        assert_eq!(near.constants["part"].status, Status::Completes);
    }
    let required = rules.required_constants.as_mut().unwrap();
    required.overflow = Overflow::Wrapping;
    let found = found_with(&adds(127, 1).document(), &rules, ("checked", true));
    let part = &found.constants["part"];
    assert_eq!(part.status, Status::Completes);
    let sum = &part.integer_outcomes["sum"];
    let ending = (sum.status, sum.result.as_deref());
    assert_eq!(ending, (Status::Wraps, Some("-128")));
}

#[test]
fn a_language_without_the_rule_has_no_constants() {
    let mut rules = rules_for_elements();
    rules.required_constants = None;
    let found = found_with(&indexes(3).document(), &rules, ("checked", true));
    assert!(found.constants.is_empty() && found.accesses.is_empty());

    let mut rules = rules_for_elements();
    rules.element_accesses = None;
    let found = found_with(&indexes(3).document(), &rules, ("checked", true));
    let part = &found.constants["part"];
    assert!(part.element_accesses.is_empty());
    assert_eq!(part.status, Status::Unknown);
}

#[test]
fn a_block_that_is_not_a_constant_is_part_of_the_body() {
    let body = indexes(3).set("part", "modifiers", json!([]));
    let found = body.found();
    assert!(found.constants.is_empty());
    assert_eq!(found.accesses["found"].reach, Reach::Always);

    let other = indexes(3).set("part", "modifiers", json!(["late"]));
    let found = other.found();
    assert!(found.constants.is_empty() && found.accesses.is_empty());
}

#[test]
fn what_a_constant_reads_can_leave_it_undecided() {
    let known = |body: Body| {
        let body = body.index("found", "items", "n");
        let body = body.early("part", "type:u32", &["found"]);
        body.block("top.block", "type:u32", &["part"]).found()
    };
    let index = known(Body::new().list("items").name("n", "count"));
    assert_eq!(index.constants["part"].status, Status::Unknown);

    // The name might stand for a constant that raises itself.
    let body = Body::new().name("first", "type:u32");
    let body = body.step("read", ("expression_statement", "type:unit"), &["first"]);
    let body = body.list("items").literal("n", "count", 3);
    let body = body.index("found", "items", "n");
    let body = body.early("part", "type:u32", &["read", "found"]);
    let found = body.block("top.block", "type:u32", &["part"]).found();
    let part = &found.constants["part"];
    assert_eq!(part.status, Status::Unknown);
    let access = &part.element_accesses["found"];
    let ending = (access.status, access.reach);
    assert_eq!(ending, (Status::Raises, Reach::Unknown));
}

/// `first; early { [1, 2, 3][3] }`, where reading `first` might not complete.
#[test]
fn a_constant_does_not_wait_for_the_body() {
    let body = Body::new().name("first", "type:unit");
    let body = body.step("read", ("expression_statement", "type:unit"), &["first"]);
    let body = body.list("items").literal("n", "count", 3);
    let body = body
        .index("found", "items", "n")
        .early("part", "type:u32", &["found"]);
    let found = body
        .block("top.block", "type:u32", &["read", "part"])
        .found();
    assert_eq!(found.constants["part"].status, Status::Raises);
}

/// `[1, 2, 3][early { 1 }]` and an access that follows a constant.
#[test]
fn the_body_stops_at_a_constant() {
    let body = Body::new().list("items").literal("one", "count", 1);
    let body = body
        .early("n", "count", &["one"])
        .index("found", "items", "n");
    let found = body.block("top.block", "type:u32", &["found"]).found();
    assert_eq!(found.constants["n"].status, Status::Completes);
    let access = &found.accesses["found"];
    assert_eq!(access.reach, Reach::Unknown);
}

#[test]
fn a_constant_inside_another_has_its_own_entry() {
    let body = Body::new().list("items").literal("n", "count", 3);
    let body = body
        .index("found", "items", "n")
        .early("inner", "type:u32", &["found"])
        .early("outer", "type:u32", &["inner"]);
    let found = body.block("top.block", "type:u32", &["outer"]).found();
    assert_eq!(found.constants["inner"].status, Status::Raises);
    let outer = &found.constants["outer"];
    assert_eq!(outer.status, Status::Unknown);
    assert!(outer.element_accesses.is_empty());
}

#[test]
fn only_a_proven_line_decides_a_constant() {
    let undecided = |doc: &Value, whole: bool| {
        let found = found_with(doc, &rules_for_elements(), ("checked", whole));
        let part = &found.constants["part"];
        assert_eq!(part.status, Status::Unknown);
        let access = &part.element_accesses["found"];
        assert_eq!(access.status, Status::Raises);
        assert_eq!(access.reach, Reach::Unknown);
    };
    let whole = indexes(3).document();
    undecided(&whole, false);
    for step in ["items1", "items", "n"] {
        undecided(&indexes(3).without_step(step).document(), true);
    }
    let mut branch = whole.clone();
    let edges = &mut branch["unit"]["functions"][1]["cfg"]["edges"];
    let edges = edges.as_array_mut().unwrap();
    edges.push(edge(90, "n", "out", "true"));
    undecided(&branch, true);

    let mut more = whole;
    let text = &mut more["unit"]["files"][0]["content"];
    let changed = text.as_str().unwrap().replace("early {", "early !");
    *text = json!(changed);
    undecided(&more, true);
}

#[test]
fn an_empty_map_is_left_out() {
    let found = indexes(1).found();
    let row = serde_json::to_value(&found.constants["part"]).unwrap();
    assert_eq!(
        row,
        json!({"status":"completes","element_accesses":{"found":{
            "form":"index","container":"fixed","sequence":{"node":"items","length":"3"},
            "index":{"node":"n","value":"1"},"reach":"always","status":"completes",
            "result":"element"}}})
    );
}

/// Declares `at` with the value `n`, as a local that can change.
fn changing(n: i32, ty: &str) -> Body {
    let body = Body::new().literal("n", ty, n);
    body.declared("at", ty, &["at", "n"])
        .set_first("symbols", "mutable", json!(true))
}

/// Names `at` in `id`, which its accesses call a read, whatever is done there.
fn names(body: Body, id: &str, ty: &str) -> Body {
    let read = json!({"node":id,"symbol":"at.symbol","mode":"read"});
    body.read(id, ty, "at").with("accesses", read)
}

/// The steps of `at OP n`, as a statement.
fn writes(body: Body, (kind, ty): (&str, &str), n: i32) -> Body {
    let body = names(body.literal("new", ty, n), "target", ty);
    body.step("write", (kind, "type:unit"), &["target", "new"])
        .step("written", ("expression_statement", "type:unit"), &["write"])
}

/// `early { local at = n; ..; [1, 2, 3][at] }`
fn indexes_again(body: Body, steps: &[&str]) -> Elements {
    let body = names(body.list("items"), "again", "count");
    let steps = [&["at.declared"], steps, &["found"]].concat();
    body.index("found", "items", "again")
        .early("part", "type:u32", &steps)
        .block("top.block", "type:u32", &["part"])
        .found()
}

/// `early { local n = 127; ..; n + 1 }`
fn adds_again(body: Body, steps: &[&str]) -> Body {
    let body = names(body, "again", "type:u32").literal("one", "type:u32", 1);
    let steps = [&["at.declared"], steps, &["sum"]].concat();
    body.sum("sum", &["again", "one"])
        .early("part", "type:u32", &steps)
        .block("top.block", "type:u32", &["part"])
}

fn assert_no_index(found: &Elements, case: &str) {
    let part = &found.constants["part"];
    assert_eq!(part.status, Status::Unknown, "{case}");
    let access = &part.element_accesses["found"];
    assert_eq!((access.status, access.result), (Status::Unknown, None));
    assert_eq!(access.index.value, None, "{case}");
}

fn assert_no_sum(found: &Elements, case: &str) {
    let part = &found.constants["part"];
    assert_eq!(part.status, Status::Unknown, "{case}");
    let sum = &part.integer_outcomes["sum"];
    let ending = (sum.status, sum.cause, sum.result.as_deref());
    assert_eq!(ending, (Status::Unknown, None, None), "{case}");
    assert_eq!(sum.operands[0].value, None, "{case}");
}

/// `at = 1` after 3 leaves the index in range, and `at = 3` after 1 takes it out of range.
#[test]
fn a_constant_does_not_know_a_local_it_might_write_again() {
    for kind in ["assignment", "compound_assignment"] {
        for (first, then) in [(3, 1), (1, 3)] {
            let body = writes(changing(first, "count"), (kind, "count"), then);
            let found = indexes_again(body.clone(), &["written"]);
            assert_no_index(&found, kind);

            let nested = body.block("inner", "type:unit", &["written"]);
            assert_no_index(&indexes_again(nested, &["inner"]), kind);
        }
        for (first, then) in [(127, 1), (1, 127)] {
            let body = writes(changing(first, "type:u32"), (kind, "type:u32"), then);
            assert_no_sum(&adds_again(body, &["written"]).found(), kind);
        }
    }
}

/// `local to = &at; *to = 1`, where the borrow is exclusive.
#[test]
fn a_constant_does_not_know_a_local_it_lends_to_a_writer() {
    let body = changing(127, "type:u32").set_type("number_borrow", "mode", json!("exclusive"));
    let body = names(body, "lent", "type:u32")
        .step("borrow", ("reference", "number_borrow"), &["lent"])
        .declared("to", "number_borrow", &["to", "borrow"])
        .read("place", "number_borrow", "to")
        .step("behind", ("operator", "type:u32"), &["place"])
        .set("behind", "operator", json!("deref"))
        .literal("new", "type:u32", 1)
        .step("write", ("assignment", "type:unit"), &["behind", "new"])
        .step("written", ("expression_statement", "type:unit"), &["write"]);
    let steps = ["to.declared", "written"];
    assert_no_sum(&adds_again(body, &steps).found(), "through a borrow");
}

/// The flag alone decides, with a written type or without, and in a language without rules for
/// elements.
#[test]
fn a_constant_knows_only_a_local_that_cannot_change() {
    let mut plain = rules_for_elements();
    plain.element_accesses = None;
    let typed = |mutable: bool| {
        let body = Body::new().literal("n", "type:u32", 127);
        let body = body.local("at", "type:u32", "n");
        body.set_first("symbols", "mutable", json!(mutable))
    };
    let untyped = |mutable: bool| {
        let body = changing(127, "type:u32");
        body.set_first("symbols", "mutable", json!(mutable))
    };
    let all = rules_for_elements();
    for mutable in [false, true] {
        for (body, rules) in [
            (typed(mutable), &all),
            (untyped(mutable), &all),
            (untyped(mutable), &plain),
        ] {
            let doc = adds_again(body, &[]).document();
            let found = found_with(&doc, rules, ("wrapping", true));
            if mutable {
                assert_no_sum(&found, "never written again");
                continue;
            }
            let part = &found.constants["part"];
            assert_eq!(part.status, Status::Raises);
            let sum = &part.integer_outcomes["sum"];
            assert_eq!(sum.operands[0].value.as_deref(), Some("127"));
        }
    }
}

/// `local at = 3; [1, 2, 3][at]` in a body, whose accesses show each write.
#[test]
fn a_body_knows_a_local_with_one_write() {
    let body = names(changing(3, "count").list("items"), "again", "count");
    let body = body.index("found", "items", "again");
    let body = body.block("top.block", "type:u32", &["at.declared", "found"]);
    let access = &body.found().accesses["found"];
    assert_eq!(access.index.value.as_deref(), Some("3"));
    assert_eq!(
        (access.status, access.reach),
        (Status::Raises, Reach::Always)
    );

    let again = json!({"node":"again","symbol":"at.symbol","mode":"write"});
    let access = &body.with("accesses", again).found().accesses["found"];
    assert_eq!(
        (access.index.value.as_deref(), access.status),
        (None, Status::Unknown)
    );
}

/// `x OP y` in a closure, whose steps are in a flow of its own.
fn later(op: &str, (x, y): (i32, i32)) -> Body {
    let body = Body::new().literal("x", "type:u32", x);
    let body = body.literal("y", "type:u32", y).sum("sum", &["x", "y"]);
    let own = ["x", "y", "sum"].into_iter();
    own.fold(body, Body::without_step)
        .set("sum", "operator", json!(op))
        .step("closure", ("closure", "type:u32"), &["sum"])
}

fn assert_no_answer(found: &Elements, part: &str, case: &str) {
    let row = serde_json::to_value(&found.constants[part]).unwrap();
    assert_eq!(row, json!({"status":"unknown"}), "{case}");
}

/// The unit decides how the operation ends when the closure is called, not the constant.
#[test]
fn a_constant_does_not_answer_for_a_closure_in_it() {
    for (op, operands, wrapped) in [
        ("add", (127, 1), Some("-128")),
        ("shl", (1, 9), Some("2")),
        ("div", (1, 0), None),
    ] {
        for (overflow, raises) in [("checked", true), ("wrapping", false)] {
            let body = later(op, operands).early("part", "type:u32", &["closure"]);
            let body = body.block("top.block", "type:u32", &["part"]);
            assert_no_answer(&found_in(&body.document(), overflow), "part", op);

            let body = later(op, operands).block("top.block", "type:u32", &["closure"]);
            let found = outcomes_of(&body.document(), &contract(), (overflow, true));
            let ending = (found["sum"].status, found["sum"].result.as_deref());
            let expected = match wrapped {
                Some(_) if !raises => (Status::Wraps, wrapped),
                _ => (Status::Raises, None),
            };
            assert_eq!(ending, expected, "{op} {overflow}");
        }
    }
}

/// `early { closure ([1, 2, 3][3]) }`, and a closure in a closure or in another constant.
#[test]
fn a_constant_does_not_answer_for_anything_below_a_closure() {
    let body = Body::new().list("items").literal("n", "count", 3);
    let body = body.index("found", "items", "n");
    let body = body.step("closure", ("closure", "type:u32"), &["found"]);
    let body = body.early("part", "type:u32", &["closure"]);
    let found = body.block("top.block", "type:u32", &["part"]).found();
    assert_no_answer(&found, "part", "an access");

    let body = later("add", (127, 1)).step("outer", ("closure", "type:u32"), &["closure"]);
    let body = body.early("part", "type:u32", &["outer"]);
    let found = body.block("top.block", "type:u32", &["part"]).found();
    assert_no_answer(&found, "part", "a closure in a closure");

    let body = later("add", (127, 1)).early("inner", "type:u32", &["closure"]);
    let body = body.early("part", "type:u32", &["inner"]);
    let found = body.block("top.block", "type:u32", &["part"]).found();
    for part in ["inner", "part"] {
        assert_no_answer(&found, part, "a constant in a constant");
    }
}

/// `early { closure (early { 127 + 1 }) }`: the inner block is evaluated while compiling too.
#[test]
fn a_constant_in_a_closure_in_a_constant_has_its_own_entry() {
    let body = Body::new().literal("x", "type:u32", 127);
    let body = body.literal("y", "type:u32", 1).sum("sum", &["x", "y"]);
    let body = body.early("part", "type:u32", &["sum"]);
    let body = body.step("closure", ("closure", "type:u32"), &["part"]);
    let body = body.early("outer", "type:u32", &["closure"]);
    let found = body.block("top.block", "type:u32", &["outer"]).found();
    assert_no_answer(&found, "outer", "around the closure");
    let sum = &found.constants["part"].integer_outcomes["sum"];
    let ending = (sum.status, sum.policy);
    assert_eq!(ending, (Status::Raises, Some(Policy::Always)));
}

/// `early { closure (127 + 1) [1, 2, 3][n] }`
#[test]
fn what_is_beside_a_closure_keeps_its_answer() {
    for (n, status) in [(2, Status::Completes), (3, Status::Raises)] {
        let body = later("add", (127, 1))
            .list("items")
            .literal("n", "count", n);
        let body = body.index("found", "items", "n");
        let body = body.early("part", "type:u32", &["closure", "found"]);
        let found = body.block("top.block", "type:u32", &["part"]).found();
        let part = &found.constants["part"];
        assert_eq!(part.status, Status::Unknown);
        assert!(part.integer_outcomes.is_empty());
        let access = &part.element_accesses["found"];
        assert_eq!((access.status, access.reach), (status, Reach::Unknown));
    }
}
