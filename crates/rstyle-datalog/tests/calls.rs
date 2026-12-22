//! Value-flow calls and the nodes they and their arguments came from.

use std::path::Path;

use rstyle_datalog::{Cell, CpgEngine};

fn rows(fixture: &str, query: &str) -> Vec<Vec<Cell>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../rstyle-core/src/cpg/testdata")
        .join(fixture);
    let engine = CpgEngine::from_paths_for_query(&[path], query).unwrap();
    let mut rows = engine.run(query).unwrap().tables.remove(0).rows;

    rows.sort();
    rows
}

fn node(id: &str) -> Cell {
    Cell::Str(id.into())
}

#[test]
fn two_calls_of_the_same_function_on_one_line_keep_their_own_arguments() {
    // len(xs) + len(os.getenv("PAD", ""))
    let calls = rows(
        "effects-py.cpg.json",
        r#"
        size(I, Call, Arg) :-
            flow_call("py::sizes.size", I, _, "py::builtins.len", _, _, 8),
            call_node("py::sizes.size", I, Call),
            call_argument("py::sizes.size", I, 0, Arg).
        size(I, Call, Arg)
        "#,
    );

    assert_eq!(
        calls,
        [
            vec![Cell::Int(4), node("f1.n19"), node("f1.n18")],
            vec![Cell::Int(6), node("f1.n26"), node("f1.n25")],
        ]
    );
}

#[test]
fn nested_call_result_joins_the_method_argument_with_receiver_at_zero() {
    // db.Exec("delete from t where id = ?", r.FormValue("id"))
    let calls = rows(
        "taint-http-go.cpg.json",
        r#"
        passed(Caller, Receiver, Pos, Value) :-
            flow_hop("go::fx.parameterized", "result", Source, "arg", I, Pos),
            call_node("go::fx.parameterized", Source, Value),
            call_node("go::fx.parameterized", I, Caller),
            call_argument("go::fx.parameterized", I, 0, Receiver),
            call_argument("go::fx.parameterized", I, Pos, Value).
        passed(Caller, Receiver, Pos, Value)
        "#,
    );

    assert_eq!(
        calls,
        [vec![
            node("f2.n5"),
            node("f2.n0"),
            Cell::Int(2),
            node("f2.n4")
        ]]
    );
}

#[test]
fn keyword_argument_uses_its_bound_parameter_position_and_written_node() {
    // subprocess.run("ls", cwd=input(), shell=True)
    let passed = rows(
        "taint-py.cpg.json",
        r#"
        keyword(Pos, Arg) :-
            flow_hop("py::a.not_the_command", "result", _, "arg", I, Pos),
            call_argument("py::a.not_the_command", I, Pos, Arg).
        keyword(Pos, Arg)
        "#,
    );

    assert_eq!(passed, [vec![Cell::Int(9), node("f6.n5")]]);
}

#[test]
fn unplaced_spread_has_no_argument_position_even_when_queried_alone() {
    let args = rows(
        "keywords-py.cpg.json",
        r#"call_argument("py::keywords.spread", I, Pos, Arg)"#,
    );
    assert_eq!(args, [vec![Cell::Int(0), Cell::Int(0), node("f5.n1")]]);
}

#[test]
fn map_store_is_the_index_expression_and_takes_the_key_at_zero() {
    let stores = rows(
        "taint-http-go.cpg.json",
        r#"
        store(Index, Pos, Key) :-
            flow_call("go::fx.into", I, _, "map key", _, _, _),
            call_node("go::fx.into", I, Index),
            call_argument("go::fx.into", I, Pos, Key),
            flow_hop("go::fx.into", "result", _, "arg", I, Pos).
        store(Index, Pos, Key)
        "#,
    );

    assert_eq!(stores, [vec![node("f16.n5"), Cell::Int(0), node("f16.n4")]]);
}

#[test]
fn library_variable_read_maps_to_its_node_without_arguments() {
    let reads = rows(
        "taint-py.cpg.json",
        r#"
        read(Node) :-
            flow_call("py::a.environ", I, _, "py::os.environ", _, _, _),
            call_node("py::a.environ", I, Node),
            !call_argument("py::a.environ", I, _, _).
        read(Node)
        "#,
    );

    assert_eq!(reads, [vec![node("f1.n4")]]);
}

#[test]
fn call_of_a_function_value_does_not_shift_later_indices() {
    // The closure and its enclosing function both call errors.New. The call
    // of the parameter run between them has no declared callee.
    let calls = rows(
        "errors-go.cpg.json",
        r#"call_node("go::example.com/errs.Later", I, Node)"#,
    );

    assert_eq!(
        calls,
        [
            vec![Cell::Int(0), node("f5.n3")],
            vec![Cell::Int(1), node("f5.n12")],
        ]
    );
}
