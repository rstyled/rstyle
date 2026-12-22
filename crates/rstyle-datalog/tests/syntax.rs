use std::path::PathBuf;

use rstyle_datalog::CpgEngine;
use serde_json::{Value, json};

fn engine(fixture: &str, source: &str) -> CpgEngine {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../rstyle-core/src/cpg/testdata")
        .join(fixture);
    CpgEngine::from_paths_for_query(&[path], source).unwrap()
}

fn query(fixture: &str, source: &str) -> Value {
    let report = engine(fixture, source).run(source).unwrap();
    json!(report.tables[0].rows)
}

#[test]
fn syntax_alone_emits_one_condition_per_branch_and_one_outcome_per_boolean_edge() {
    let engine = engine("example.cpg.json", "branch_condition(F, B, C)");
    assert_eq!(
        json!(engine.counts()),
        json!({
            "branch_condition": 3,
            "branch_taken": 6,
            "operator": 5,
            "operand": 9
        })
    );
}

#[test]
fn short_circuit_operands_branch_at_their_own_cfg_nodes() {
    let rows = query(
        "example.cpg.json",
        r#"
        branch_condition("example::count", Branch, Branch),
        operator("example::count", Branch, Op),
        branch_taken("example::count", Branch, Target, Truth),
        cfg_edge("example::count", Branch, Target, Kind, _)
        "#,
    );
    assert_eq!(
        rows,
        json!([
            ["count.cond", "and", "count.if", 0, "false"],
            ["count.cond", "and", "count.total_write", 1, "true"],
            ["count.gt", "gt", "count.cond", 0, "false"],
            ["count.gt", "gt", "count.total_read", 1, "true"]
        ])
    );
}

#[test]
fn unary_binary_and_compound_operators_preserve_operand_order() {
    let rows = query(
        "example.cpg.json",
        r#"
        operator("example::count", Node, Op),
        operand("example::count", Node, Pos, Child)
        "#,
    );
    assert_eq!(
        rows,
        json!([
            ["count.add", "add", 0, "count.total_write"],
            ["count.add", "add", 1, "count.one"],
            ["count.cond", "and", 0, "count.gt"],
            ["count.cond", "and", 1, "count.lt"],
            ["count.deref", "deref", 0, "count.item"],
            ["count.gt", "gt", 0, "count.deref"],
            ["count.gt", "gt", 1, "count.limit"],
            ["count.lt", "lt", 0, "count.total_read"],
            ["count.lt", "lt", 1, "count.ten"]
        ])
    );
}

#[test]
fn a_header_tests_its_tail_and_a_statement_tests_its_expression() {
    let header = query(
        "errors-go.cpg.json",
        r#"
        branch_condition("go::example.com/errs.Load", Branch, Test),
        operator("go::example.com/errs.Load", Test, Op)
        "#,
    );
    let statement = query(
        "loops-cxx.cpg.json",
        r#"
        branch_condition("cxx::repeated(unsigned int)", Branch, Test),
        operator("cxx::repeated(unsigned int)", Test, Op)
        "#,
    );
    assert_eq!(header, json!([["f1.n8", "f1.n7", "ne"]]));
    assert_eq!(statement, json!([["f1.n18", "f1.n17", "lt"]]));
}

#[test]
fn exception_and_case_edges_have_no_inferred_truth() {
    let comparison = query(
        "exceptions-py.cpg.json",
        r#"branch_taken("py::exceptions.finished", "f4.n6", Target, Truth)"#,
    );
    let pattern = query(
        "deviant-argument-branches.cpg.json",
        r#"branch_taken("go::example.com/argument-branches.(*Parser).parseAt", "f5.n20", Target, Truth)"#,
    );
    assert_eq!(comparison, json!([["f4.n11", 0], ["f4.n7", 1]]));
    assert_eq!(pattern, json!([["f5.n28", 0]]));
}
