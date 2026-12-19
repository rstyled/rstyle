use rstyle_core::cpg::model::{CfgEdge, Document};
use rstyle_datalog::{CpgEngine, EmitLayers};
use serde_json::{Value, json};

fn handles() -> Document {
    serde_json::from_str(include_str!("data/handles-go.cpg.json")).unwrap()
}

fn engine(doc: Document) -> CpgEngine {
    let mut layers = EmitLayers::empty();
    layers.add_predicate("summary_site");
    layers.add_predicate("summary_guard");
    CpgEngine::from_documents_with_layers(&[doc], layers).unwrap()
}

fn query(engine: &CpgEngine, source: &str) -> Value {
    json!(engine.run(source).unwrap().tables[0].rows)
}

#[test]
fn a_branch_guards_closure_creation_but_neither_its_body_nor_the_join() {
    let engine = engine(handles());
    let guards = r#"summary_guard("go::example.org/handles.Join", Entry, Site, Test, Truth)"#;
    let sites = r#"summary_site("go::example.org/handles.Join", "fa9796618.n14.entry", Site)"#;
    assert_eq!(
        query(&engine, guards),
        json!([
            ["fa9796618.entry", "fa9796618.n14", "fa9796618.n8", 1],
            ["fa9796618.entry", "fa9796618.n15", "fa9796618.n8", 1],
            ["fa9796618.entry", "fa9796618.n16", "fa9796618.n8", 1],
            ["fa9796618.entry", "fa9796618.n17", "fa9796618.n8", 1],
            ["fa9796618.entry", "fa9796618.n18", "fa9796618.n8", 1]
        ])
    );
    assert_eq!(
        query(&engine, sites),
        json!([
            ["fa9796618.n10"],
            ["fa9796618.n11"],
            ["fa9796618.n14.entry"],
            ["fa9796618.n14.exit"],
            ["fa9796618.n9"]
        ])
    );
}

#[test]
fn the_loop_test_guards_the_body_and_normal_exit_but_never_itself() {
    let engine = engine(handles());
    for (site, expected) in [
        ("n0", json!([])),
        ("n1", json!([[1]])),
        ("exit", json!([[0]])),
    ] {
        let source = format!(
            r#"summary_guard(_, "fe871475d.entry", "fe871475d.{site}", "fe871475d.n0", Truth)"#
        );
        assert_eq!(query(&engine, &source), expected, "{site}");
    }
}

// Reuse Loop's syntax. n4 is a statement wrapping n3. One arm of n0
// returns early, n5 has identical destinations, and n8 is unreachable.
fn nested() -> Document {
    let mut doc = handles();
    let functions = doc.unit.as_mut().unwrap().functions.as_mut().unwrap();
    let function = functions.iter_mut().find(|f| f.name == "Loop").unwrap();
    function.cfg.edges = [
        ("entry", "normal", "n0"),
        ("n0", "true", "exit"),
        ("n0", "false", "n4"),
        ("n4", "true", "n5"),
        ("n4", "false", "n6"),
        ("n5", "true", "n1"),
        ("n5", "false", "n1"),
        ("n1", "normal", "n7"),
        ("n6", "normal", "n7"),
        ("n7", "return", "exit"),
        ("n8", "normal", "n5"),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (source, kind, target))| CfgEdge {
        id: format!("fe871475d.e{i}"),
        source: format!("fe871475d.{source}"),
        target: format!("fe871475d.{target}"),
        kind: kind.into(),
        loop_role: None,
    })
    .collect();
    doc
}

#[test]
fn only_the_early_return_guard_survives_the_inner_join() {
    let engine = engine(nested());
    let guards = r#"summary_guard(_, "fe871475d.entry", Site, Test, Truth)"#;
    assert_eq!(
        query(&engine, guards),
        json!([
            ["fe871475d.n1", "fe871475d.n0", 0],
            ["fe871475d.n1", "fe871475d.n3", 1],
            ["fe871475d.n4", "fe871475d.n0", 0],
            ["fe871475d.n5", "fe871475d.n0", 0],
            ["fe871475d.n5", "fe871475d.n3", 1],
            ["fe871475d.n6", "fe871475d.n0", 0],
            ["fe871475d.n6", "fe871475d.n3", 0],
            ["fe871475d.n7", "fe871475d.n0", 0]
        ])
    );
    let dead = r#"summary_site(F, "fe871475d.entry", "fe871475d.n8")"#;
    assert_eq!(query(&engine, dead), json!([]));
}

#[test]
fn a_body_without_edges_has_only_its_entry_and_no_guards() {
    let mut doc = handles();
    let functions = doc.unit.as_mut().unwrap().functions.as_mut().unwrap();
    let f = functions.iter_mut().find(|f| f.name == "Loop").unwrap();
    f.cfg.edges.clear();
    let engine = engine(doc);
    assert_eq!(
        query(&engine, r#"summary_site(_,"fe871475d.entry",N)"#),
        json!([["fe871475d.entry"]])
    );
    assert_eq!(
        query(&engine, r#"summary_guard(_,"fe871475d.entry",N,T,B)"#),
        json!([])
    );
}

#[test]
fn a_synthetic_edge_without_a_test_node_cannot_identify_a_predicate() {
    let mut doc = nested();
    let functions = doc.unit.as_mut().unwrap().functions.as_mut().unwrap();
    let f = functions.iter_mut().find(|f| f.name == "Loop").unwrap();
    f.cfg.edges[0].kind = "true".into();
    let engine = engine(doc);
    assert_eq!(
        query(
            &engine,
            r#"summary_guard(_,"fe871475d.entry",N,"fe871475d.entry",_)"#
        ),
        json!([])
    );
}
