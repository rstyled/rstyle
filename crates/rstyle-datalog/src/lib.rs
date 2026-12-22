//! Prototype Datalog query engine over Rstyle `compat.cpg` documents.

pub mod emit;
mod emit_calls;
mod emit_cfg;
mod emit_closures;
pub mod emit_flow;
mod emit_syntax;
mod emit_value_fields;
mod emit_value_sites;
mod emit_values;
mod emit_writes;
pub mod engine;
mod path_tests;
mod paths;
pub mod rules;
pub mod stdlib;
mod summaries;
mod summary_effects;
mod summary_guards;
mod summary_inputs;

pub use emit::{BASE_SCHEMA, EmitLayers, EmittedFacts, emit_documents, emit_documents_with_layers};
pub use emit_flow::FLOW_SCHEMA;
pub use engine::{
    Cell, CpgEngine, DEFAULT_PATH_BUDGET, DEFAULT_SUMMARY_ALTERNATIVES, QueryTable, RunReport,
};
pub use rules::{DEAD_STORE_DL, IGNORED_RESULT_DL, TAINT_FLOW_DL, builtin_rule};
pub use stdlib::{STDLIB_DL, STDLIB_SCHEMA};

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::PathBuf;

    use rstyle_core::config::Config;
    use rstyle_core::cpg::records::Demand;
    use rstyle_core::defects_report;

    use crate::{Cell, CpgEngine, DEAD_STORE_DL, IGNORED_RESULT_DL, TAINT_FLOW_DL};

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

    fn rust_defect_sites(name: &str, rule: &str) -> BTreeSet<(String, i64)> {
        let raw = fs::read_to_string(fixture_path(name)).unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let demand = Demand {
            graphs: false,
            bounds: false,
            values: false,
            flow: true,
            defects: true,
        };
        let mut records = rstyle_core::cpg::run_records(vec![value], demand).unwrap();
        let report = defects_report::from_records(&mut records, &Config::default()).unwrap();
        report
            .defects
            .into_iter()
            .filter(|d| d.rule == rule)
            .map(|d| (d.function, d.line as i64))
            .collect()
    }

    fn extract_sites(rows: &[Vec<Cell>], line_col: usize) -> BTreeSet<(String, i64)> {
        rows.iter()
            .filter_map(|row| match (row.first(), row.get(line_col)) {
                (Some(Cell::Str(fn_id)), Some(Cell::Int(line))) => Some((fn_id.clone(), *line)),
                _ => None,
            })
            .collect()
    }

    fn datalog_sites(name: &str, rule_dl: &str, line_col: usize) -> BTreeSet<(String, i64)> {
        let report = load_fixtures(&[name]).run(rule_dl).unwrap();
        extract_sites(&report.tables[0].rows, line_col)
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
    fn go_reaches_ext_finds_direct_and_transitive_external_calls() {
        let engine = load_fixtures(&["taint-http-go.cpg.json"]);
        let report = engine.run("reaches_ext(Fn, ExtCallee)").unwrap();
        let rows = &report.tables[0].rows;
        let has_direct = rows.iter().any(|r| {
            matches!(r.as_slice(),
                [Cell::Str(f), Cell::Str(x)] if f == "go::fx.parameterized" && x == "(*database/sql.DB).Exec")
        });
        let has_transitive = rows.iter().any(|r| {
            matches!(r.as_slice(),
                [Cell::Str(f), Cell::Str(x)] if f == "go::fx.handler" && x == "io.ReadAll")
        });
        assert!(has_direct && has_transitive);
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

    #[test]
    fn taint_cxx_datalog_matches_rust_defects_report() {
        let rust = rust_defect_sites("taint-cxx.cpg.json", "taint_flow");
        let dl = datalog_sites("taint-cxx.cpg.json", TAINT_FLOW_DL, 2);
        assert_eq!(dl, rust);
    }

    #[test]
    fn taint_http_go_datalog_matches_rust_defects_report() {
        let rust = rust_defect_sites("taint-http-go.cpg.json", "taint_flow");
        let dl = datalog_sites("taint-http-go.cpg.json", TAINT_FLOW_DL, 2);
        assert_eq!(dl, rust);
    }

    #[test]
    fn taint_go_datalog_matches_rust_defects_report() {
        let rust = rust_defect_sites("taint-go.cpg.json", "taint_flow");
        let dl = datalog_sites("taint-go.cpg.json", TAINT_FLOW_DL, 2);
        assert_eq!(dl, rust);
    }

    #[test]
    fn ignored_result_datalog_matches_statistical_rule_and_deduplicates_sites() {
        let program = format!(
            "result_use(\"a.rs:10:4\", \"f\", \"c\", \"op\", 10, 0).\n\
             result_use(\"a.rs:10:4\", \"f\", \"c\", \"op\", 10, 0).\n\
             result_use(\"a.rs:11:4\", \"f\", \"c\", \"op\", 11, 0).\n\
             result_use(\"a.rs:12:4\", \"f\", \"c\", \"op\", 12, 0).\n\
             result_use(\"a.rs:13:4\", \"f\", \"c\", \"op\", 13, 0).\n\
             result_use(\"a.rs:14:4\", \"f\", \"c\", \"op\", 14, 0).\n\
             result_use(\"a.rs:15:4\", \"f\", \"c\", \"op\", 15, 0).\n\
             result_use(\"a.rs:16:4\", \"f\", \"c\", \"op\", 16, 0).\n\
             result_use(\"a.rs:17:4\", \"f\", \"c\", \"op\", 17, 0).\n\
             result_use(\"a.rs:18:4\", \"f\", \"c\", \"op\", 18, 0).\n\
             result_use(\"a.rs:19:4\", \"f\", \"c\", \"op\", 19, 1).\n\
             {IGNORED_RESULT_DL}"
        );
        let engine = CpgEngine::from_documents(&[]).unwrap();
        let rows = &engine.run(&program).unwrap().tables[0].rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][3], Cell::Int(19));
        assert_eq!(rows[0][5], Cell::Int(10));
    }

    #[test]
    fn taint_py_datalog_matches_rust_defects_report() {
        let rust = rust_defect_sites("taint-py.cpg.json", "taint_flow");
        let dl = datalog_sites("taint-py.cpg.json", TAINT_FLOW_DL, 2);
        assert_eq!(dl, rust);
    }

    fn all_fixture_names() -> Vec<String> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../rstyle-core/src/cpg/testdata");
        let entries = fs::read_dir(dir).into_iter().flatten().flatten();
        let names = entries.filter_map(|e| e.file_name().into_string().ok());
        names.filter(|n| n.ends_with(".cpg.json")).collect()
    }

    #[test]
    fn dead_store_datalog_matches_rust_across_all_fixtures() {
        let names = all_fixture_names();
        let all_match = names.iter().all(|name| {
            datalog_sites(name, DEAD_STORE_DL, 2) == rust_defect_sites(name, "dead_store")
        });
        assert!(names.len() >= 40 && all_match && extract_sites(&[vec![]], 0).is_empty());
    }

    #[test]
    fn taint_return_passthrough_is_context_sensitive_and_handles_unplaced() {
        let program = format!(
            "fn_def(\"id\", \"id\", \"t.go\", 1, 2, 1, 1, 0).\n\
             fn_def(\"a\", \"a\", \"t.go\", 5, 8, 1, 1, 0).\n\
             fn_def(\"b\", \"b\", \"t.go\", 10, 12, 1, 1, 0).\n\
             fn_def(\"u\", \"u\", \"t.go\", 15, 18, 1, 1, 0).\n\
             flow_hop(\"id\", \"param\", 0, \"return\", -1, -1).\n\
             flow_call(\"a\", 0, \"go\", \"os.Getenv\", \"os.Getenv\", \"os.Getenv\", 6).\n\
             flow_call_key(\"a\", 0, \"os.Getenv\").\n\
             flow_call(\"a\", 1, \"go\", \"id\", \"id\", \"id\", 6).\n\
             flow_call_key(\"a\", 1, \"id\").\n\
             flow_call(\"a\", 2, \"go\", \"os/exec.Command\", \"os/exec.Command\", \"os/exec.Command\", 7).\n\
             flow_call_key(\"a\", 2, \"os/exec.Command\").\n\
             flow_hop(\"a\", \"result\", 0, \"arg\", 1, 0).\n\
             flow_hop(\"a\", \"result\", 1, \"arg\", 2, 0).\n\
             flow_call(\"b\", 0, \"go\", \"id\", \"id\", \"id\", 11).\n\
             flow_call_key(\"b\", 0, \"id\").\n\
             flow_call(\"b\", 1, \"go\", \"os/exec.Command\", \"os/exec.Command\", \"os/exec.Command\", 11).\n\
             flow_call_key(\"b\", 1, \"os/exec.Command\").\n\
             flow_hop(\"b\", \"result\", 0, \"arg\", 1, 0).\n\
             flow_call(\"u\", 0, \"go\", \"os.Getenv\", \"os.Getenv\", \"os.Getenv\", 16).\n\
             flow_call_key(\"u\", 0, \"os.Getenv\").\n\
             flow_call(\"u\", 1, \"go\", \"id\", \"id\", \"id\", 16).\n\
             flow_call_key(\"u\", 1, \"id\").\n\
             flow_call(\"u\", 2, \"go\", \"os/exec.Command\", \"os/exec.Command\", \"os/exec.Command\", 17).\n\
             flow_call_key(\"u\", 2, \"os/exec.Command\").\n\
             flow_hop(\"u\", \"result\", 0, \"unplaced\", 1, -1).\n\
             flow_hop(\"u\", \"result\", 1, \"arg\", 2, 0).\n\
             {TAINT_FLOW_DL}"
        );
        let engine = CpgEngine::from_documents(&[]).unwrap();
        let sites = extract_sites(&engine.run(&program).unwrap().tables[0].rows, 2);
        let expected: BTreeSet<(String, i64)> =
            [("a".into(), 7), ("u".into(), 17)].into_iter().collect();
        assert_eq!(sites, expected);
    }
}
