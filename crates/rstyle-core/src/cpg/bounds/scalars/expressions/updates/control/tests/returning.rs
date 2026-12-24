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

fn tuple_profile(enabled: bool) -> PureExpressions {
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
    roles
}

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    let doc: Document = serde_json::from_value(doc).unwrap();
    let roles = tuple_profile(enabled);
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

#[test]
fn enclosing_a_returning_loop_preserves_the_selected_tuple_member() {
    for (left, expected) in [(true, 1), (false, 2)] {
        let mut doc = fixture(left);
        find_node(&mut doc, "top.block")["children"] = json!(["wrapped"]);
        edge(&mut doc, "fallback", "normal")["target"] = json!("wrapped");
        wrap_loop(&mut doc["unit"]["functions"][1]);
        check(doc, true, Some(expected));
    }
}

fn wrap_loop(f: &mut Value) {
    f["nodes"].as_array_mut().unwrap().push(node(
        "wrapped",
        "block",
        NUMBER,
        &["outer", "fallback"],
    ));
    f["cfg"]["edges"].as_array_mut().unwrap().push(json!({
        "id":"wrap", "kind":"normal", "source":"wrapped", "target":"top.block"
    }));
}

#[test]
fn tuple_alternatives_need_one_binding_each_and_two_real_literal_operands() {
    for (id, key, bad) in [
        ("either", "kind", json!("pattern_tuple")),
        ("two", "kind", json!("call")),
        ("second", "kind", json!("pattern_or")),
        ("rest", "kind", json!("pattern_literal")),
        ("skip", "synthetic", json!(true)),
    ] {
        let mut doc = fixture(true);
        find_node(&mut doc, id)[key] = bad;
        check(doc, true, None);
    }
    let mut doc = fixture(true);
    doc["unit"]["functions"][1]["symbols"] = json!([]);
    check(doc, true, None);
}

#[test]
fn a_tuple_return_proof_is_local_to_one_condition_and_one_transfer() {
    use super::super::{Edge, Lowering, Program};
    let mut doc = fixture(true);
    doc["unit"]["functions"][1]["nodes"]
        .as_array_mut()
        .unwrap()
        .extend([
            node("other_test", "pattern_condition", BOOL, &[]),
            node("other_return", "return", BOTTOM, &[]),
        ]);
    super::with_evaluator(doc, tuple_profile(true), |eval| {
        let body = eval.facts.body;
        let mut plan = Program::default();
        assert_eq!(
            eval.control_inputs(body.root().unwrap(), &mut plan),
            Some("exit")
        );
        let mut lower = Lowering {
            plan: &mut plan,
            depth: 32,
        };
        let outcomes = (Edge::normal("value"), Edge::normal("repeat"));
        let test = body.node("other_test").unwrap();
        let jump = body.node("other_return").unwrap();
        assert!(eval.tuple_test(test, outcomes, &mut lower).is_none());
        assert!(eval.return_binding(jump, &mut lower).is_none());
        assert!(
            eval.tuple_test(body.node("test").unwrap(), outcomes, &mut lower)
                .is_some()
        );
        assert!(
            eval.return_binding(body.node("give").unwrap(), &mut lower)
                .is_some()
        );
    });
}
