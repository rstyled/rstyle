use super::super::fixtures::*;
use super::fixtures::{SUM, binding, local, reference, slots};
use super::{check_stored, edge};
use serde_json::{Value, json};

fn nodes(present: bool) -> Vec<Value> {
    let mut state = binding("state");
    state["type"] = json!(SUM);
    let mut result = vec![
        node(
            "top.block",
            "block",
            NUMBER,
            &["init", "decl", "statement", "result"],
        ),
        node("init", "local_declaration", SUM, &["state", "input"]),
        state,
        node("decl", "local_declaration", NUMBER, &["counter", "zero"]),
        binding("counter"),
        number("zero", 0),
        statement("statement", "branch"),
        node("branch", "while", UNIT, &["test", "body"]),
        node("test", "pattern_condition", BOOL, &["extract", "current"]),
        node("extract", "pattern_constructor", SUM, &["y"]),
        binding("y"),
        node("current", "identifier", SUM, &[]),
        node("body", "block", UNIT, &["write", "clear"]),
        statement("write", "add"),
        operator(
            node("add", "compound_assignment", UNIT, &["target", "amount"]),
            "add",
        ),
        read("target"),
        read("amount"),
        statement("clear", "replace"),
        node("replace", "assignment", UNIT, &["destination", "empty"]),
        node("destination", "identifier", SUM, &[]),
        node("empty", "identifier", SUM, &[]),
        read("result"),
    ];
    if present {
        result.extend([
            node("input", "call", SUM, &["make", "value"]),
            node("make", "identifier", "factory", &[]),
            number("value", 3),
        ]);
    } else {
        result.push(node("input", "identifier", SUM, &[]));
    }
    result
}

fn stored(present: bool) -> Value {
    let start: &[&str] = if present {
        &["entry", "make", "value", "input"]
    } else {
        &["entry", "input"]
    };
    let paths: &[&[&str]] = &[
        start,
        &[
            "input", "init", "state", "zero", "decl", "counter", "current", "test",
        ],
        &[
            "y",
            "extract",
            "amount",
            "target",
            "add",
            "write",
            "empty",
            "destination",
            "replace",
            "clear",
            "body",
        ],
        &["branch", "statement", "result", "top.block", "exit"],
    ];
    let links = [
        ("test", "y", "true", None),
        ("test", "branch", "false", Some("loop_exit")),
        ("body", "current", "normal", Some("back_edge")),
    ];
    let mut doc = document(nodes(present), paths, &links, &[]);
    slots(&mut doc, present);
    let f = &mut doc["unit"]["functions"][1];
    local(f, "state", true, &["current"]);
    f["symbols"][2]["type"] = json!(SUM);
    destination(f);
    doc
}

fn destination(f: &mut Value) {
    reference(f, "destination", "symbol", "state");
    reference(f, "empty", "constructor", "absent");
    write_place(f);
}

fn write_place(f: &mut Value) {
    f["accesses"]
        .as_array_mut()
        .unwrap()
        .push(json!({"node":"destination","symbol":"state","mode":"write"}));
    f["places"].as_array_mut().unwrap().push(
        json!({"id":"replacement","node":"destination","root":{"symbol":"state"},
        "type":SUM,"access":"write","mode":"value","path":[],"escapes":false}),
    );
}

#[test]
fn replaced_variant_is_read_again_before_the_next_iteration() {
    check_stored(stored(true), true, true, Some(3));
    check_stored(stored(false), true, true, Some(0));
    check_stored(stored(true), true, false, None);
    check_stored(stored(true), false, true, None);
    let mut doc = stored(true);
    doc["unit"]["functions"][1]["symbols"]
        .as_array_mut()
        .unwrap()
        .reverse();
    check_stored(doc, true, true, Some(3));
}

#[test]
fn both_mutable_slots_require_independent_direct_writes() {
    for (path, bad) in [
        ("/places/1/root/symbol", json!("counter")),
        ("/places/1/id", json!("write-site")),
        ("/places/1/path", json!([{"field":"x"}])),
        ("/places/1/escapes", json!(true)),
        ("/places/0/root/symbol", json!("state")),
        ("/symbols/2/mutable", json!(false)),
        ("/nodes/11/type", json!(NUMBER)),
        ("/nodes/18/kind", json!("compound_assignment")),
        ("/nodes/20/type", json!(NUMBER)),
        ("/nodes/5/value/value", json!("127")),
    ] {
        let mut doc = stored(true);
        *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = bad;
        check_stored(doc, true, true, None);
    }
}

#[test]
fn replacement_identity_and_both_transfers_are_checked_even_if_skipped() {
    for present in [true, false] {
        let mut wrong = stored(present);
        wrong["unit"]["definitions"][4]["extensions"]["example:links"]["owner"] = json!("other");
        check_stored(wrong, true, true, None);
        let mut wrong = stored(present);
        edge(&mut wrong, "body", "normal")["target"] = json!("test");
        check_stored(wrong, true, true, None);
        let mut wrong = stored(present);
        edge(&mut wrong, "test", "false")["loop_role"] = Value::Null;
        check_stored(wrong, true, true, None);
    }
}

#[test]
fn the_empty_variant_is_initialized_storage() {
    use super::super::super::Frame;
    let mut frame = Frame::default();
    assert!(frame.store(None, false, |_| None).is_none());
    assert!(frame.store(None, true, |_| None).is_some());
    assert!(frame.store(None, true, |_| None).is_none());
}

#[test]
fn sum_declarations_need_a_source_binding_and_a_primitive_accumulator() {
    let mut doc = stored(true);
    super::node(&mut doc, "state")["synthetic"] = json!(true);
    check_stored(doc, true, true, None);

    let mut doc = stored(true);
    doc["unit"]["types"].as_array_mut().unwrap().push(json!({
        "id":"letter", "key":"example:letter", "spelling":"letter", "kind":"char"
    }));
    super::node(&mut doc, "counter")["type"] = json!("letter");
    let mut roles = super::guard_profile(true, true);
    roles.types.insert("example:letter".into());
    super::evaluate(doc, roles, None);
}
