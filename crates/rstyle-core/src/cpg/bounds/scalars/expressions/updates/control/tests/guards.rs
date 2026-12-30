mod fixtures;
mod rejections;
mod retry;
mod stored;

use super::{edge, node};
use crate::cpg::bounds::scalars::expressions::{ExactValue, result, tests::profile};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::{PureExpressions, StructuredControl, SumConstructors};
use fixtures::{conditional, fallthrough, selected};
use serde_json::{Value, json};

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    check_stored(doc, enabled, false, expected)
}

fn guard_profile(enabled: bool, stored: bool) -> PureExpressions {
    let mut roles = PureExpressions {
        ordered_patterns: true,
        local_bindings: true,
        mutable_locals: true,
        constructors: Some(SumConstructors {
            identity: "example:links".into(),
            nominal: "owner".into(),
            variant: "variant".into(),
            single_payload: ["example:sum".to_owned()].into(),
        }),
        structured_control: Some(StructuredControl {
            guarded_patterns: enabled,
            conditional_bindings: true,
            local_sum_guards: stored,
            tuple_guard_returns: false,
            tuple_guard_retries: false,
            modifiers: Default::default(),
            bottom_coercion: "example:coerce".into(),
            while_lowering: "example:pretest".into(),
        }),
        ..profile()
    };
    roles.types.insert("example:bool".to_owned());
    roles
        .operators
        .extend(["gt".to_owned(), "and".to_owned(), "lt".to_owned()]);
    roles
}

fn check_stored(doc: Value, enabled: bool, stored: bool, expected: Option<i32>) {
    evaluate(doc, guard_profile(enabled, stored), expected);
}

fn evaluate(doc: Value, roles: PureExpressions, expected: Option<i32>) {
    let doc: Document = serde_json::from_value(doc).unwrap();
    with_facts(&doc, "top", |facts| {
        let want = expected.map(|x| ("top.block".to_owned(), ExactValue::Integer(x.to_string())));
        assert_eq!(result(facts, &roles), want);
    });
}

#[test]
fn both_bindings_are_available_in_the_selected_body() {
    check(selected(2), true, Some(3));
    check(selected(0), true, Some(0));
    check(selected(2), false, None);
}

#[test]
fn a_false_test_preserves_completed_writes_but_skips_later_effects() {
    check(fallthrough(true), true, Some(1));
    check(fallthrough(false), true, Some(0));
    check(conditional(true, false), true, Some(1));
    check(conditional(false, false), true, Some(0));
    check(conditional(true, true), true, Some(1));
    check(conditional(false, true), true, Some(0));
}

#[test]
fn failed_or_finished_branches_cannot_expose_transient_bindings() {
    for mut bad in [fallthrough(true), conditional(true, false)] {
        let f = &mut bad["unit"]["functions"][1];
        for reference in f["refs"].as_array_mut().unwrap() {
            if reference["node"] == "result" {
                reference["target"]["id"] = json!("y");
            }
        }
        for access in f["accesses"].as_array_mut().unwrap() {
            if access["node"] == "result" {
                access["symbol"] = json!("y");
            }
        }
        check(bad, true, None);
    }
}

#[test]
fn constructors_require_consistent_identity_and_plain_by_value_bindings() {
    for (path, bad) in [
        (
            "/definitions/1/extensions/example:links/owner",
            json!("different"),
        ),
        ("/definitions/3/compilation", json!("different")),
        ("/functions/1/refs/2/calls_back/value", json!(true)),
        ("/functions/1/symbols/0/mutable", json!(true)),
    ] {
        let mut doc = selected(2);
        *doc["unit"].pointer_mut(path).unwrap() = bad;
        check(doc, true, None);
    }
    let mut doc = selected(2);
    node(&mut doc, "outer")["kind"] = json!("pattern_or");
    check(doc, true, None);
    let mut doc = selected(2);
    node(&mut doc, "y")["binding_mode"] = json!("shared");
    check(doc, true, None);
}

#[test]
fn missing_guard_or_fallback_edges_block_both_outcomes() {
    let mut doc = conditional(false, false);
    edge(&mut doc, "test", "true")["target"] = json!("amount");
    check(doc, true, None);
    let mut doc = selected(2);
    edge(&mut doc, "compare", "false")["target"] = json!("miss");
    check(doc, true, None);
    let mut doc = fallthrough(true);
    edge(&mut doc, "subject", "default")["kind"] = json!("case");
    check(doc, true, None);
}

#[test]
fn each_iteration_gets_a_fresh_binding_and_retests_all_conditions() {
    check(fixtures::repeating(3), true, Some(3));
    check(fixtures::repeating(2), true, Some(2));
    check(fixtures::repeating(0), true, Some(0));
    let mut bad = fixtures::repeating(3);
    edge(&mut bad, "body", "normal")["target"] = json!("make");
    check(bad, true, None);
    let mut bad = fixtures::repeating(3);
    node(&mut bad, "value")["value"]["value"] = json!("0");
    check(bad, true, Some(0));
}

#[test]
fn a_refutable_declaration_returns_only_on_mismatch() {
    check(fixtures::declaration(true), true, Some(4));
    check(fixtures::declaration(false), true, Some(7));
    check(fixtures::declaration(false), false, None);
    for (from, kind) in [("decl", "true"), ("decl", "false"), ("leave", "return")] {
        let mut bad = fixtures::declaration(true);
        edge(&mut bad, from, kind)["target"] = json!("result");
        check(bad, true, None);
    }
}

#[test]
fn a_failed_declaration_requires_a_bottom_typed_return() {
    let mut doc = fixtures::declaration(false);
    let jump = |doc: &mut Value, target: &str| {
        let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
        let leave = nodes.iter_mut().find(|n| n["id"] == "leave").unwrap();
        leave["adjustments"] = json!([{"kind":"example:coerce","target":target}]);
    };
    jump(&mut doc, super::fixtures::BOTTOM);
    check(doc.clone(), true, Some(7));
    jump(&mut doc, super::fixtures::NUMBER);
    check(doc, true, None);
}
