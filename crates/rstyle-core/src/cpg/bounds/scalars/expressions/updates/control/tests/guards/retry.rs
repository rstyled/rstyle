use super::super::fixtures::*;
use super::fixtures::{binding, local, reference};
use super::{PureExpressions, edge, evaluate, guard_profile, node as find_node};
use serde_json::{Value, json};

fn wrapper(id: &str, kind: &str, children: &[&str]) -> Value {
    let mut part = node(id, kind, UNIT, children);
    part["type"] = Value::Null;
    part
}

fn nodes(first: &[&str], second: &[&str]) -> Vec<Value> {
    let mut result = vec![
        node("top.block", "block", NUMBER, &["declaration", "choice"]),
        node(
            "declaration",
            "local_declaration",
            NUMBER,
            &["count", "zero"],
        ),
        binding("count"),
        number("zero", 0),
        node("choice", "match", NUMBER, &["pair", "candidate", "other"]),
        node("pair", "tuple", "pair", &["left", "right"]),
        number("left", 1),
        number("right", 2),
        wrapper("candidate", "match_arm", &["either", "dispatch", "hit"]),
        node("either", "pattern_or", "pair", &["first", "second"]),
        node("first", "pattern_tuple", "pair", first),
        node("second", "pattern_tuple", "pair", second),
        binding("a"),
        binding("b"),
        node("skip", "pattern_wildcard", NUMBER, &[]),
        node("rest", "pattern_wildcard", NUMBER, &[]),
    ];
    result.extend(guard());
    result
}

fn guard() -> Vec<Value> {
    vec![
        wrapper("dispatch", "match_guard", &["test"]),
        node("test", "block", BOOL, &["update", "compare"]),
        statement("update", "inc"),
        operator(
            node("inc", "compound_assignment", UNIT, &["target", "one"]),
            "add",
        ),
        read("target"),
        number("one", 1),
        operator(
            node("compare", "operator", BOOL, &["bound", "expected"]),
            "eq",
        ),
        read("bound"),
        number("expected", 2),
        read("hit"),
        wrapper("other", "match_arm", &["fallback", "miss"]),
        node("fallback", "pattern_wildcard", "pair", &[]),
        number("miss", 9),
    ]
}

fn guard_locals(f: &mut Value) {
    local(f, "count", true, &["hit"]);
    local(f, "a", false, &["bound"]);
    reference(f, "b", "symbol", "a");
}

fn guard_accesses(f: &mut Value) {
    reference(f, "target", "symbol", "count");
    f["accesses"].as_array_mut().unwrap().extend([
        json!({"node":"b","mode":"write","symbol":"a"}),
        json!({"node":"target","mode":"read_write","symbol":"count"}),
    ]);
    f["places"] = json!([{"id":"output","node":"target","access":"write","mode":"value",
        "root":{"symbol":"count"},"path":[],"escapes":false,"type":NUMBER}]);
}

fn fixture(left: bool) -> Value {
    let first = if left { ["a", "skip"] } else { ["skip", "a"] };
    let second = if left { ["rest", "b"] } else { ["b", "rest"] };
    let paths: &[&[&str]] = &[
        &[
            "entry",
            "zero",
            "declaration",
            "count",
            "left",
            "right",
            "pair",
        ],
        &[first[0], first[1], "first", "either"],
        &[second[0], second[1], "second", "either"],
        &[
            "either", "one", "target", "inc", "update", "bound", "expected", "compare", "test",
        ],
        &["hit", "choice"],
        &["fallback", "miss", "choice"],
        &["choice", "top.block", "exit"],
    ];
    let links = [
        ("pair", first[0], "case", None),
        ("test", "hit", "true", None),
        ("test", "dispatch", "false", None),
        ("dispatch", second[0], "case", None),
        ("dispatch", "fallback", "default", None),
    ];
    let mut doc = document(nodes(&first, &second), paths, &links, &[]);
    doc["unit"]["types"].as_array_mut().unwrap().push(json!({
        "id":"pair","kind":"tuple","spelling":"pair","items":[NUMBER,NUMBER]
    }));
    guard_locals(&mut doc["unit"]["functions"][1]);
    guard_accesses(&mut doc["unit"]["functions"][1]);
    doc
}

fn retry_profile(enabled: bool) -> PureExpressions {
    let mut roles = PureExpressions {
        node_observations: Some(crate::cpg::bounds::scalars::expressions::observations::roles()),
        tuple_patterns: true,
        ..guard_profile(true, false)
    };
    roles
        .structured_control
        .as_mut()
        .unwrap()
        .tuple_guard_retries = enabled;
    roles.operators.insert("eq".into());
    roles
}

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    evaluate(doc, retry_profile(enabled), expected);
}

fn count_read(doc: &mut Value, id: &str) {
    *find_node(doc, id) = read(id);
    let f = &mut doc["unit"]["functions"][1];
    reference(f, id, "symbol", "count");
    f["accesses"]
        .as_array_mut()
        .unwrap()
        .push(json!({"node":id,"mode":"read","symbol":"count"}));
}

#[test]
fn only_a_failed_attempt_runs_the_guard_again_with_the_next_binding() {
    check(fixture(true), true, Some(2));
    check(fixture(false), true, Some(1));
    check(fixture(true), false, None);
    let mut stale = fixture(true);
    stale["unit"]["functions"][1]["extensions"] =
        json!({"example:node-data":{"first":{"mapping":{"rest_index":1}}}});
    check(stale, true, None);
    let mut doc = fixture(true);
    find_node(&mut doc, "expected")["value"]["value"] = json!("3");
    check(doc.clone(), true, Some(9));
    count_read(&mut doc, "miss");
    check(doc, true, Some(2));
}

#[test]
fn the_scrutinee_is_evaluated_once_before_either_guard_write() {
    let mut doc = fixture(true);
    count_read(&mut doc, "right");
    find_node(&mut doc, "expected")["value"]["value"] = json!("0");
    check(doc, true, Some(2));
    for (left, expected) in [(false, Some(127)), (true, None)] {
        let mut doc = fixture(left);
        find_node(&mut doc, "zero")["value"]["value"] = json!("126");
        check(doc, true, expected);
    }
}

#[test]
fn dispatch_is_checked_by_edge_identity_and_kind_including_skipped_paths() {
    let mut doc = fixture(true);
    doc["unit"]["functions"][1]["cfg"]["edges"]
        .as_array_mut()
        .unwrap()
        .reverse();
    check(doc, true, Some(2));
    for (from, kind, field, bad) in [
        ("test", "false", "target", json!("fallback")),
        ("dispatch", "case", "target", json!("a")),
        ("dispatch", "default", "kind", json!("case")),
        ("second", "normal", "target", json!("hit")),
        ("first", "normal", "target", json!("b")),
        ("second", "normal", "loop_role", json!("back_edge")),
        ("pair", "case", "target", json!("b")),
    ] {
        let mut doc = fixture(false);
        edge(&mut doc, from, kind)[field] = bad;
        check(doc, true, None);
    }
}

#[test]
fn a_retry_needs_two_irrefutable_forms_and_unambiguous_writes() {
    for (site, key, bad) in [
        ("rest", "kind", json!("pattern_literal")),
        ("b", "binding_mode", json!("reference")),
        ("a", "type", json!(BOOL)),
        ("second", "type", json!(NUMBER)),
        ("left", "kind", json!("call")),
        ("test", "synthetic", json!(true)),
    ] {
        let mut doc = fixture(true);
        find_node(&mut doc, site)[key] = bad;
        check(doc, true, None);
    }
    for (path, bad) in [
        ("/symbols/1/mutable", json!(true)),
        ("/refs/2/target/id", json!("count")),
        ("/accesses/4/mode", json!("read")),
        ("/places/0/escapes", json!(true)),
    ] {
        let mut doc = fixture(true);
        *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = bad;
        check(doc, true, None);
    }
}

#[test]
fn one_retry_dispatch_cannot_certify_a_second_match_or_another_subject_shape() {
    for (id, kind) in [("either", "pattern_tuple"), ("test", "pattern_condition")] {
        let mut doc = fixture(true);
        find_node(&mut doc, id)["kind"] = json!(kind);
        check(doc, true, None);
    }
    let mut doc = fixture(true);
    doc["unit"]["functions"][1]["nodes"]
        .as_array_mut()
        .unwrap()
        .push(node("other_match", "match", NUMBER, &[]));
    check(doc, true, None);
}

#[test]
fn the_retry_alias_cannot_also_declare_a_distinct_local() {
    let mut doc = fixture(true);
    doc["unit"]["functions"][1]["symbols"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id":"another", "name":"another", "scope":"top", "kind":"local", "node":"b",
            "type":NUMBER, "mutable":false
        }));
    check(doc, true, None);
}

#[test]
fn clearing_guard_bindings_does_not_discard_the_pending_retry() {
    use super::super::super::{Action, Edge, Frame};
    super::super::with_evaluator(fixture(true), retry_profile(true), |eval| {
        let retry = eval.retry_inputs().unwrap();
        let mut frame = Frame::default();
        let start = (Action::StartPair(retry), Edge::normal("a"));
        assert!(eval.execute_retry(start, &mut frame, 32).is_some());
        eval.leave_guards();
        assert!(eval.locals.is_empty());
        assert!(frame.pending.is_some());
        assert!(eval.execute_retry(start, &mut frame, 32).is_none());
    });
}

#[test]
fn a_tuple_mismatch_takes_the_fallback_without_publishing_a_binding() {
    use super::super::super::{Action, Edge, Frame};
    let mut doc = fixture(true);
    for id in ["skip", "rest"] {
        let part = find_node(&mut doc, id);
        part["kind"] = json!("pattern_literal");
        part["value"] = json!({"kind":"integer","value":"7"});
    }
    super::super::with_evaluator(doc, retry_profile(true), |eval| {
        let mut frame = Frame::default();
        let body = eval.facts.body;
        let either = body.node("either").unwrap();
        let pair = body.node("pair").unwrap();
        let scalar = body.node("left").unwrap();
        let yes = Edge::normal("hit");
        let no = Edge::normal("fallback");
        let wrong = (Action::Tuple(either, scalar, yes), no);
        assert!(eval.execute_pattern(wrong, &mut frame, 32).is_none());
        let test = (Action::Tuple(either, pair, yes), no);
        let edge = eval.execute_pattern(test, &mut frame, 32).unwrap();
        assert_eq!(edge.target, "fallback");
        assert!(eval.locals.is_empty());
    });
}

#[test]
fn an_ordinary_join_is_neither_a_binding_nor_a_retry() {
    use super::super::super::{Action, Edge, Frame};
    super::super::with_evaluator(fixture(true), retry_profile(true), |eval| {
        let mut frame = Frame::default();
        let join = (Action::Join, Edge::normal("choice"));
        assert!(eval.execute_pattern(join, &mut frame, 32).is_none());
        assert!(eval.execute_retry(join, &mut frame, 32).is_none());
        assert!(eval.locals.is_empty());
    });
}
