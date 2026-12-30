use super::super::constants::tests::{found_with, rules_for_elements};
use super::super::tests::{Body, from_borrow, from_list, from_view};
use super::*;
use serde_json::{Value, json};

/// The body's access, and nothing else of the kind.
fn only(body: &Body) -> Access {
    let mut found = body.found();
    assert!(found.constants.is_empty());
    assert_eq!(found.accesses.len(), 1);
    found.accesses.remove("found").unwrap()
}

/// `[1, 2, 3][n]`
fn indexes(n: i32) -> Body {
    let body = Body::new().list("items").literal("n", "count", n);
    body.index("found", "items", "n")
        .block("top.block", "type:u32", &["found"])
}

/// `[1, 2, 3].find(n)`
fn finds(n: i32) -> Body {
    let body = Body::new()
        .list("items")
        .set("items", "adjustments", from_list());
    body.literal("n", "count", n)
        .find("found", "items", "n")
        .block("top.block", "maybe", &["found"])
}

/// `local all: [number] = &[1, 2, 3];`
fn viewed() -> Body {
    let body = Body::new().list("items");
    body.step("whole", ("reference", "list_borrow"), &["items"])
        .set("whole", "adjustments", from_borrow())
        .local("all", "view_borrow", "whole")
}

/// `local all: [number] = &[1, 2, 3]; all[n]`
fn indexes_a_view(n: i32) -> Body {
    indexes_all(viewed(), n)
}

/// `all[n]` after the declaration of `all`.
fn indexes_all(declared: Body, n: i32) -> Body {
    let place = json!([{"kind":"auto_deref","target":"view"}]);
    let body = declared.read("again", "view_borrow", "all");
    body.set("again", "adjustments", place)
        .literal("n", "count", n)
        .index("found", "again", "n")
        .block("top.block", "type:u32", &["all.declared", "found"])
}

/// `local all: [number] = &[1, 2, 3]; all.find(n)`
fn finds_in_a_view(n: i32) -> Body {
    let body = viewed().read("again", "view_borrow", "all");
    body.set("again", "adjustments", from_view())
        .literal("n", "count", n)
        .find("found", "again", "n")
        .block("top.block", "maybe", &["all.declared", "found"])
}

type Ending = (Status, Option<Found>);

const ELEMENT: Ending = (Status::Completes, Some(Found::Element));
const NOTHING: Ending = (Status::Completes, Some(Found::Nothing));
const RAISES: Ending = (Status::Raises, None);

#[test]
fn an_index_outside_raises_and_a_lookup_there_gives_nothing() {
    type Make = fn(i32) -> Body;
    let forms: [(Make, Form, Container, Ending); 4] = [
        (indexes, Form::Index, Container::Fixed, RAISES),
        (indexes_a_view, Form::Index, Container::View, RAISES),
        (finds, Form::Lookup, Container::Fixed, NOTHING),
        (finds_in_a_view, Form::Lookup, Container::View, NOTHING),
    ];
    for (make, form, container, outside) in forms {
        for (n, ending) in [(0, ELEMENT), (2, ELEMENT), (3, outside), (100, outside)] {
            let found = only(&make(n));
            assert_eq!((found.status, found.result), ending, "{form:?} {n}");
            assert_eq!((found.form, found.container), (form, container));
            assert_eq!(found.sequence.length.as_deref(), Some("3"));
            assert_eq!(found.index.value, Some(n.to_string()));
            assert_eq!(found.reach, Reach::Always, "{form:?} {n}");
        }
    }
}

/// `[][0]` and `[].find(0)`
#[test]
fn nothing_is_inside_an_empty_sequence() {
    let empty = || {
        let body = Body::new().step("items", ("array", "list"), &[]);
        body.set_type("list", "length", json!(0))
            .literal("n", "count", 0)
    };
    let index = empty()
        .index("found", "items", "n")
        .block("top.block", "type:u32", &["found"]);
    let lookup = empty()
        .set("items", "adjustments", from_list())
        .find("found", "items", "n")
        .block("top.block", "maybe", &["found"]);
    for (body, ending) in [(index, RAISES), (lookup, NOTHING)] {
        let found = only(&body);
        assert_eq!((found.status, found.result), ending);
        assert_eq!(found.sequence.length.as_deref(), Some("0"));
        assert_eq!(found.reach, Reach::Always);
    }
}

/// `[1, 2, 3][at]` after the declaration of `at`.
fn indexes_at(declared: Body) -> Body {
    let read = json!({"node":"again","symbol":"at.symbol","mode":"read"});
    let body = declared.list("items").read("again", "count", "at");
    body.with("accesses", read)
        .index("found", "items", "again")
        .block("top.block", "type:u32", &["at.declared", "found"])
}

/// `local at: count = n; [1, 2, 3][at]`, with and without the written type.
#[test]
fn an_index_can_be_a_local_with_a_known_value() {
    for (n, ending) in [(2, ELEMENT), (3, RAISES)] {
        let number = || Body::new().literal("n", "count", n);
        let plain = number().declared("at", "count", &["at", "n"]);
        for declared in [number().local("at", "count", "n"), plain] {
            let body = indexes_at(declared);
            let found = only(&body);
            assert_eq!((found.status, found.result), ending, "{n}");
            assert_eq!(found.index.value, Some(n.to_string()));
            assert_eq!(found.reach, Reach::Always, "{n}");
        }
    }
}

/// `local at: count = other; [1, 2, 3][at]`, where nothing is known of `other`.
#[test]
fn a_local_without_a_known_value_does_not_end_the_line() {
    let declared = Body::new().name("other", "count");
    let found = only(&indexes_at(declared.local("at", "count", "other")));
    assert_eq!((found.status, found.result), (Status::Unknown, None));
    assert_eq!((found.index.value, found.reach), (None, Reach::Always));
}

/// A borrow of two things, a local without a value, and a pattern of another type.
#[test]
fn a_declaration_of_another_shape_gives_no_length_and_ends_the_line() {
    let two = Body::new().list("items").literal("more", "type:u32", 1);
    let two = two
        .step("whole", ("reference", "list_borrow"), &["items", "more"])
        .set("whole", "adjustments", from_borrow())
        .local("all", "view_borrow", "whole");
    let written = ("type_annotation", "view_borrow");
    let unset = Body::new().beside("all.type", written, &[]);
    let unset = unset.declared("all", "view_borrow", &["all", "all.type"]);
    let other = viewed().set("all", "type", json!("list_borrow"));
    for declared in [two, unset, other] {
        let found = only(&indexes_all(declared, 3));
        assert_eq!(found.sequence.length, None);
        assert_eq!((found.status, found.result), (Status::Unknown, None));
        assert_eq!(found.reach, Reach::Unknown);
    }
}

/// `5; [1, 2, 3][0]`
#[test]
fn a_statement_without_a_type_does_not_end_the_line() {
    let body = Body::new().literal("first", "type:u32", 5);
    let body = body
        .step("read", ("expression_statement", "type:unit"), &["first"])
        .set("read", "type", Value::Null);
    let body = body.list("items").literal("n", "count", 0);
    let body = body
        .index("found", "items", "n")
        .block("top.block", "type:u32", &["read", "found"]);
    assert_eq!(only(&body).reach, Reach::Always);
}

#[test]
fn an_index_or_a_length_that_is_not_known_settles_nothing() {
    let unread = |body: Body| {
        let body = body.set("n", "kind", json!("identifier"));
        only(&body.set("n", "value", Value::Null))
    };
    let index = unread(indexes(3));
    assert_eq!((index.status, index.result), (Status::Unknown, None));
    assert_eq!((index.index.value, index.reach), (None, Reach::Always));
    let lookup = unread(finds(3));
    assert_eq!((lookup.status, lookup.result), (Status::Completes, None));

    for make in [indexes_a_view, finds_in_a_view] {
        let mutable = make(3).set_first("symbols", "mutable", json!(true));
        let write = json!({"node":"again","symbol":"all.symbol","mode":"write"});
        let written = make(3).with("accesses", write);
        let other = make(3).set_first("symbols", "type", json!("list_borrow"));
        for body in [mutable, written, other] {
            let found = only(&body);
            assert_eq!(found.sequence.length, None);
            assert_eq!(found.result, None);
            assert_ne!(found.status, Status::Raises);
        }
    }
}

#[test]
fn a_negative_index_is_outside_any_sequence() {
    for length in [None, Some(0), Some(3)] {
        assert_eq!(inside(length, Some(-1)), Some(false));
        assert_eq!(inside(length, None), None);
    }
    assert_eq!(inside(None, Some(0)), None);
    assert_eq!(inside(Some(0), Some(0)), Some(false));
    assert_eq!(
        inside(Some(u64::MAX), Some(i128::from(u64::MAX))),
        Some(false)
    );
    assert_eq!(inside(Some(1), Some(0)), Some(true));
}

#[test]
fn a_language_that_does_not_check_an_index_leaves_it_unknown() {
    let mut rules = rules_for_elements();
    rules.element_accesses.as_mut().unwrap().checked_index = false;
    let ending = |body: Body| {
        let found = found_with(&body.document(), &rules, ("checked", true));
        let found = &found.accesses["found"];
        (found.status, found.result)
    };
    assert_eq!(ending(indexes(2)), ELEMENT);
    assert_eq!(ending(indexes(3)), (Status::Unknown, None));
    assert_eq!(ending(finds(3)), NOTHING);
}

/// `[1, 2, 3][3]; [1, 2, 3][0]`
#[test]
fn nothing_after_an_index_that_raises_is_reached() {
    let two = |n| {
        let body = Body::new().list("first").literal("m", "count", n);
        let body = body.index("before", "first", "m");
        let body = body.step("read", ("expression_statement", "type:unit"), &["before"]);
        let body = body.list("items").literal("n", "count", 0);
        let body = body.index("found", "items", "n");
        let body = body.block("top.block", "type:u32", &["read", "found"]);
        let found = body.found().accesses;
        (found["before"].reach, found["found"].reach)
    };
    assert_eq!(two(2), (Reach::Always, Reach::Always));
    assert_eq!(two(3), (Reach::Always, Reach::Never));
}

#[test]
fn only_the_built_in_index_of_a_sequence_is_one() {
    let user = json!({"node":"found","status":"resolved",
        "target":{"kind":"definition","id":"def:find"}});
    let moved = json!([{"kind":"auto_ref","mode":"mutable","target":"list_borrow"}]);
    for body in [
        indexes(3).with("refs", user),
        indexes(3).set("found", "type", json!("count")),
        indexes(3).set("found", "modifiers", json!(["early"])),
        indexes(3).set("found", "synthetic", json!(true)),
        indexes(3).set("n", "type", json!("type:u32")),
        indexes(3).set("items", "adjustments", moved),
        indexes(3).set("items", "adjustments", from_list()),
        indexes(3).set_type("count", "key", json!("example:other")),
        indexes(3).set_type("list", "fixed", Value::Null),
        indexes(3).set_type("list", "kind", json!("tuple")),
        indexes_a_view(3).set_type("view", "key", json!("example:other")),
        indexes_a_view(3).set_type("view", "length", json!(3)),
    ] {
        assert!(body.found().accesses.is_empty());
    }
}

#[test]
fn only_a_listed_method_with_the_expected_types_is_a_lookup() {
    let other = json!({"parameters":["list_borrow","count"],"result":"maybe"});
    let runs = json!({"value":true,"reason":"it compares elements"});
    for body in [
        finds(3).set_library("operation", json!("example:view.other")),
        finds(3).set_library("operation", Value::Null),
        finds(3).set_library("standard", json!(false)),
        finds(3).set_first("refs", "signature", other),
        finds(3).set_first("refs", "calls_back", runs),
        finds(3).set_first("refs", "calls_back", Value::Null),
        finds(3).set_first("refs", "status", json!("dependent")),
        finds(3).set("items", "adjustments", json!([])),
        finds(3).set_type("maybe", "key", json!("example:other")),
        finds(3).set_type("maybe", "arguments", json!(["type:u32"])),
        finds(3).set_type("maybe", "arguments", json!(["list_borrow"])),
        finds(3).set_type("maybe", "arguments", json!([])),
        finds(3).set_type("view_borrow", "mode", json!("mutable")),
        finds(3).set_type("number_borrow", "mode", json!("mutable")),
        finds(3).set_type("view", "element", json!("count")),
    ] {
        assert!(body.found().accesses.is_empty());
    }
}

/// A lookup that isn't known to be one might do anything, so what follows is undecided.
#[test]
fn a_call_that_is_no_lookup_ends_the_line() {
    let after = |operation: &str| {
        let body = Body::new()
            .list("first")
            .set("first", "adjustments", from_list());
        let body = body.literal("m", "count", 3).find("call", "first", "m");
        let body = body.step("read", ("expression_statement", "type:unit"), &["call"]);
        let body = body.list("items").literal("n", "count", 3);
        let body = body.index("found", "items", "n");
        let body = body.block("top.block", "type:u32", &["read", "found"]);
        let body = body.set_library("operation", json!(operation));
        body.found().accesses["found"].reach
    };
    assert_eq!(after("example:view.find"), Reach::Always);
    assert_eq!(after("example:view.other"), Reach::Unknown);
}

/// Making or leaving a value that isn't primitive might run code.
#[test]
fn a_sequence_of_other_values_ends_the_line() {
    let of = |ty: &str| {
        let body = indexes(3).set_type("list", "element", json!(ty));
        let nodes = ["items1", "items2", "items3", "found", "top.block"];
        let nodes = nodes.into_iter();
        let body = nodes.fold(body, |body, id| body.set(id, "type", json!(ty)));
        let found = only(&body);
        (found.status, found.reach)
    };
    assert_eq!(of("type:u32"), (Status::Raises, Reach::Always));
    assert_eq!(of("maybe"), (Status::Raises, Reach::Unknown));
}
