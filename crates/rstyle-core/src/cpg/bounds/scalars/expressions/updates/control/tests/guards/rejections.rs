//! Invalid guard evidence must be rejected even on the untaken branch.
use super::super::super::{Action, Edge, Lowering, Program};
use super::super::fixtures::{BOTTOM, NUMBER};
use super::super::with_evaluator;
use super::fixtures::{conditional, declaration, fallthrough, selected};
use super::{check, evaluate, guard_profile, node};
use serde_json::json;

#[test]
fn a_guarded_choice_requires_both_arms_and_an_unconditional_fallback() {
    for (id, field, bad) in [
        ("choice", "children", json!(["subject", "candidate"])),
        ("candidate", "children", json!(["outer", "guard"])),
        ("fallback", "children", json!(["any"])),
        ("any", "synthetic", json!(true)),
        ("chain", "type", json!(NUMBER)),
        ("compare", "type", json!(NUMBER)),
    ] {
        let mut doc = selected(2);
        node(&mut doc, id)[field] = bad;
        check(doc, true, None);
    }
}

#[test]
fn the_first_arm_needs_a_binding_even_if_the_guard_fails() {
    let mut doc = fallthrough(false);
    let candidate = node(&mut doc, "x");
    candidate["kind"] = json!("pattern_wildcard");
    candidate.as_object_mut().unwrap().remove("binding_mode");
    let f = &mut doc["unit"]["functions"][1];
    f["symbols"]
        .as_array_mut()
        .unwrap()
        .retain(|s| s["id"] != "x");
    f["accesses"]
        .as_array_mut()
        .unwrap()
        .retain(|a| a["symbol"] != "x");
    check(doc, true, None);
}

#[test]
fn effectful_guards_need_one_source_write_and_a_boolean_tail() {
    for (id, field, bad) in [
        ("effects", "children", json!(["write"])),
        ("flag", "type", json!(NUMBER)),
        ("add", "synthetic", json!(true)),
    ] {
        let mut doc = conditional(false, true);
        node(&mut doc, id)[field] = bad;
        check(doc, true, None);
    }
}

#[test]
fn guard_writes_require_a_mutable_local_and_a_unique_place_and_access() {
    for (path, bad) in [
        ("/symbols", json!([])),
        ("/symbols/0/kind", json!("parameter")),
        ("/symbols/1/mutable", json!(false)),
        ("/accesses/1/node", json!("y")),
        ("/places", json!([])),
    ] {
        let mut doc = conditional(true, false);
        *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = bad;
        check(doc, true, None);
    }
    let mut roles = guard_profile(true, false);
    roles.mutable_locals = false;
    evaluate(conditional(true, false), roles, None);
}

#[test]
fn a_successful_pattern_cannot_hide_an_invalid_failure_transfer() {
    let adjustment = json!({"kind":"example:coerce", "target":BOTTOM});
    for (id, field, bad) in [
        ("decl", "type", json!(NUMBER)),
        ("fallback", "synthetic", json!(true)),
        ("leave", "kind", json!("break")),
        ("leave", "adjustments", json!([adjustment, adjustment])),
    ] {
        let mut doc = declaration(true);
        node(&mut doc, id)[field] = bad;
        check(doc, true, None);
    }
}

#[test]
fn a_refutable_declaration_requires_one_binding_and_one_return_exit() {
    for (path, extra) in [
        (
            "/symbols",
            json!({"id":"other","kind":"local","name":"other","scope":"top",
            "node":"other","type":NUMBER,"mutable":false}),
        ),
        ("/cfg/exits", json!({"id":"other","kind":"exception"})),
    ] {
        let mut doc = declaration(false);
        let f = &mut doc["unit"]["functions"][1];
        let list = f.pointer_mut(path).unwrap();
        list.as_array_mut().unwrap().push(extra);
        with_evaluator(doc, guard_profile(true, false), |eval| {
            let declaration = eval.facts.body.node("decl").unwrap();
            let mut plan = Program::default();
            let mut lower = Lowering {
                plan: &mut plan,
                depth: 32,
            };
            let next = Edge::normal("result");
            assert!(
                eval.branch_declaration(declaration, next, &mut lower)
                    .is_none()
            );
        });
    }
}

#[test]
fn sum_inputs_are_limited_to_the_constructor_and_its_optional_argument() {
    with_evaluator(declaration(true), guard_profile(true, false), |eval| {
        let body = eval.facts.body;
        let mut plan = Program::default();
        let mut lower = Lowering {
            plan: &mut plan,
            depth: 32,
        };
        let action = (Action::Join, Edge::normal("decl"));
        assert!(
            eval.sum_input(body.node("miss").unwrap(), action, &mut lower)
                .is_none()
        );
        assert_eq!(
            eval.sum_input(body.node("input").unwrap(), action, &mut lower),
            Some("make")
        );
    });
}

#[test]
fn a_match_arm_must_bind_its_payload_by_value() {
    let mut doc = fallthrough(false);
    node(&mut doc, "x")["binding_mode"] = json!("shared");
    with_evaluator(doc, guard_profile(true, false), |eval| {
        let choice = eval.facts.body.node("choice").unwrap();
        let mut plan = Program::default();
        let mut lower = Lowering {
            plan: &mut plan,
            depth: 32,
        };
        assert!(
            eval.guarded_match(choice, Edge::normal("top.block"), &mut lower)
                .is_none()
        );
    });
}
