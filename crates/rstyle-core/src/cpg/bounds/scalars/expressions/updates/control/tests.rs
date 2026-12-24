mod examples;
mod fixtures;
mod guards;
mod rejections;
mod returning;

use crate::cpg::bounds::scalars::expressions::{ExactValue, result, tests::profile};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::{PureExpressions, StructuredControl};
use examples::{block, counted, nested, pretest};
use serde_json::{Value, json};

fn control_profile(enabled: bool) -> PureExpressions {
    let mut roles = PureExpressions {
        local_bindings: true,
        mutable_locals: true,
        structured_control: enabled.then(|| StructuredControl {
            guarded_patterns: false,
            conditional_bindings: false,
            local_sum_guards: false,
            tuple_guard_returns: false,
            tuple_guard_retries: false,
            modifiers: Default::default(),
            bottom_coercion: "example:coerce".to_owned(),
            while_lowering: "example:pretest".to_owned(),
        }),
        ..profile()
    };
    roles.types.insert("example:bool".to_owned());
    roles.operators.extend(["lt".to_owned(), "eq".to_owned()]);
    roles
}

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    let doc: Document = serde_json::from_value(doc).unwrap();
    let roles = control_profile(enabled);
    with_facts(&doc, "top", |facts| {
        let want = expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
        assert_eq!(result(facts, &roles), want);
    });
}

fn node<'a>(doc: &'a mut Value, id: &str) -> &'a mut Value {
    doc["unit"]["functions"][1]["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|n| n["id"] == id)
        .unwrap()
}

fn edge<'a>(doc: &'a mut Value, from: &str, kind: &str) -> &'a mut Value {
    doc["unit"]["functions"][1]["cfg"]["edges"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|e| e["source"] == from && e["kind"] == kind)
        .unwrap()
}

#[test]
fn a_block_exit_skips_the_remaining_writes() {
    check(block(true), true, Some(1));
    check(block(false), true, Some(3));
    check(block(true), false, None);
}

#[test]
fn a_result_payload_observes_the_current_iteration() {
    check(counted(3), true, Some(4));
    check(counted(5), true, Some(6));
    check(counted(3), false, None);
}

#[test]
fn the_destination_is_lexical_and_can_cross_an_inner_loop() {
    check(nested(true), true, Some(3));
    check(nested(false), true, Some(5));
    let mut bad = nested(true);
    node(&mut bad, "jump")["label"] = json!("absent");
    check(bad, true, None);
    let mut bad = nested(true);
    node(&mut bad, "inner")["label"] = json!("label");
    check(bad, true, None);
}

#[test]
fn sibling_branches_share_the_plan_but_have_independent_depth_limits() {
    let doc: Document = serde_json::from_value(nested(true)).unwrap();
    let roles = control_profile(true);
    with_facts(&doc, "top", |facts| {
        let eval = super::Evaluator {
            facts,
            profile: &roles,
            locals: Default::default(),
            parameters: Default::default(),
        };
        let root = facts.body.root().unwrap();
        // The shorter fallback is lowered first. The path through the inner
        // loop and its labeled break still needs all nine levels.
        let exact = eval.controlled_result(root, 9);
        assert!(matches!(exact, Some(super::Scalar::Int(3))));
        assert!(eval.controlled_result(root, 8).is_none());
    });
}

#[test]
fn an_outer_continue_retests_the_first_operand() {
    check(pretest(true), true, Some(2));
    check(pretest(false), true, Some(5));
    let mut no_iterations = pretest(true);
    node(&mut no_iterations, "limit")["value"]["value"] = json!("0");
    check(no_iterations, true, Some(0));
}

#[test]
fn every_reachable_edge_is_checked_even_if_the_test_is_constant() {
    for (mut doc, source, kind, field, replacement) in [
        (block(true), "flag", "false", "target", json!("stop")),
        (
            block(true),
            "stop",
            "break",
            "loop_role",
            json!("loop_exit"),
        ),
        (nested(true), "jump", "break", "target", json!("inner")),
        (counted(1), "body", "normal", "loop_role", Value::Null),
        (pretest(true), "test", "false", "loop_role", Value::Null),
        (pretest(true), "jump", "continue", "target", json!("test")),
        (pretest(false), "body", "normal", "target", json!("one")),
    ] {
        edge(&mut doc, source, kind)[field] = replacement;
        check(doc, true, None);
    }
}

#[test]
fn unsupported_effects_and_inconsistent_evidence_stay_unknown() {
    for (mut doc, id, path, replacement) in [
        (pretest(true), "unused", "/kind", json!("call")),
        (pretest(true), "extra", "/operator", json!("unsupported")),
        (pretest(true), "choice", "/synthetic", json!(false)),
        (pretest(true), "body", "/adjustments/0/kind", json!("other")),
        (pretest(true), "test", "/type", json!(fixtures::NUMBER)),
        (nested(true), "payload", "/type", json!(fixtures::UNIT)),
        (block(true), "stop", "/kind", json!("continue")),
        (counted(3), "extra", "/operator", json!("unknown")),
        (counted(3), "test", "/operator", json!("and")),
    ] {
        *node(&mut doc, id).pointer_mut(path).unwrap() = replacement;
        check(doc, true, None);
    }
    for (path, value) in [
        ("/signature/modifiers", json!(["suspended"])),
        ("/places/1/escapes", json!(true)),
        ("/refs/0/status", json!("unresolved")),
        ("/accesses/0/mode", json!("read")),
        ("/cfg/exits/0/kind", json!("exception")),
    ] {
        let mut bad = pretest(true);
        *bad["unit"]["functions"][1].pointer_mut(path).unwrap() = value;
        check(bad, true, None);
    }
}

#[test]
fn no_partial_result_on_overflow_or_exhaustion() {
    let mut overflow = counted(1);
    node(&mut overflow, "bonus")["value"]["value"] = json!("127");
    check(overflow, true, None);
    let mut spin = counted(1);
    node(&mut spin, "one")["value"]["value"] = json!("0");
    node(&mut spin, "amount")["value"]["value"] = json!("0");
    check(spin, true, None);
}

fn with_evaluator(
    doc: Value,
    roles: PureExpressions,
    test: impl FnOnce(&mut super::Evaluator<'_, '_, '_>),
) {
    let doc: Document = serde_json::from_value(doc).unwrap();
    with_facts(&doc, "top", |facts| {
        test(&mut super::Evaluator {
            facts,
            profile: &roles,
            locals: Default::default(),
            parameters: Default::default(),
        });
    });
}
