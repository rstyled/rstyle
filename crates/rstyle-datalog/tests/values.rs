//! The handle fixture is a bundled Go CPG. IDs refer to its source sites, never line numbers.

use std::path::{Path, PathBuf};

use rstyle_core::cpg::model::{
    CfgEdge, Document, Function, Node, NodeKind, RefStatus, RefTarget, TargetKind, TypeKind, Unit,
};
use rstyle_datalog::{CpgEngine, EmitLayers};
use serde_json::{Value, json};

fn handles() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/handles-go.cpg.json")
}

fn query(name: &str, source: &str) -> Value {
    let program = source.replace("$fn", &format!(r#""go::example.org/handles.{name}""#));
    let engine = CpgEngine::from_paths_for_query(&[handles()], &program).unwrap();
    json!(engine.run(&program).unwrap().tables[0].rows)
}

// Every call that receives an Open result, and the *particular* Open it received.
const DESCRIPTORS: &str = r#"value_pass($fn, Call, _, "call", Origin, _),
    value_call($fn, Origin, "go::example.org/handles.Open")"#;

fn descriptors(name: &str) -> Value {
    query(name, DESCRIPTORS)
}

#[test]
fn integer_descriptors_reach_the_join_and_loop_without_widening_taint() {
    let passed = "value_pass($fn, _, 0, Kind, Origin, Mode)";
    assert_eq!(
        query("Roundtrip", passed),
        json!([
            ["call", "fd869fe76.n1", "value"],
            ["param", "fd869fe76.s0", "value"]
        ])
    );
    assert_eq!(
        query("Loop", passed),
        json!([
            ["call", "fe871475d.n6", "value"],
            ["param", "fe871475d.s0", "value"]
        ])
    );
    assert_eq!(
        query("Changes", passed),
        json!([["computed", "f24236d55.n2", "value"]])
    );
    assert_eq!(
        query("Roundtrip", "flow_hop($fn, K, I, End, C, Pos)"),
        json!([])
    );
}

#[test]
fn explicit_tuple_values_and_named_fields_keep_sibling_origins_apart() {
    assert_eq!(
        descriptors("Independent"),
        json!([
            ["f9566c59e.n18", "f9566c59e.n1"],
            ["f9566c59e.n23", "f9566c59e.n3"]
        ])
    );
    assert_eq!(
        query(
            "Multi",
            r#"value_pass($fn, _, _, "component", Slot, _),
                          value_component($fn, Call, Index, Slot)"#
        ),
        json!([["f51c3735e.n2", "f51c3735e.n1", 0]])
    );
}

#[test]
fn an_alias_sees_the_write_but_a_distinct_input_or_local_copy_does_not() {
    assert_eq!(
        descriptors("Project"),
        json!([["fced70e24.n17", "fced70e24.n4"]])
    );
    assert_eq!(descriptors("Write"), json!([]));
    assert_eq!(
        descriptors("ByValue"),
        json!([["fe7081f13.n17", "fe7081f13.n4"]])
    );
    assert_eq!(
        query("Bare", "object_field($fn, Kind, Origin, Member, Node)"),
        json!([["param", "f5e31aeaf.s0", "Left", "f5e31aeaf.n1"]])
    );
}

#[test]
fn field_replacement_kills_the_previous_value_and_rebinding_restores_the_new_initializer() {
    assert_eq!(
        descriptors("Replace"),
        json!([
            ["fd0258c29.n26", "fd0258c29.n18"],
            ["fd0258c29.n9", "fd0258c29.n1"]
        ])
    );
    assert_eq!(
        descriptors("Reset"),
        json!([["f0eee0267.n22", "f0eee0267.n13"]])
    );
}

#[test]
fn an_identity_helper_preserves_call_context_and_parameter_positions() {
    let rows = query(
        "Two",
        r#"value_pass($fn, Call, 0, "param", Symbol, Mode),
           value_bind($fn, Call, 0, Callee, Formal, _),
           Callee != "go::example.org/handles.Keep""#,
    );
    assert_eq!(
        rows,
        json!([
            [
                "f2fbbad99.n11",
                "f2fbbad99.s0",
                "exclusive",
                "go::example.org/handles.(*Pair).Flush",
                "f7947c91e.s0"
            ],
            [
                "f2fbbad99.n15",
                "f2fbbad99.s1",
                "exclusive",
                "go::example.org/handles.Use",
                "fbc5a6c06.s0"
            ]
        ])
    );
    assert_eq!(query("Forward", "value_forward($fn, Pos)"), json!([[1]]));
    assert_eq!(
        query(
            "Send",
            r#"value_pass($fn, "ffe26710b.n7", 0, "call", O, _),
                         value_call($fn, O, "go::example.org/handles.Open")"#
        ),
        json!([["ffe26710b.n5"]])
    );
}

#[test]
fn pointers_and_returned_project_objects_have_provenance() {
    assert_eq!(
        query("Borrow", r#"value_pass($fn, _, 0, "param", Symbol, _)"#),
        json!([["f93aa5c9d.s0"]])
    );
    assert_eq!(
        query("Indirect", "value_result($fn, _, K, O)"),
        json!([["param", "f228a2f78.s0"]])
    );
    assert_eq!(
        query("Factory", "value_result($fn, _, K, O)"),
        json!([["record", "f213d92cb.n4"]])
    );
    assert_eq!(
        query(
            "Owner",
            r#"value_result($fn, _, "record", Record),
                          value_member($fn, Record, "Left", Init), value_at($fn, Kind, Origin, Init)"#
        ),
        json!([["f1d68b2c6.n3", "f1d68b2c6.n0", "param", "f1d68b2c6.s0"]])
    );
}

#[test]
fn captures_follow_their_own_bindings_and_borrowed_values_at_invocation() {
    assert_eq!(
        descriptors("ClosedPair"),
        json!([
            ["f092f8bdb.n11", "f092f8bdb.n1"],
            ["f092f8bdb.n15", "f092f8bdb.n3"]
        ])
    );
    assert_eq!(
        descriptors("Delayed"),
        json!([["fc21b1926.n6", "fc21b1926.n13"]])
    );
    assert_eq!(
        descriptors("WithClosure"),
        json!([["f43aa7fb8.n11", "f43aa7fb8.n1"]])
    );
    assert_eq!(
        query("Scoped", "value_result($fn, Entry, Kind, Origin)"),
        json!([["f6d2add3d.n12.entry", "call", "f6d2add3d.n1"]])
    );
}

// Model an owned pointer and a reborrow on one argument in the normalized CPG.
fn set_owned_pointer(unit: &mut Unit) {
    let pointer = unit
        .types
        .iter_mut()
        .find(|ty| ty.id == "tad995e8d")
        .unwrap();
    pointer.kind = TypeKind::Pointer;
    pointer.mode = Some("owned".into());
}

fn set_reborrow(unit: &mut Unit) {
    let node = unit
        .functions
        .iter_mut()
        .flatten()
        .flat_map(|f| &mut f.nodes)
        .find(|n| n.id == "f2fbbad99.n10")
        .unwrap();
    node.adjustments =
        Some(serde_json::from_value(json!([{"kind":"auto_ref","mode":"shared"}])).unwrap());
}

fn value_engine(doc: Document, predicate: &str) -> CpgEngine {
    let mut layers = EmitLayers::empty();
    layers.add_predicate(predicate);
    CpgEngine::from_documents_with_layers(&[doc], layers).unwrap()
}

#[test]
fn argument_modes_include_explicit_ownership_and_reborrows() {
    let mut doc: Document = rstyle_core::cpg::transport::read_json(&handles()).unwrap();
    let unit = doc.unit.as_mut().unwrap();
    set_owned_pointer(unit);
    set_reborrow(unit);
    let engine = value_engine(doc, "value_pass");
    let program = r#"value_pass("go::example.org/handles.Two", Call, 0, "param", _, Mode)"#;
    let rows = engine.run(program).unwrap().tables.remove(0).rows;
    assert_eq!(
        json!(rows),
        json!([
            ["f2fbbad99.n11", "shared"],
            ["f2fbbad99.n15", "owned"],
            ["f2fbbad99.n2", "owned"],
            ["f2fbbad99.n7", "owned"]
        ])
    );
    assert!(!engine.counts().contains_key("flow_hop"));
    assert!(!engine.counts().contains_key("flow_member"));
}

#[test]
fn a_compound_field_write_supplies_the_computed_value() {
    assert_eq!(
        query("Counter", "value_pass($fn, _, 0, K, O, _)"),
        json!([["computed", "fb8f55f2b.n3"]])
    );
}

#[test]
fn named_returns_and_local_function_values_retain_their_sources() {
    assert_eq!(
        query("Named", "value_result($fn, _, K, O)"),
        json!([["call", "f8c2eba5c.n1"]])
    );
    assert_eq!(
        descriptors("Evaluate"),
        json!([["fa879aab6.n11", "fa879aab6.n1"]])
    );
    assert_eq!(
        descriptors("Join"),
        json!([
            ["fa9796618.n24", "fa9796618.n1"],
            ["fa9796618.n24", "fa9796618.n10"]
        ])
    );
}

#[test]
fn lowered_propagation_uses_the_source_call() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../rstyle-core/src/cpg/testdata/callback-free-agreed-production.cpg.json");
    let program = r#"value_at(_, "call", Origin, "fb4e4237c.92")"#;
    let engine = CpgEngine::from_paths_for_query(&[path], program).unwrap();
    assert_eq!(
        json!(engine.run(program).unwrap().tables[0].rows),
        json!([["fb4e4237c.93"]])
    );
}

// Adapt specific nodes to cover optional producer data absent from the bundled examples.
fn adapted(name: &str, edit: impl FnOnce(&mut Function), query: &str) -> Value {
    let mut doc: Document = rstyle_core::cpg::transport::read_json(&handles()).unwrap();
    let unit = doc.unit.as_mut().unwrap();
    let function = unit
        .functions
        .iter_mut()
        .flatten()
        .find(|f| f.name == name)
        .unwrap();
    edit(function);
    let engine = value_engine(doc, "value_at");
    let program = query.replace("$fn", &format!(r#""go::example.org/handles.{name}""#));
    json!(engine.run(&program).unwrap().tables[0].rows)
}

fn node<'a>(function: &'a mut Function, id: &str) -> &'a mut Node {
    function.nodes.iter_mut().find(|n| n.id == id).unwrap()
}

#[test]
fn explicit_initializers_survive_a_trailing_update_base_and_numeric_projection() {
    let rows = adapted(
        "Independent",
        |f| {
            // A record update has one more child (the base) than member names.
            node(f, "f9566c59e.n11").members = Some(vec!["0".into()]);
            let field = node(f, "f9566c59e.n17");
            field.member = None;
            field.member_index = Some(0);
        },
        r#"value_member($fn, R, "0", Init), value_field($fn, N, _, "0"), value_at($fn, "call", O, N)"#,
    );
    assert_eq!(
        rows,
        json!([[
            "f9566c59e.n11",
            "f9566c59e.n9",
            "f9566c59e.n17",
            "f9566c59e.n1"
        ]])
    );
}

#[test]
fn a_direct_propagation_and_missing_type_preserve_the_argument() {
    let rows = adapted(
        "Borrow",
        |f| {
            node(f, "f93aa5c9d.n1").kind = NodeKind::Propagate;
            node(f, "f93aa5c9d.n6").ty = None;
        },
        r#"value_step($fn, From, To, "propagate"), value_pass($fn, _, 0, "param", Sym, Mode)"#,
    );
    assert_eq!(
        rows,
        json!([["f93aa5c9d.n0", "f93aa5c9d.n1", "f93aa5c9d.s0", "unknown"]])
    );
}

#[test]
fn a_symbol_call_target_is_not_a_definition() {
    let rows = adapted(
        "Delayed",
        |f| {
            let call = f
                .refs
                .iter_mut()
                .find(|r| r.node == "fc21b1926.n18")
                .unwrap();
            call.status = RefStatus::Resolved;
            call.target = Some(RefTarget {
                kind: TargetKind::Symbol,
                id: Some("fc21b1926.s1".into()),
                operation: None,
            });
        },
        r#"value_call($fn, "fc21b1926.n18", Callee)"#,
    );
    assert_eq!(rows, json!([[""]]));
}

#[test]
fn captures_without_outer_writes_are_distinct_inputs() {
    let rows = adapted(
        "Scoped",
        |f| {
            f.accesses
                .retain(|a| a.node != "f6d2add3d.n2" && a.node != "f6d2add3d.n12");
        },
        r#"value_seed($fn, "capture", Sym, Read)"#,
    );
    assert_eq!(
        rows,
        json!([
            ["f6d2add3d.s0", "f6d2add3d.n5"],
            ["f6d2add3d.s0", "f6d2add3d.n8"]
        ])
    );
}

#[test]
fn empty_closures_do_not_invent_return_values() {
    let returns = "value_return($fn, Entry, Node)";
    let expected = json!([["fa2c90e67.entry", "fa2c90e67.n1"]]);
    assert_eq!(
        adapted("Empty", |f| node(f, "fa2c90e67.n1").ty = None, returns),
        expected
    );
    assert_eq!(
        adapted(
            "Empty",
            |f| node(f, "fa2c90e67.n1").children.clear(),
            returns
        ),
        expected
    );
}

#[test]
fn absent_operands_do_not_add_spurious_steps() {
    let rows = adapted(
        "Borrow",
        |f| {
            let wrapper = node(f, "f93aa5c9d.n1");
            wrapper.kind = NodeKind::Propagate;
            wrapper.children.clear();
            node(f, "f93aa5c9d.n3").children.clear();
        },
        r#"value_step($fn, From, To, Kind), Kind != "definition", Kind != "tail""#,
    );
    assert_eq!(rows, json!([["f93aa5c9d.n5", "f93aa5c9d.n6", "deref"]]));
}

fn scope_node(node: &mut Node) {
    node.synthetic = true;
    node.provenance.origin = rstyle_core::cpg::model::Origin::Desugaring;
    node.provenance.construct = Some("scope".into());
}

#[test]
fn a_scope_call_only_supplies_a_value_when_it_wraps_an_operand() {
    let query = "value_return($fn, Entry, Node)";
    let bare = adapted(
        "WithClosure",
        |f| {
            scope_node(node(f, "f43aa7fb8.n0"));
            scope_node(node(f, "f43aa7fb8.n1"));
        },
        query,
    );
    assert_eq!(bare, json!([]));
    let wrapped = adapted(
        "WithClosure",
        |f| scope_node(node(f, "f43aa7fb8.n1")),
        query,
    );
    assert_eq!(wrapped, json!([["f43aa7fb8.n5.entry", "f43aa7fb8.n1"]]));
}

fn append_scope_call(f: &mut Function, sites: [&str; 3]) {
    let [head, call, ret] = sites;
    let mut callee = node(f, head).clone();
    callee.id = "cleanup.callee".into();
    scope_node(&mut callee);
    let mut cleanup = node(f, call).clone();
    cleanup.id = "cleanup".into();
    cleanup.children = vec![callee.id.clone()];
    scope_node(&mut cleanup);
    node(f, ret).children.push(cleanup.id.clone());
    f.nodes.extend([callee, cleanup]);
}

#[test]
fn cleanup_on_a_bare_return_preserves_its_read_of_a_named_result() {
    let rows = adapted(
        "Named",
        |f| append_scope_call(f, ["f8c2eba5c.n0", "f8c2eba5c.n1", "f8c2eba5c.n5"]),
        "value_return($fn, Entry, Node)",
    );
    assert_eq!(rows, json!([["f8c2eba5c.entry", "f8c2eba5c.n5"]]));
}

#[test]
fn trailing_scope_calls_do_not_replace_explicit_operands() {
    let rows = adapted(
        "WithClosure",
        |f| append_scope_call(f, ["f43aa7fb8.n0", "f43aa7fb8.n1", "f43aa7fb8.n2"]),
        "value_return($fn, Entry, Node)",
    );
    assert_eq!(rows, json!([["f43aa7fb8.n5.entry", "f43aa7fb8.n1"]]));
}

/// Runs the appended call after a step that has one successor.
fn run_scope_call_after(f: &mut Function, step: &str) {
    let mut edges = f.cfg.edges.iter_mut();
    let edge = edges.find(|edge| edge.source == step).unwrap();
    let within = CfgEdge {
        id: "cleanup.within".into(),
        source: "cleanup.callee".into(),
        target: "cleanup".into(),
        ..edge.clone()
    };
    let after = CfgEdge {
        id: "cleanup.after".into(),
        source: "cleanup".into(),
        ..edge.clone()
    };
    edge.target = "cleanup.callee".into();
    f.cfg.edges.extend([within, after]);
}

#[test]
fn a_scope_call_after_an_assigned_value_is_not_stored() {
    let named = ["f8c2eba5c.n0", "f8c2eba5c.n1", "f8c2eba5c.n3"];
    let field = ["fd0258c29.n17", "fd0258c29.n18", "fd0258c29.n21"];
    for (name, query, sites) in [
        ("Named", "value_result($fn, _, Kind, Origin)", named),
        ("Replace", DESCRIPTORS, field),
    ] {
        let control = adapted(name, |_| (), query);
        assert!(control.to_string().contains(sites[1]), "{control}");
        let rows = adapted(
            name,
            |f| {
                append_scope_call(f, sites);
                run_scope_call_after(f, sites[1]);
            },
            query,
        );
        assert_eq!(rows, control, "{name}");
    }
}
