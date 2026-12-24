//! Where an outcome, or what a raise cuts off, stops being known.
use super::{BTreeMap, Found, Reach, STEPS, Setting, Status, arithmetic, contract, edge, flows};
use super::{Body, Integer, ending, laid_out, outcomes, sequence, survey, surveyed, unread};
use crate::cpg::bounds::scalars::expressions::tests::expression;
use crate::cpg::bounds::scalars::test_support::with_tables;
use crate::cpg::comments::CommentSyntax;
use crate::cpg::model::Document;
use crate::cpg::tree::Tables;
use crate::runtime_bounds::contracts::Contracts;
use serde_json::{Value, json};

const PATH: [&str; 4] = ["x", "y", "sum", "top.block"];

/// What the query answers for a language with these contracts.
fn answer(profile: &str, doc: &Value) -> Found {
    let doc: Document = serde_json::from_value(doc.clone()).unwrap();
    let contracts = Contracts::parse_all(&[profile]).unwrap();
    let unit = doc.unit.as_ref().unwrap();
    let tables = Tables::with_contracts(unit, &contracts).unwrap();
    let setting = Setting {
        overflow: "checked",
        whole: true,
        comments: CommentSyntax::of("rust"),
    };
    let mut found = BTreeMap::new();
    with_tables((unit, &tables), "top", |facts| {
        found = outcomes(facts, setting);
    });
    found
}

#[test]
fn a_language_without_the_contract_has_no_entries() {
    let pure = r#"
        schema = "rstyle.library-contracts/1"
        namespace = "rust"
        [pure_expressions]
        producer = { name = "example", versions = ["1"] }
        types = ["example:number"]
        operators = ["div"]
        casts = []
    "#;
    let table = r#"
        [pure_expressions.integer_outcomes]
        always = ["zero_divisor"]
        by_mode = []
        [pure_expressions.integer_outcomes.in_order]
        div = "/"
    "#;
    let doc = laid_out(flows(expression("div", 7, 0), &PATH));
    let found = answer(&format!("{pure}{table}"), &doc);
    assert_eq!(found.keys().collect::<Vec<_>>(), ["sum"]);
    let known = (found["sum"].status, found["sum"].reach);
    assert_eq!(known, (Status::Raises, Reach::Always));
    assert!(answer(pure, &doc).is_empty());
}

/// `local name = x / y; name + q`.
fn declared(doc: Value) -> Value {
    let mut doc = doc;
    let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
    nodes[7]["kind"] = json!("local_declaration");
    nodes[7]["children"] = json!(["name", "sum"]);
    nodes[7]["type"] = json!("type:u32");
    nodes.push(
        json!({"id":"name","children":[],"kind":"pattern_binding","type":"type:u32",
        "binding_mode":"value","original_kind":"name","provenance":{"origin":"source"}}),
    );
    let steps = [
        "x",
        "y",
        "sum",
        "step",
        "name",
        "p",
        "q",
        "next",
        "top.block",
    ];
    flows(doc, &steps)
}

#[test]
fn a_local_without_a_known_value_still_completes() {
    let doc = declared(unread(sequence((7, 2)), "x"));
    let found = survey(doc, &contract(), ("checked", true));
    let divided = (Status::Completes, None, None, None);
    assert_eq!(ending(&found["sum"]), divided);
    assert_eq!(found["next"].reach, Reach::Always);
}

/// `start; local known = 2; known + 3`
fn adds_after(start: Body, declared: &[&str]) -> Found {
    let read = json!({"node":"p","symbol":"known.symbol","mode":"read"});
    let body = start
        .literal("two", "type:u32", 2)
        .declared("known", "type:u32", &["known", "two"])
        .read("p", "type:u32", "known")
        .with("accesses", read)
        .literal("q", "type:u32", 3)
        .sum("sum", &["p", "q"]);
    let steps = [declared, &["known.declared", "sum"]].concat();
    let body = body.block("top.block", "type:u32", &steps);
    surveyed(&body.document(), &contract(), ("checked", true))
}

#[test]
fn a_local_declared_without_a_value_ends_what_is_known() {
    let alone = &adds_after(Body::new(), &[])["sum"];
    let added = (Status::Completes, None, None, Some("5"));
    assert_eq!((ending(alone), alone.reach), (added, Reach::Always));

    let late = Body::new().declared("late", "type:u32", &["late"]);
    let after = &adds_after(late, &["late.declared"])["sum"];
    let unknown = (Status::Unknown, None, None, None);
    assert_eq!((ending(after), after.reach), (unknown, Reach::Unknown));
}

#[test]
fn an_operation_or_an_operand_of_another_kind_has_no_entry() {
    for (op, others) in [
        ("div", &[1, 2, 3][..]),
        ("div", &[1]),
        ("div", &[2]),
        ("div", &[3]),
        ("shl", &[3]),
    ] {
        let mut doc = flows(expression(op, 7, 0), &PATH);
        let types = doc["unit"]["types"].as_array_mut().unwrap();
        types.push(json!({"id":"real","kind":"float","key":"example:number",
            "spelling":"real","bits":64}));
        let found = survey(doc.clone(), &contract(), ("checked", true));
        assert_eq!(found.keys().collect::<Vec<_>>(), ["sum"]);
        for at in others {
            doc["unit"]["functions"][1]["nodes"][*at]["type"] = json!("real");
        }
        let found = survey(doc, &contract(), ("checked", true));
        assert!(found.is_empty(), "{op} {others:?}");
    }
}

/// How far the operation after `7 / 0` gets when the flow has one more edge.
fn next_with(from: &str, to: &str) -> Reach {
    let mut doc = flows(sequence((7, 0)), &STEPS);
    let edges = &mut doc["unit"]["functions"][1]["cfg"]["edges"];
    let more = edge(90, from, to, "false");
    edges.as_array_mut().unwrap().push(more);
    let found = survey(doc, &contract(), ("checked", true));
    let first = (found["sum"].status, found["sum"].reach);
    assert_eq!(first, (Status::Raises, Reach::Always), "{from} {to}");
    found["next"].reach
}

#[test]
fn both_ways_through_a_branch_after_a_raise_are_cut_off() {
    // `p` and `q` meet again before the next operation.
    assert_eq!(next_with("step", "q"), Reach::Never);
}

#[test]
fn a_flow_that_leads_back_to_a_raise_cuts_nothing_off() {
    assert_eq!(next_with("step", "in"), Reach::Unknown);
}

#[test]
fn a_block_apart_within_another_has_no_entries() {
    let mut doc = sequence((7, 0));
    let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
    for (id, child) in [("outer", "inner"), ("inner", "sum")] {
        nodes.push(
            json!({"id":id,"children":[child],"kind":"block","type":"type:u32",
            "original_kind":"block","modifiers":["early"],"provenance":{"origin":"source"}}),
        );
    }
    nodes[7]["children"] = json!(["outer"]);
    let steps = [
        "x",
        "y",
        "sum",
        "inner",
        "outer",
        "step",
        "p",
        "q",
        "next",
        "top.block",
    ];
    let found = survey(flows(doc, &steps), &contract(), ("checked", true));
    assert_eq!(found.keys().collect::<Vec<_>>(), ["next"]);
    assert_eq!(found["next"].reach, Reach::Unknown);
}

#[test]
fn an_operand_past_every_signed_value_has_no_signed_result() {
    let byte = Integer {
        bits: 8,
        signed: true,
    };
    let large = arithmetic::Word::from(u128::MAX);
    let one = arithmetic::Word::from(1_i128);
    for operands in [[large, one], [one, large]] {
        let operands = operands.map(Some);
        let found = arithmetic::exact("add", &operands, byte);
        assert_eq!(found, arithmetic::Exact::Unknown);
    }
}
