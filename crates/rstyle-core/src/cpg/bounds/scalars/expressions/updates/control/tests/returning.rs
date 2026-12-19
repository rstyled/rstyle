use super::fixtures::*;
use super::{edge, node as find_node};
use crate::cpg::bounds::scalars::expressions::{ExactValue, result, tests::profile};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::{PureExpressions, StructuredControl};
use serde_json::{Value, json};

fn pattern(id: &str) -> Value {
    let mut n = node(id, "pattern_binding", NUMBER, &[]);
    n["binding_mode"] = json!("value");
    n
}

fn nodes(left: bool) -> Vec<Value> {
    let first = if left { ["a", "skip"] } else { ["skip", "a"] };
    let second = if left { ["rest", "b"] } else { ["b", "rest"] };
    vec![
        node("top.block", "block", NUMBER, &["outer", "fallback"]),
        statement("outer", "repeat"),
        node("repeat", "while", UNIT, &["test", "body"]),
        node("test", "pattern_condition", BOOL, &["either", "pair"]),
        node("pair", "tuple", "pair", &["one", "two"]),
        number("one", 1),
        number("two", 2),
        node("either", "pattern_or", "pair", &["first", "second"]),
        node("first", "pattern_tuple", "pair", &first),
        node("second", "pattern_tuple", "pair", &second),
        pattern("a"),
        pattern("b"),
        node("skip", "pattern_wildcard", NUMBER, &[]),
        node("rest", "pattern_wildcard", NUMBER, &[]),
        coerce(node("body", "block", BOTTOM, &["inner"])),
        statement("inner", "give"),
        node("give", "return", BOTTOM, &["value"]),
        read("value"),
        number("fallback", 0),
    ]
}

fn fixture(left: bool) -> Value {
    let order: &[&str] = if left {
        &[
            "a", "skip", "first", "rest", "b", "second", "either", "value", "give",
        ]
    } else {
        &[
            "skip", "a", "first", "b", "rest", "second", "either", "value", "give",
        ]
    };
    let paths: &[&[&str]] = &[
        &["entry", "one", "two", "pair", "test"],
        order,
        &["repeat", "outer", "fallback", "top.block", "exit"],
    ];
    let links = [
        ("test", order[0], "true", None),
        ("test", "repeat", "false", Some("loop_exit")),
        ("give", "exit", "return", Some("loop_exit")),
    ];
    let mut doc = document(nodes(left), paths, &links, &[]);
    let unit = &mut doc["unit"];
    unit["types"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"pair","kind":"tuple","spelling":"pair","items":[NUMBER,NUMBER]}));
    bind(&mut unit["functions"][1]);
    doc
}

fn bind(f: &mut Value) {
    f["symbols"] = json!([{"id":"binding","node":"a","mutable":false,"kind":"local",
        "type":NUMBER,"name":"local","scope":"loop"}]);
    f["refs"] = json!([
        {"node":"b","status":"resolved","target":{"id":"binding","kind":"symbol"}},
        {"node":"value","status":"resolved","target":{"id":"binding","kind":"symbol"}}
    ]);
    f["accesses"] = json!([
        {"node":"a","mode":"write","symbol":"binding"},
        {"node":"b","mode":"write","symbol":"binding"},
        {"node":"value","mode":"read","symbol":"binding"}
    ]);
}

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    let doc: Document = serde_json::from_value(doc).unwrap();
    let mut roles = PureExpressions {
        ordered_patterns: true,
        local_bindings: true,
        tuple_patterns: true,
        structured_control: Some(StructuredControl {
            guarded_patterns: false,
            conditional_bindings: false,
            local_sum_guards: false,
            tuple_guard_returns: enabled,
            tuple_guard_retries: false,
            modifiers: Default::default(),
            bottom_coercion: "example:coerce".into(),
            while_lowering: "example:pretest".into(),
        }),
        ..profile()
    };
    roles.types.insert("example:bool".to_owned());
    with_facts(&doc, "top", |facts| {
        let want = expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
        assert_eq!(result(facts, &roles), want);
    });
}

#[test]
fn both_alternatives_are_recorded_but_the_first_binding_is_returned() {
    check(fixture(true), true, Some(1));
    check(fixture(false), true, Some(2));
    check(fixture(true), false, None);
}

#[test]
fn an_alias_must_be_a_direct_reference() {
    let mut doc = fixture(true);
    doc["unit"]["functions"][1]["refs"][0]["dispatch"] = json!("dynamic");
    check(doc, true, None);
}

#[test]
fn each_alternative_must_resolve_to_the_same_by_value_symbol() {
    for (path, bad) in [
        ("/refs/0/target/id", json!("other")),
        ("/refs/0/status", json!("unresolved")),
        ("/accesses/1/mode", json!("read")),
        ("/accesses/2/symbol", json!("other")),
        ("/symbols/0/mutable", json!(true)),
        ("/nodes/11/binding_mode", json!("shared")),
        ("/nodes/10/type", json!(BOOL)),
        ("/nodes/14/adjustments/0/target", json!(NUMBER)),
        ("/nodes/6/value/value", json!("128")),
    ] {
        let mut doc = fixture(true);
        *doc["unit"]["functions"][1].pointer_mut(path).expect(path) = bad;
        check(doc, true, None);
    }
}

#[test]
fn return_and_fallback_edges_are_independently_verified() {
    for (from, kind, key, bad) in [
        ("give", "return", "loop_role", Value::Null),
        ("give", "return", "target", json!("fallback")),
        ("test", "false", "target", json!("outer")),
        ("first", "normal", "target", json!("either")),
    ] {
        let mut doc = fixture(true);
        edge(&mut doc, from, kind)[key] = bad;
        check(doc, true, None);
    }
    let mut doc = fixture(false);
    find_node(&mut doc, "give")["kind"] = json!("break");
    check(doc, true, None);
}
