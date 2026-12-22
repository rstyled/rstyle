//! Perturb one fact in an otherwise accepted tree. A detached site, a stale
//! transfer or an impossible type must not yield a partial scalar result.
use super::super::{Action, Edge, Frame, Lowering, Program};
use super::fixtures::{BOOL, BOTTOM, NUMBER, UNIT, number};
use super::{block, check, control_profile, counted, edge, nested, node, pretest, with_evaluator};
use serde_json::json;

#[test]
fn each_program_has_one_exit_and_starts_at_its_first_operand() {
    let mut doc = block(false);
    doc["unit"]["functions"][1]["cfg"]["exits"] = json!([]);
    check(doc, true, None);

    let mut doc = block(false);
    edge(&mut doc, "entry", "normal")["target"] = json!("one");
    check(doc, true, None);

    let mut doc = block(false);
    doc["unit"]["functions"][1]["nodes"]
        .as_array_mut()
        .unwrap()
        .push(number("detached", 4));
    check(doc, true, None);
}

#[test]
fn transfers_are_unique_by_identity_and_by_endpoints() {
    for same_id in [true, false] {
        let mut doc = block(true);
        let mut copy = edge(&mut doc, "flag", "false").clone();
        if same_id {
            copy["target"] = json!("stop");
        } else {
            copy["id"] = json!("new-edge");
        }
        doc["unit"]["functions"][1]["cfg"]["edges"]
            .as_array_mut()
            .unwrap()
            .push(copy);
        check(doc, true, None);
    }
}

#[test]
fn a_reachable_loop_body_cannot_claim_to_diverge() {
    let mut doc = pretest(false);
    node(&mut doc, "body")["type"] = json!(BOTTOM);
    check(doc, true, None);
}

#[test]
fn one_mutable_binding_needs_unique_accesses_and_all_write_places() {
    for (path, value) in [
        ("/symbols/0/mutable", json!(false)),
        ("/symbols/0/node", json!("declare")),
        ("/accesses/1/node", json!("slot")),
    ] {
        let mut doc = block(true);
        *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = value;
        check(doc, true, None);
    }
    let mut doc = block(true);
    doc["unit"]["functions"][1]["places"]
        .as_array_mut()
        .unwrap()
        .pop();
    check(doc, true, None);

    let mut doc = block(true);
    let mut other = node(&mut doc, "slot").clone();
    other["id"] = json!("unrecorded");
    doc["unit"]["functions"][1]["nodes"]
        .as_array_mut()
        .unwrap()
        .push(other);
    check(doc, true, None);
}

#[test]
fn a_pretest_suffix_must_be_exact_even_when_the_loop_is_skipped() {
    for (id, field, bad) in [
        (
            "choice",
            "provenance",
            json!({"origin":"desugaring","construct":"example:other"}),
        ),
        ("choice", "type", json!(NUMBER)),
        ("leave", "children", json!([])),
        ("leave", "type", json!(UNIT)),
        ("unused", "label", json!("label")),
        (
            "unused",
            "adjustments",
            json!([
                {"kind":"example:coerce","target":UNIT},
                {"kind":"example:coerce","target":UNIT}
            ]),
        ),
    ] {
        let mut doc = pretest(true);
        node(&mut doc, "limit")["value"]["value"] = json!("0");
        node(&mut doc, id)[field] = bad;
        check(doc, true, None);
    }
}

#[test]
fn a_pretest_suffix_stops_at_a_bottom_break_without_a_payload() {
    let suffix = |doc, expected: Option<usize>| {
        with_evaluator(doc, control_profile(true), |eval| {
            assert_eq!(eval.while_suffix("scaffold"), expected);
        });
    };
    let mut doc = pretest(true);
    node(&mut doc, "unused")["adjustments"] = json!(null);
    suffix(doc.clone(), Some(5));
    let mut wrong = doc.clone();
    node(&mut wrong, "unused")["type"] = json!(UNIT);
    suffix(wrong, None);
    // Check the terminal itself before the whole-tree node count can reject the extra child.
    node(&mut doc, "unused")["children"] = json!(["payload"]);
    doc["unit"]["functions"][1]["nodes"]
        .as_array_mut()
        .unwrap()
        .push(number("payload", 7));
    suffix(doc, None);
}

#[test]
fn a_declaration_must_be_the_source_prefix_and_bind_its_initializer() {
    for (id, field, bad) in [
        (
            "top.block",
            "children",
            json!(["closed", "declare", "result"]),
        ),
        ("declare", "synthetic", json!(true)),
        ("declare", "children", json!(["slot"])),
    ] {
        let mut doc = block(false);
        node(&mut doc, id)[field] = bad;
        check(doc, true, None);
    }
}

#[test]
fn a_statement_has_one_source_effect_and_jumps_have_bottom_type() {
    for (id, field, bad) in [
        ("closed", "synthetic", json!(true)),
        ("closed", "children", json!([])),
        ("scope", "type", json!(NUMBER)),
        ("if", "kind", json!("call")),
        ("if", "children", json!(["flag"])),
        ("stop", "type", json!(UNIT)),
    ] {
        let mut doc = block(true);
        node(&mut doc, id)[field] = bad;
        check(doc, true, None);
    }
}

#[test]
fn a_scalar_loop_needs_a_real_effect_body_and_one_typed_branch() {
    for (id, field, bad) in [
        ("outer", "synthetic", json!(true)),
        ("outer", "children", json!([])),
        ("body", "type", json!(BOOL)),
        ("body", "synthetic", json!(true)),
        ("then", "type", json!(NUMBER)),
        ("then", "children", json!([])),
        ("extra", "type", json!(NUMBER)),
    ] {
        let mut doc = counted(3);
        node(&mut doc, id)[field] = bad;
        check(doc, true, None);
    }
}

#[test]
fn unsupported_compound_writes_and_non_eager_payloads_block_the_result() {
    for (id, field, bad) in [
        ("first", "synthetic", json!(true)),
        ("add", "operator", json!("div")),
        ("payload", "operator", json!("shl")),
    ] {
        let mut doc = counted(3);
        node(&mut doc, id)[field] = bad;
        check(doc, true, None);
    }
}

#[test]
fn a_character_is_a_known_scalar_but_not_an_eager_integer_operand() {
    let mut doc = counted(3);
    doc["unit"]["types"].as_array_mut().unwrap().push(json!({
        "id":"letter", "key":"example:letter", "spelling":"letter", "kind":"char"
    }));
    node(&mut doc, "bonus")["type"] = json!("letter");
    node(&mut doc, "bonus")["value"] = json!({"kind":"char","value":"a"});
    let mut roles = control_profile(true);
    roles.types.insert("example:letter".into());
    with_evaluator(doc, roles, |eval| {
        let root = eval.facts.body.root().unwrap();
        assert!(eval.controlled_result(root, 32).is_none());
    });
}

#[test]
fn non_result_blocks_need_an_effect_type_before_lowering() {
    let mut doc = nested(true);
    node(&mut doc, "branch")["type"] = json!(BOOL);
    with_evaluator(doc, control_profile(true), |eval| {
        let block = eval.facts.body.node("branch").unwrap();
        let mut plan = Program::default();
        let mut lower = Lowering {
            plan: &mut plan,
            depth: 32,
        };
        assert!(
            eval.control_block(block, Edge::normal("exit"), &mut lower)
                .is_none()
        );
    });
}

#[test]
fn execution_rejects_a_numeric_branch_and_a_second_local_initialization() {
    with_evaluator(block(true), control_profile(true), |eval| {
        let mut frame = Frame::default();
        let slot = eval.facts.body.node("slot").unwrap();
        let one = eval.facts.body.node("one").unwrap();
        let no = Edge::normal("if");
        let test = Action::Branch(one, Edge::normal("stop"));
        assert!(eval.execute_action((test, no), &mut frame, 32).is_none());
        let declare = (Action::Declare(slot, one), no);
        assert!(eval.execute_action(declare, &mut frame, 32).is_some());
        assert!(eval.execute_action(declare, &mut frame, 32).is_none());
        assert!(frame.result.is_none());
    });
}
