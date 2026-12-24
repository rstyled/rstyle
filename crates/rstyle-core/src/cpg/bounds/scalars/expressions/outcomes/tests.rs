use super::super::tests::{expression, profile};
use super::*;
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::PureExpressions;
use serde_json::{Value, json};

mod body;
mod layout;
mod limits;
pub(super) use body::{Body, from_borrow, from_list, from_view};
pub(super) use layout::{laid_out, placed};

pub(super) type Found = BTreeMap<String, Outcome>;

pub(super) fn roles() -> PureExpressions {
    let mut roles = profile();
    let more = ["sub", "mul", "bit_and", "gt"].map(String::from);
    roles.operators.extend(more);
    roles.local_bindings = true;
    roles
}

pub(super) fn contract() -> IntegerOutcomes {
    toml::from_str(
        r#"
        always = ["zero_divisor", "quotient_out_of_range"]
        by_mode = ["result_out_of_range", "distance_out_of_range"]
        masked_distance = true
        transparent_modifiers = ["plain"]
        in_order = { neg = "-", add = "+", sub = "-", mul = "*", div = "/", rem = "%", shl = "<<", shr = ">>", gt = ">", bit_and = "&" }
    "#,
    )
    .unwrap()
}

/// `order` is the body's straight-line path; anything else is reached by no edge.
pub(super) fn flows(mut doc: Value, order: &[&str]) -> Value {
    let path: Vec<_> = ["in"].iter().chain(order).chain(&["out"]).collect();
    let edges: Vec<_> = path
        .windows(2)
        .enumerate()
        .map(|(at, ends)| edge(at, ends[0], ends[1], "normal"))
        .collect();
    doc["unit"]["functions"][1]["cfg"] =
        json!({"entry":"in","exits":[{"id":"out","kind":"normal"}],"edges":edges});
    doc
}

pub(super) fn edge(at: usize, from: &str, to: &str, kind: &str) -> Value {
    json!({"id":format!("e{at}"),"source":from,"target":to,"kind":kind})
}

/// The outcomes of a body whose text is what its tree says.
fn survey(doc: Value, contract: &IntegerOutcomes, setting: (&str, bool)) -> Found {
    surveyed(&laid_out(doc), contract, setting)
}

pub(super) fn surveyed(
    doc: &Value,
    contract: &IntegerOutcomes,
    (overflow, whole): (&str, bool),
) -> Found {
    let doc: Document = serde_json::from_value(doc.clone()).unwrap();
    let setting = Setting {
        overflow,
        whole,
        comments: CommentSyntax::of("rust"),
    };
    let (mut found, roles) = (BTreeMap::new(), roles());
    with_facts(&doc, "top", |facts| {
        assert!(outcomes(facts, setting).is_empty(), "unregistered producer");
        let eval = Evaluator {
            facts,
            profile: &roles,
            locals: Default::default(),
            parameters: Default::default(),
        };
        let mut survey = Survey::new(eval, contract, Part::body(setting), setting);
        survey.follow();
        found = survey.by_node(Survey::outcome);
    });
    found
}

/// The one operation of `a op b` on signed bytes, evaluated by every run.
fn only(op: &str, (a, b): (i32, i32), overflow: &str) -> Outcome {
    let doc = flows(expression(op, a, b), &["x", "y", "sum", "top.block"]);
    let mut found = survey(doc, &contract(), (overflow, true));
    assert_eq!(found.len(), 1);
    found.remove("sum").unwrap()
}

type Ending<'a> = (Status, Option<Cause>, Option<Policy>, Option<&'a str>);

fn ending(outcome: &Outcome) -> Ending<'_> {
    let result = outcome.result.as_deref();
    (outcome.status, outcome.cause, outcome.policy, result)
}

#[test]
fn a_division_without_a_quotient_raises_in_every_mode() {
    for overflow in ["checked", "wrapping", "undefined", ""] {
        for op in ["div", "rem"] {
            let zero = only(op, (7, 0), overflow);
            let raised = |cause| (Status::Raises, Some(cause), Some(Policy::Always), None);
            assert_eq!(ending(&zero), raised(Cause::ZeroDivisor));
            assert_eq!(zero.reach, Reach::Always);
            let least = only(op, (-128, -1), overflow);
            assert_eq!(ending(&least), raised(Cause::QuotientOutOfRange));

            let result = if op == "div" { "127" } else { "0" };
            let near = only(op, (-127, -1), overflow);
            assert_eq!(ending(&near), (Status::Completes, None, None, Some(result)));
        }
    }
}

#[test]
fn the_exact_operands_are_named_in_order() {
    let fact = only("div", (-128, -1), "checked");
    let operands = fact
        .operands
        .iter()
        .map(|o| (o.node.as_str(), o.value.as_deref()));
    assert_eq!(
        operands.collect::<Vec<_>>(),
        [("x", Some("-128")), ("y", Some("-1"))]
    );
    assert_eq!(
        (fact.operation.as_str(), fact.bits, fact.signed),
        ("div", 8, true)
    );
}

#[test]
fn the_unit_decides_what_an_out_of_range_result_does() {
    for (op, operands, wrapped, cause) in [
        ("add", (127, 1), "-128", Cause::ResultOutOfRange),
        ("sub", (-128, 1), "127", Cause::ResultOutOfRange),
        ("mul", (100, 3), "44", Cause::ResultOutOfRange),
        ("shl", (3, 9), "6", Cause::DistanceOutOfRange),
        ("shr", (-64, -1), "-1", Cause::DistanceOutOfRange),
    ] {
        let end = |overflow| only(op, operands, overflow);
        let by_mode = |status, result| (status, Some(cause), Some(Policy::UnitMode), result);
        assert_eq!(ending(&end("checked")), by_mode(Status::Raises, None));
        assert_eq!(
            ending(&end("wrapping")),
            by_mode(Status::Wraps, Some(wrapped))
        );
        for other in ["undefined", "trapping", ""] {
            assert_eq!(
                ending(&end(other)),
                by_mode(Status::Unknown, None),
                "{op} {other}"
            );
        }
    }
}

#[test]
fn a_cause_or_a_reduction_the_contract_omits_stays_unknown() {
    let doc = |op, a, b| flows(expression(op, a, b), &["x", "y", "sum", "top.block"]);
    let mut omitted = contract();
    omitted.always.clear();
    let zero = survey(doc("div", 1, 0), &omitted, ("checked", true));
    assert_eq!(
        ending(&zero["sum"]),
        (Status::Unknown, Some(Cause::ZeroDivisor), None, None)
    );

    let mut unmasked = contract();
    unmasked.masked_distance = false;
    let far = survey(doc("shl", 1, 8), &unmasked, ("wrapping", true));
    assert_eq!(far["sum"].status, Status::Unknown);
    let checked = survey(doc("shl", 1, 8), &unmasked, ("checked", true));
    assert_eq!(checked["sum"].status, Status::Raises);

    let mut wrapped = contract();
    wrapped.by_mode.insert(Cause::ZeroDivisor);
    wrapped.always.clear();
    let zero = survey(doc("div", 1, 0), &wrapped, ("wrapping", true));
    assert_eq!(
        zero["sum"].status,
        Status::Unknown,
        "a quotient by zero has no low bits"
    );
}

/// Replace a literal with a read of something no value is known for.
fn unread(mut doc: Value, id: &str) -> Value {
    let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
    let node = nodes.iter_mut().find(|n| n["id"] == id).unwrap();
    node["kind"] = json!("identifier");
    node.as_object_mut().unwrap().remove("value");
    doc
}

#[test]
fn an_operand_that_is_not_known_is_not_an_exception() {
    let order = ["x", "y", "sum", "top.block"];
    let run = |doc| survey(flows(doc, &order), &contract(), ("checked", true)).remove("sum");
    let divisor = run(unread(expression("div", 7, 0), "y")).unwrap();
    assert_eq!(ending(&divisor), (Status::Unknown, None, None, None));
    assert_eq!(divisor.operands[1].value, None);
    assert_eq!(divisor.reach, Reach::Always);

    // The divisor alone settles this one.
    let dividend = run(unread(expression("div", 7, 0), "x")).unwrap();
    assert_eq!(dividend.status, Status::Raises);
    assert_eq!(dividend.operands[0].value, None);
    let least = run(unread(expression("rem", -128, -1), "x")).unwrap();
    assert_eq!(least.status, Status::Unknown);
}

/// `x / y; p + q`, in a block whose value is the sum.
pub(super) fn sequence((a, b): (i32, i32)) -> Value {
    let mut doc = expression("div", a, b);
    let mut second = expression("add", 1, 2);
    let later = second["unit"]["functions"][1]["nodes"]
        .as_array_mut()
        .unwrap();
    let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
    for (from, to) in [(1, "next"), (2, "p"), (3, "q")] {
        let mut node = later[from].take();
        node["id"] = json!(to);
        nodes.push(node);
    }
    nodes[4]["children"] = json!(["p", "q"]);
    nodes.push(
        json!({"id":"step","children":["sum"],"kind":"expression_statement",
        "original_kind":"step","provenance":{"origin":"source"}}),
    );
    nodes[0]["children"] = json!(["step", "next"]);
    doc
}

pub(super) const STEPS: [&str; 8] = ["x", "y", "sum", "step", "p", "q", "next", "top.block"];

#[test]
fn nothing_after_a_raise_is_reached() {
    let run = |operands| {
        survey(
            flows(sequence(operands), &STEPS),
            &contract(),
            ("wrapping", true),
        )
    };
    let raised = run((7, 0));
    assert_eq!(raised["sum"].reach, Reach::Always);
    assert_eq!(
        (raised["next"].reach, raised["next"].status),
        (Reach::Never, Status::Completes)
    );

    let went_on = run((7, 2));
    assert_eq!(went_on["next"].reach, Reach::Always);
}

#[test]
fn an_operation_that_might_raise_leaves_the_rest_undecided() {
    let doc = flows(unread(sequence((7, 0)), "y"), &STEPS);
    let found = survey(doc, &contract(), ("checked", true));
    assert_eq!(found["sum"].reach, Reach::Always);
    assert_eq!(found["next"].reach, Reach::Unknown);
}

#[test]
fn a_branch_or_an_unlisted_edge_leaves_the_rest_undecided() {
    let mut branched = flows(sequence((7, 0)), &STEPS);
    let edges = &mut branched["unit"]["functions"][1]["cfg"]["edges"];
    let second = edge(90, "x", "p", "false");
    edges.as_array_mut().unwrap().push(second);
    let found = survey(branched, &contract(), ("checked", true));
    assert_eq!(
        (found["sum"].reach, found["sum"].status),
        (Reach::Unknown, Status::Raises)
    );
    assert_eq!(found["next"].reach, Reach::Unknown);

    let mut other = flows(sequence((7, 0)), &STEPS);
    other["unit"]["functions"][1]["cfg"]["edges"][1]["kind"] = json!("true");
    let found = survey(other, &contract(), ("checked", true));
    assert_eq!(found["sum"].reach, Reach::Unknown);
}

#[test]
fn a_body_with_something_missing_reaches_nothing() {
    let doc = flows(sequence((7, 0)), &STEPS);
    let found = survey(doc.clone(), &contract(), ("checked", false));
    assert!(found.values().all(|fact| fact.reach == Reach::Unknown));
    assert_eq!(found["sum"].status, Status::Raises);

    let mut unlinked = doc;
    unlinked["unit"]["functions"][1]["cfg"]["edges"] = json!([]);
    let found = survey(unlinked, &contract(), ("checked", true));
    assert!(found.values().all(|fact| fact.reach == Reach::Unknown));
}

#[test]
fn a_flow_that_skips_part_of_the_tree_decides_nothing_after_it() {
    let doc = flows(sequence((7, 0)), &["x", "sum", "step", "next", "top.block"]);
    let found = survey(doc, &contract(), ("checked", true));
    assert_eq!(found["sum"].status, Status::Raises);
    assert!(found.values().all(|fact| fact.reach == Reach::Unknown));

    // An operation the flow leaves out isn't known to come after the one that raises.
    let doc = flows(sequence((7, 0)), &["x", "y", "sum", "step"]);
    let found = survey(doc, &contract(), ("checked", true));
    assert_eq!(
        (found["sum"].reach, found["next"].reach),
        (Reach::Always, Reach::Unknown)
    );
}

#[test]
fn a_cycle_ends_the_path() {
    let mut doc = flows(sequence((7, 2)), &["x", "y", "sum", "step"]);
    let edges = doc["unit"]["functions"][1]["cfg"]["edges"]
        .as_array_mut()
        .unwrap();
    edges[4]["target"] = json!("x");
    let found = survey(doc, &contract(), ("checked", true));
    assert_eq!(
        (found["sum"].reach, found["next"].reach),
        (Reach::Unknown, Reach::Unknown),
        "the tree has no loop"
    );
}

#[test]
fn a_block_that_runs_apart_has_no_entries() {
    let mut doc = sequence((127, 1));
    let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
    nodes[1]["operator"] = json!("add");
    nodes.push(
        json!({"id":"inner","children":["sum"],"kind":"block","type":"type:u32",
        "original_kind":"block","modifiers":["early"],"provenance":{"origin":"source"}}),
    );
    nodes[7]["children"] = json!(["inner"]);
    let steps = [
        "x",
        "y",
        "sum",
        "inner",
        "step",
        "p",
        "q",
        "next",
        "top.block",
    ];
    let found = survey(flows(doc.clone(), &steps), &contract(), ("wrapping", true));
    assert_eq!(found.keys().collect::<Vec<_>>(), ["next"]);
    assert_eq!(found["next"].reach, Reach::Unknown);

    doc["unit"]["functions"][1]["nodes"][8]["modifiers"] = json!(["plain"]);
    let found = survey(flows(doc, &steps), &contract(), ("wrapping", true));
    assert_eq!(
        (found["sum"].status, found["next"].reach),
        (Status::Wraps, Reach::Always)
    );
}

#[test]
fn a_literal_minimum_is_in_range_and_a_negated_one_is_not() {
    let mut literal = expression("neg", 128, 0);
    let nodes = literal["unit"]["functions"][1]["nodes"]
        .as_array_mut()
        .unwrap();
    nodes[1]["children"] = json!(["x"]);
    let steps = ["x", "sum", "top.block"];
    let fact = &survey(
        flows(literal.clone(), &steps),
        &contract(),
        ("checked", true),
    )["sum"];
    assert_eq!(ending(fact), (Status::Completes, None, None, Some("-128")));
    // The magnitude alone is no value of the type.
    assert_eq!(fact.operands[0].value, None);

    let nodes = literal["unit"]["functions"][1]["nodes"]
        .as_array_mut()
        .unwrap();
    nodes[1]["id"] = json!("low");
    let mut outer = nodes[1].clone();
    (outer["id"], outer["children"]) = (json!("sum"), json!(["low"]));
    nodes.push(outer);
    let steps = ["x", "low", "sum", "top.block"];
    let fact = &survey(flows(literal, &steps), &contract(), ("wrapping", true))["sum"];
    assert_eq!(fact.operands[0].value.as_deref(), Some("-128"));
    let wrapped = (
        Status::Wraps,
        Some(Cause::ResultOutOfRange),
        Some(Policy::UnitMode),
    );
    assert_eq!(
        ending(fact),
        (wrapped.0, wrapped.1, wrapped.2, Some("-128"))
    );
}

#[test]
fn a_literal_past_the_signed_range_is_an_exact_operand() {
    let mut doc = flows(expression("add", 0, 1), &["x", "y", "sum", "top.block"]);
    let ty = &mut doc["unit"]["types"][1];
    (ty["bits"], ty["signed"]) = (json!(128), json!(false));
    let nodes = &mut doc["unit"]["functions"][1]["nodes"];
    nodes[2]["value"]["value"] = json!(u128::MAX.to_string());
    let fact = &survey(doc.clone(), &contract(), ("wrapping", true))["sum"];
    assert_eq!(
        fact.operands[0].value.as_deref(),
        Some("340282366920938463463374607431768211455")
    );
    assert_eq!(
        (fact.status, fact.result.as_deref()),
        (Status::Wraps, Some("0"))
    );

    doc["unit"]["functions"][1]["nodes"][2]["value"]["value"] = json!("1e40");
    let fact = &survey(doc, &contract(), ("wrapping", true))["sum"];
    assert_eq!(
        (fact.status, &fact.operands[0].value),
        (Status::Unknown, &None)
    );
}

#[test]
fn only_built_in_operations_on_agreeing_integers_have_entries() {
    let base = flows(expression("div", 7, 0), &["x", "y", "sum", "top.block"]);
    let empty = |doc| survey(doc, &contract(), ("checked", true)).is_empty();
    assert!(!empty(base.clone()));
    for (field, value) in [
        ("operator", json!("bit_and")),
        ("operator", json!("pow")),
        ("children", json!(["x"])),
        ("adjustments", json!([{"kind":"deref"}])),
        ("synthetic", json!(true)),
        ("kind", json!("call")),
    ] {
        let mut doc = base.clone();
        doc["unit"]["functions"][1]["nodes"][1][field] = value;
        assert!(empty(doc), "{field}");
    }

    let mut wider = base.clone();
    let types = wider["unit"]["types"].as_array_mut().unwrap();
    types.push(json!({"id":"wide","kind":"integer","key":"example:number",
        "spelling":"wide","signed":true,"bits":16}));
    wider["unit"]["functions"][1]["nodes"][3]["type"] = json!("wide");
    assert!(empty(wider.clone()));
    wider["unit"]["functions"][1]["nodes"][1]["operator"] = json!("shl");
    assert!(!empty(wider), "a distance has its own type");

    let mut called = base;
    called["unit"]["functions"][1]["refs"] =
        json!([{"node":"sum","status":"resolved","target":{"kind":"definition","id":"top"}}]);
    assert!(empty(called), "a user-defined operator");
}
