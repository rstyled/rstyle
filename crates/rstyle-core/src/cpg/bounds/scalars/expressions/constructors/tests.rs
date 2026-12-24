use super::super::tests::{expression, profile};
use super::super::{ExactValue, PureExpressions, result};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::SumConstructors;
use serde_json::{Value, json};

mod nested;

fn tables(library: bool) -> Value {
    let mut doc = expression("add", 0, 0);
    let unit = &mut doc["unit"];
    let scope = if library { "library" } else { "unit" };
    let entry = |id: &str, kind: &str, facts: Value| {
        json!({"id":id,"kind":kind,"name":"same","stable_identity":id,"scope":scope,
            "standard":library,"compilation":"source","extensions":{"example:links":facts}})
    };
    unit["definitions"] = json!([
        entry("choice", "type", json!({})),
        entry("a", "variant", json!({"parent":"choice"})),
        entry("b", "variant", json!({"parent":"choice"})),
        entry("make.a", "other", json!({"parent":"choice","built":"a"})),
        entry("make.b", "other", json!({"parent":"choice","built":"b"}))
    ]);
    let sum = if library {
        json!({"id":"sum","kind":"sum","key":"example:optional","definition":"choice",
            "spelling":"container","arguments":["type:u32"]})
    } else {
        json!({"id":"sum","kind":"sum","definition":"choice","spelling":"choice","variants":[
            {"definition":"a","name":"left","shape":"unit","fields":[]},
            {"definition":"b","name":"right","shape":"unit","fields":[]}
        ]})
    };
    unit["types"].as_array_mut().unwrap().extend([
        sum,
        json!({"id":"truth","kind":"bool","key":"example:bool","spelling":"condition"}),
        json!({"id":"make","kind":"function","spelling":"build","definition":"make.a",
            "parameters":["type:u32"],"result":"sum"}),
    ]);
    doc
}

fn node(id: &str, kind: &str, ty: &str, children: &[&str]) -> Value {
    json!({"id":id,"kind":kind,"type":ty,"children":children,"original_kind":kind,
        "provenance":{"origin":"source"}})
}

fn literal(id: &str, ty: &str, kind: &str, value: &str) -> Value {
    let mut literal = node(id, "literal", ty, &[]);
    literal["value"] = json!({"kind":kind,"value":value});
    literal
}

fn link(node: &str, kind: &str, id: &str) -> Value {
    json!({"node":node,"status":"resolved","target":{"kind":kind,"id":id}})
}

fn unit_match(constructor: &str) -> Value {
    let mut doc = tables(false);
    let f = &mut doc["unit"]["functions"][1];
    let n = "type:u32";
    f["nodes"] = json!([
        node("top.block", "block", n, &["answer"]),
        node("answer", "match", n, &["input", "one", "two"]),
        node("input", "identifier", "sum", &[]),
        node("one", "match_arm", n, &["first", "left"]),
        node("two", "match_arm", n, &["second", "right"]),
        node("first", "pattern_constructor", "sum", &[]),
        node("second", "pattern_constructor", "sum", &[]),
        literal("left", n, "integer", "1"),
        literal("right", n, "integer", "2")
    ]);
    f["refs"] = json!([
        link("input", "constructor", constructor),
        link("first", "variant", "a"),
        link("second", "variant", "b")
    ]);
    doc
}

fn binding(body: &mut Value, present: bool) {
    body["symbols"] = json!([{"id":"local","name":"v","kind":"local","scope":"test",
        "node":"bind","mutable":false,"type":"type:u32"}]);
    body["accesses"] = json!([
        {"node":"bind","symbol":"local","mode":"write"},
        {"node":"read","symbol":"local","mode":"read"},
        {"node":"answer","symbol":"local","mode":"read"}
    ]);
    let mut refs = vec![
        link("pat", "constructor", "make.a"),
        link("read", "symbol", "local"),
        link("answer", "symbol", "local"),
    ];
    if present {
        refs.push(link("creator", "constructor", "make.a"));
        refs.push(
            json!({"node":"input","status":"resolved","dispatch":"static",
            "target":{"kind":"definition","id":"make.a"},"instance_arguments":["type:u32"],
            "calls_back":{"value":false,"reason":"closed"}}),
        );
    } else {
        refs.push(link("input", "constructor", "make.b"));
    }
    body["refs"] = Value::Array(refs);
}

fn boolean_operation(id: &str, op: &str, children: &[&str]) -> Value {
    let mut expr = node(id, "operator", "truth", children);
    expr["operator"] = json!(op);
    expr
}

fn branch(present: bool, compare: &str, other: &str) -> Value {
    let mut doc = tables(true);
    let f = &mut doc["unit"]["functions"][1];
    binding(f, present);
    let n = "type:u32";
    let mut bind = node("bind", "pattern_binding", n, &[]);
    bind["binding_mode"] = json!("value");
    let mut nodes = vec![
        node("top.block", "block", n, &["outer"]),
        node("outer", "if", n, &["condition", "yes", "other"]),
        boolean_operation("condition", "and", &["test", "guard"]),
        node("test", "pattern_condition", "truth", &["pat", "input"]),
        node("pat", "pattern_constructor", "sum", &["bind"]),
        bind,
        boolean_operation("guard", "eq", &["read", "expected"]),
        node("read", "identifier", n, &[]),
        literal("expected", n, "integer", compare),
        node("yes", "block", n, &["answer"]),
        node("answer", "identifier", n, &[]),
        node("other", "if", n, &["flag", "left", "right"]),
        literal("flag", "truth", "bool", other),
        literal("left", n, "integer", "2"),
        literal("right", n, "integer", "3"),
    ];
    if present {
        nodes.extend([
            node("input", "call", "sum", &["creator", "argument"]),
            node("creator", "identifier", "make", &[]),
            literal("argument", n, "integer", "1"),
        ]);
    } else {
        nodes.push(node("input", "identifier", "sum", &[]));
    }
    f["nodes"] = Value::Array(nodes);
    doc
}

fn constructors(enabled: bool) -> PureExpressions {
    let mut base = profile();
    base.operators.extend(["and".to_owned(), "eq".to_owned()]);
    base.types.insert("example:bool".to_owned());
    PureExpressions {
        local_bindings: true,
        ordered_patterns: true,
        constructors: enabled.then(|| SumConstructors {
            identity: "example:links".to_owned(),
            nominal: "parent".to_owned(),
            variant: "built".to_owned(),
            single_payload: ["example:optional".to_owned()].into(),
        }),
        ..base
    }
}

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    let parsed: Document = serde_json::from_value(doc).unwrap();
    let contract = constructors(enabled);
    with_facts(&parsed, "top", |facts| {
        let wanted = expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
        assert_eq!(result(facts, &contract), wanted);
    });
}

#[test]
fn unit_patterns_compare_declaration_identity() {
    check(unit_match("make.a"), true, Some(1));
    check(unit_match("make.b"), true, Some(2));
    check(unit_match("make.a"), false, None);
    for (path, bad) in [
        (
            "/definitions/1/extensions/example:links/parent",
            json!("other"),
        ),
        ("/definitions/4/extensions/example:links/built", Value::Null),
        ("/definitions/4/compilation", json!("foreign")),
        ("/functions/1/refs/1/status", json!("unresolved")),
    ] {
        let mut doc = unit_match("make.b");
        *doc["unit"].pointer_mut(path).unwrap() = bad;
        check(doc, true, None);
    }
}

#[test]
fn only_a_successful_constructor_test_exposes_its_payload() {
    check(branch(true, "1", "true"), true, Some(1));
    check(branch(false, "1", "true"), true, Some(2));
    check(branch(true, "2", "true"), true, Some(2));
    check(branch(true, "2", "false"), true, Some(3));
    check(branch(true, "1", "false"), false, None);
    let mut doc = branch(true, "2", "false");
    doc["unit"]["functions"][1]["nodes"][14] = node("right", "identifier", "type:u32", &[]);
    let body = &mut doc["unit"]["functions"][1];
    body["refs"]
        .as_array_mut()
        .unwrap()
        .push(link("right", "symbol", "local"));
    body["accesses"]
        .as_array_mut()
        .unwrap()
        .push(json!({"node":"right","symbol":"local","mode":"read"}));
    check(doc, true, None);
}

#[test]
fn a_missing_guard_operand_only_matters_after_a_successful_test() {
    for present in [false, true] {
        let mut doc = branch(present, "1", "true");
        doc["unit"]["functions"][1]["nodes"][8]["value"] = Value::Null;
        check(doc, true, (!present).then_some(2));
    }
}

#[test]
fn inconsistent_calls_and_wrong_definitions_cannot_choose_the_else_branch() {
    for (path, bad) in [
        ("/definitions/0/standard", json!(false)),
        (
            "/definitions/3/extensions/example:links/parent",
            json!("other"),
        ),
        ("/functions/1/refs/4/target/id", json!("make.b")),
        ("/functions/1/refs/0/target/id", json!("make.b")),
        ("/functions/1/refs/4/calls_back/value", json!(true)),
        ("/functions/1/refs/4/dispatch", json!("dynamic")),
        ("/functions/1/refs/4/instance_arguments", json!([])),
        ("/functions/1/nodes/5/binding_mode", json!("ref")),
        ("/functions/1/nodes/17/value", Value::Null),
    ] {
        let mut doc = branch(true, "1", "true");
        *doc["unit"].pointer_mut(path).unwrap() = bad;
        check(doc, true, None);
    }
    let mut doc = branch(true, "1", "true");
    let types = doc["unit"]["types"].as_array_mut().unwrap();
    types.last_mut().unwrap()["parameters"] = json!(["truth"]);
    check(doc, true, None);
}

#[test]
fn a_unit_match_needs_a_closed_constructor_and_a_live_variant_of_the_same_sum() {
    for (path, bad) in [
        ("/definitions/3/kind", json!("variant")),
        (
            "/definitions/3/extensions/example:links/built",
            json!("missing"),
        ),
        ("/functions/1/nodes/5/type", json!("truth")),
        ("/functions/1/nodes/5/kind", json!("pattern_binding")),
    ] {
        let mut doc = unit_match("make.a");
        *doc["unit"].pointer_mut(path).unwrap() = bad;
        check(doc, true, None);
    }
    let mut doc = unit_match("make.a");
    doc["unit"]["definitions"][0]["destructor"] = json!(true);
    check(doc, true, None);
}

#[test]
fn an_unguarded_pattern_condition_publishes_only_its_own_binding() {
    for (present, want) in [(true, 1), (false, 2)] {
        let mut doc = branch(present, "9", "true");
        let f = &mut doc["unit"]["functions"][1];
        f["nodes"][1]["children"][0] = json!("test");
        f["nodes"].as_array_mut().unwrap().retain(|n| {
            !matches!(
                n["id"].as_str(),
                Some("condition" | "guard" | "read" | "expected")
            )
        });
        for key in ["accesses", "refs"] {
            f[key]
                .as_array_mut()
                .unwrap()
                .retain(|n| n["node"] != "read");
        }
        check(doc, true, Some(want));
    }
}

#[test]
fn non_boolean_guards_and_incomplete_bindings_leave_the_branch_unknown() {
    for (i, key, bad) in [
        (1, "modifiers", json!(["conditional"])),
        (2, "operator", json!("eq")),
        (3, "children", json!(["pat"])),
        (3, "kind", json!("operator")),
        (4, "children", json!([])),
        (5, "kind", json!("pattern_wildcard")),
        (15, "children", json!(["creator"])),
    ] {
        let mut doc = branch(true, "1", "true");
        doc["unit"]["functions"][1]["nodes"][i][key] = bad;
        check(doc, true, None);
    }
    let mut doc = branch(true, "1", "true");
    doc["unit"]["functions"][1]["nodes"][6] = literal("guard", "type:u32", "integer", "1");
    check(doc, true, None);
}

#[test]
fn a_constructor_without_a_payload_cannot_match_its_own_payload_pattern() {
    let mut doc = branch(false, "1", "true");
    doc["unit"]["functions"][1]["refs"][3]["target"]["id"] = json!("make.a");
    check(doc, true, None);
    let mut doc = branch(true, "1", "true");
    let types = doc["unit"]["types"].as_array_mut().unwrap();
    let sum = types.iter_mut().find(|t| t["id"] == "sum").unwrap();
    sum["definition"] = json!("missing");
    check(doc, true, None);
}

fn with_evaluator(
    doc: Value,
    contract: PureExpressions,
    test: impl FnOnce(&mut super::Evaluator<'_, '_, '_>),
) {
    let parsed: Document = serde_json::from_value(doc).unwrap();
    with_facts(&parsed, "top", |facts| {
        test(&mut super::Evaluator {
            facts,
            profile: &contract,
            locals: Default::default(),
            parameters: Default::default(),
        });
    });
}

#[test]
fn a_variant_reference_alone_does_not_make_a_unit_pattern() {
    with_evaluator(unit_match("make.a"), constructors(true), |eval| {
        let pattern = eval.facts.body.node("first").unwrap();
        assert_eq!(eval.unit_variant(pattern, pattern.kind), Some("a"));
        let mut literal = pattern.clone();
        literal.kind = super::NodeKind::PatternLiteral;
        assert_eq!(eval.unit_variant(&literal, literal.kind), None);
    });
}

#[test]
fn a_payload_call_needs_one_argument_after_the_constructor() {
    with_evaluator(branch(true, "1", "true"), constructors(true), |eval| {
        let call = eval.facts.body.node("input").unwrap();
        let sum = eval.facts.ty(call).unwrap();
        let (constructor, argument) = eval.payload_argument(call, sum).unwrap();
        assert_eq!(constructor.id, "make.a");
        assert_eq!(argument.id, "argument");

        let mut missing = call.clone();
        missing.children.pop();
        assert!(eval.payload_argument(&missing, sum).is_none());
        let mut extra = call.clone();
        extra.children.push("expected".into());
        assert!(eval.payload_argument(&extra, sum).is_none());
    });
}

pub(super) fn with_pair(test: impl FnOnce(&mut super::Evaluator<'_, '_, '_>)) {
    with_evaluator(nested::bindings(true), nested::contract(true), test);
}
