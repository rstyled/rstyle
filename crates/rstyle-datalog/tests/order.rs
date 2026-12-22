use rstyle_datalog::{Cell, CpgEngine};
use std::path::PathBuf;

fn order_engine() -> CpgEngine {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../rstyle-core/src/cpg/testdata/taint-go.cpg.json");
    CpgEngine::from_paths_for_query(&[path], "dominates(F, A, B)").unwrap()
}

#[test]
fn only_the_test_dominates_the_join_and_the_join_post_dominates_both_paths() {
    // onlyDecides: n4 branches to n5 .. n9 or directly to the join n10.
    let engine = order_engine();
    let cases = [
        ("flow_idom", "f3.n4", "f3.n10", true),
        ("flow_ipdom", "f3.n10", "f3.n4", true),
        ("flow_idom", "f3.n3", "f3.n10", false),
        ("dominates", "f3.n3", "f3.n10", true),
        ("dominates", "f3.n5", "f3.n10", false),
        ("dominates", "f3.n4", "f3.n4", false),
        ("post_dominates", "f3.n10", "f3.n5", true),
        ("post_dominates", "f3.n5", "f3.n4", false),
        ("flow_execution", "f3.n4", "f3.n10", true),
        ("must_precede", "f3.n3", "f3.n10", true),
        ("must_precede", "f3.n5", "f3.n10", false),
        ("must_precede", "f3.n12", "f3.exit", false),
    ];
    for (name, a, b, expected) in cases {
        let query = format!(r#"{name}(F, "{a}", "{b}")"#);
        let rows = &engine.run(&query).unwrap().tables[0].rows;
        assert_eq!(!rows.is_empty(), expected, "{query}");
    }
}

#[test]
fn order_queries_load_only_immediate_edges() {
    let engine = order_engine();
    let names: Vec<_> = engine.counts().keys().map(String::as_str).collect();
    assert_eq!(names, ["flow_execution", "flow_idom", "flow_ipdom"]);
    let query =
        r#"dominates(F, "f3.n4", B), post_dominates(F, B, "f3.n4"), flow_idom(F, "f3.n4", B)"#;
    let rows = &engine.run(query).unwrap().tables[0].rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0][1], Cell::Str("f3.n10".into()));
}
