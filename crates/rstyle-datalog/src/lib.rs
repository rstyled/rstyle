//! Prototype Datalog query engine over Rstyle `compat.cpg` documents.

pub mod emit;
pub mod engine;
pub mod stdlib;

pub use emit::{BASE_SCHEMA, EmittedFacts, emit_documents};
pub use engine::{Cell, CpgEngine, QueryTable, RunReport};
pub use stdlib::{STDLIB_DL, STDLIB_SCHEMA};

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::{Cell, CpgEngine};

    const REACHES_EFFECT_QUERY: &str = "reaches_effect(Fn, Kind, Origin, Detail, _)";
    const REACHES_MUTATION_QUERY: &str = "reaches_mutation(Fn, Origin, Root, FieldPath, _)";
    const PARAM_FLOW_QUERY: &str = "param_flows_to_call(Fn, _, Callee, Line)";
    const CTRL_CALL_QUERY: &str = "call_under_branch(Fn, BranchLine, Callee, CallLine)";
    const MULTI_LANG_FIXTURES: &[&str] = &[
        "example.cpg.json",
        "callables-go.cpg.json",
        "callables-cxx.cpg.json",
        "effects-run-py.cpg.json",
    ];

    const PY_LOOP_EXC_QUERY: &str = r#"
        has_loop(Fn) :- cfg_in_loop(Fn, _).
        has_exc_edge(Fn) :- cfg_edge(Fn, _, _, "exception", _).
        has_loop(Fn), has_exc_edge(Fn)
    "#;

    const PROD_EFFECTS_QUERY: &str = r#"
        complex_or_effectful(Fn, Cyc, Kind) :-
            fn_def(Fn, _, _, _, _, _, Cyc, _),
            reaches_effect(Fn, Kind, _, _, _).
        complex_or_effectful(Fn, Cyc, Kind)
    "#;

    fn fixture_path(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../rstyle-core/src/cpg/testdata")
            .join(name)
    }

    fn load_fixtures(names: &[&str]) -> CpgEngine {
        let paths: Vec<PathBuf> = names.iter().map(|name| fixture_path(name)).collect();
        CpgEngine::from_paths(&paths).unwrap()
    }

    fn has_callback_io(rows: &[Vec<Cell>]) -> bool {
        rows.iter().any(|r| {
            matches!(
                r.as_slice(),
                [Cell::Str(f), Cell::Str(k), Cell::Str(o), Cell::Str(d)]
                    if f.ends_with("Named") && k == "io" && o.ends_with("clean") && d.contains("Remove")
            )
        })
    }

    fn has_callback_mutation(rows: &[Vec<Cell>]) -> bool {
        rows.iter().any(|r| {
            matches!(
                r.as_slice(),
                [Cell::Str(f), Cell::Str(o), Cell::Str(_), Cell::Str(fp)]
                    if f.ends_with("Get") && o.ends_with("load") && fp.contains("items")
            )
        })
    }

    #[test]
    fn go_callbacks_propagate_io_effect_and_escaping_mutation() {
        let engine = load_fixtures(&["callables-go.cpg.json"]);
        let eff = engine.run(REACHES_EFFECT_QUERY).unwrap();
        let muts = engine.run(REACHES_MUTATION_QUERY).unwrap();
        assert!(has_callback_io(&eff.tables[0].rows));
        assert!(has_callback_mutation(&muts.tables[0].rows));
    }

    #[test]
    fn go_pdg_data_and_control_dependence_queries() {
        let engine = load_fixtures(&["errors-go.cpg.json"]);
        let data = engine.run(PARAM_FLOW_QUERY).unwrap();
        let ctrl = engine.run(CTRL_CALL_QUERY).unwrap();
        assert!(!data.tables[0].rows.is_empty());
        assert!(!ctrl.tables[0].rows.is_empty());
    }

    #[test]
    fn python_cfg_loops_and_exceptional_exits() {
        let engine = load_fixtures(&["exceptions-py.cpg.json"]);
        let report = engine.run(PY_LOOP_EXC_QUERY).unwrap();
        assert!(!report.tables[0].rows.is_empty());
    }

    #[test]
    fn multi_language_union_query_across_rust_go_cxx_python() {
        let report = load_fixtures(MULTI_LANG_FIXTURES)
            .run("unit(_, Lang, _, _)")
            .unwrap();
        assert!(report.tables[0].rows.len() >= 3);
    }

    #[test]
    fn production_cpg_loads_and_queries_fast() {
        let engine = load_fixtures(&["callback-free-agreed-production.cpg.json"]);
        let report = engine.run(PROD_EFFECTS_QUERY).unwrap();
        assert!(engine.total_facts() > 100 && report.total_eval_ms < 5000.0);
    }

    const METHOD_PARAM_ALIGN_QUERY: &str = r#"
        has_param_zero(Fn) :- param(Fn, 0, _, _, _).
        method_param(Fn, Idx, Name) :-
            param(Fn, Idx, Name, _, _),
            !has_param_zero(Fn),
            pdg_node(Fn, 0, "param", _, _, _),
            pdg_node(Fn, Idx, "param", _, _, _).
        method_param(Fn, Idx, Name)
    "#;

    const BARE_ID_CALL_REF_QUERY: &str = r#"
        bad(Fn, Node) :-
            call_ref(Fn, Node, _, "none", _, 0, _),
            cpg_node(Fn, Node, "identifier", _, _).
        bad(Fn, Node)
    "#;

    #[test]
    fn method_param_index_aligns_with_pdg_and_call_ref_skips_bare_identifiers() {
        let engine = load_fixtures(&[
            "callables-go.cpg.json",
            "callback-free-classed-production.cpg.json",
        ]);
        let shifted = engine.run(METHOD_PARAM_ALIGN_QUERY).unwrap();
        let bare_id = engine.run(BARE_ID_CALL_REF_QUERY).unwrap();
        assert!(!shifted.tables[0].rows.is_empty() && bare_id.tables[0].rows.is_empty());
    }
}
