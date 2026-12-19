//! Compare each document separately since different fixtures can reuse function and node IDs.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rstyle_datalog::CpgEngine;
use serde_json::{Value, json};

const QUERIES: &[&str] = &[
    "cfg_edge(F, S, T, K, L)",
    "cfg_exit(F, N, K)",
    "branch_taken(F, B, T, Truth)",
    "branch_condition(F, B, Test)",
    "closure(F, C)",
    "closure_entry(F, C, E)",
    "flow_member(F, E, N)",
    "closure_capture(F, C, S, M)",
    "closure_invoke(F, N, C, K)",
];

type Facts = HashSet<(&'static str, Value)>;

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn predicate<'a>(function: &'a Value, source: &Value) -> &'a Value {
    let node = items(&function["nodes"])
        .iter()
        .find(|node| node["id"] == *source)
        .unwrap();
    let children = items(&node["children"]);
    let header = node["kind"] == "block" && node["label"].is_null();
    let statement = node["kind"] == "expression_statement" && children.len() == 1;
    if (header || statement)
        && let Some(test) = children.last()
    {
        return test;
    }
    &node["id"]
}

fn edge_facts(owner: &Value, function: &Value, edges: &[Value]) -> Facts {
    let mut facts = Facts::new();
    for edge in edges {
        let (source, target) = (&edge["source"], &edge["target"]);
        let kind = edge["kind"].as_str().unwrap();
        let role = edge["loop_role"].as_str().unwrap_or_default();
        facts.insert(("cfg_edge", json!([owner, source, target, kind, role])));

        if matches!(kind, "true" | "false") {
            let truth = i64::from(kind == "true");
            facts.insert(("branch_taken", json!([owner, source, target, truth])));
            let test = predicate(function, source);
            facts.insert(("branch_condition", json!([owner, source, test])));
        }
    }
    facts
}

fn graph_facts(owner: &Value, function: &Value, graph: &Value) -> Facts {
    let edges = items(&graph["edges"]);
    let mut facts = edge_facts(owner, function, edges);
    let entry = &graph["entry"];
    if let Some(node) = graph.get("node") {
        facts.insert(("closure_entry", json!([owner, node, entry])));
    }
    let mut members = HashSet::from([entry]);
    for exit in items(&graph["exits"]) {
        members.insert(&exit["id"]);
        facts.insert(("cfg_exit", json!([owner, exit["id"], exit["kind"]])));
    }
    for edge in edges {
        members.extend([&edge["source"], &edge["target"]]);
    }
    for node in members {
        facts.insert(("flow_member", json!([owner, entry, node])));
    }
    facts
}

fn closure_facts(owner: &Value, function: &Value) -> Facts {
    let mut facts = Facts::new();
    for node in items(&function["nodes"]) {
        if node["kind"] != "closure" {
            continue;
        }
        let id = &node["id"];
        facts.insert(("closure", json!([owner, id])));
        for capture in items(&node["captures"]) {
            let row = json!([owner, id, capture["symbol"], capture["mode"]]);
            facts.insert(("closure_capture", row));
        }
    }
    facts
}

fn invocations(owner: &Value, function: &Value) -> Facts {
    let mut facts = Facts::new();
    for reference in items(&function["refs"]) {
        let call = &reference["node"];
        if let Some(id) = reference["closure"].as_str() {
            facts.insert(("closure_invoke", json!([owner, call, id, "direct"])));
        }
        for run in items(&reference["calls_back"]["runs"]) {
            if run["kind"] == "closure" {
                let row = json!([owner, call, run["id"], "callback"]);
                facts.insert(("closure_invoke", row));
            }
        }
    }
    facts
}

fn expected(unit: &Value) -> Facts {
    let mut facts = Facts::new();
    for function in items(&unit["functions"]) {
        let definition = items(&unit["definitions"])
            .iter()
            .find(|d| d["id"] == function["definition"])
            .unwrap();
        let owner = &definition["stable_identity"];
        facts.extend(closure_facts(owner, function));
        facts.extend(invocations(owner, function));

        let cfg = &function["cfg"];
        for graph in std::iter::once(cfg).chain(items(&cfg["closures"])) {
            facts.extend(graph_facts(owner, function, graph));
        }
    }
    facts
}

fn emitted(path: &Path) -> Facts {
    let engine = CpgEngine::from_paths_for_queries(&[path], QUERIES).unwrap();
    let mut facts = Facts::new();
    for query in QUERIES {
        let name = query.split_once('(').unwrap().0;
        let report = engine.run(query).unwrap();
        facts.extend(report.tables[0].rows.iter().map(|row| (name, json!(row))));
    }
    facts
}

fn check_fixture(path: &Path) -> HashSet<String> {
    let doc: Value = rstyle_core::cpg::transport::read_json(path).unwrap();
    let unit = &doc["unit"];
    let expected = expected(unit);
    let actual = emitted(path);
    if let Some(row) = expected.difference(&actual).next() {
        panic!("{path:?} missing {row:?}");
    }
    if let Some(row) = actual.difference(&expected).next() {
        panic!("{path:?} unexpected {row:?}");
    }

    let mut cases = HashSet::new();
    for (relation, row) in expected {
        match relation {
            "closure_capture" => cases.insert("capture".to_owned()),
            "closure_invoke" => cases.insert(row[3].as_str().unwrap().to_owned()),
            _ => continue,
        };
    }
    for graph in items(&unit["functions"])
        .iter()
        .flat_map(|f| items(&f["cfg"]["closures"]))
    {
        let branches = items(&graph["edges"])
            .iter()
            .any(|e| e["kind"] == "true" || e["kind"] == "false");
        cases.insert(if branches { "branching" } else { "branchless" }.to_owned());
    }
    cases
}

fn fixtures_in(dir: &str) -> impl Iterator<Item = PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    fs::read_dir(root.join(dir))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| is_document(path))
}

fn is_document(path: &Path) -> bool {
    let name = path.to_string_lossy();
    name.ends_with(".cpg.json") || name.ends_with(".cpg.json.zst")
}

#[test]
fn all_fixture_graphs_and_closure_facts_match_the_source_json() {
    let mut cases = HashSet::new();
    for (dir, minimum) in [
        ("../rstyle-core/src/cpg/testdata", 46),
        ("../rstyle-core/tests/testdata", 3),
        ("../../tests/frontends/go/testdata", 13),
        ("tests/data", 1),
    ] {
        let mut paths: Vec<_> = fixtures_in(dir).collect();
        assert!(paths.len() >= minimum, "missing fixtures in {dir}");
        paths.sort();
        cases.extend(paths.iter().flat_map(|path| check_fixture(path)));
    }
    for case in ["branching", "branchless", "capture", "direct", "callback"] {
        assert!(cases.contains(case), "no fixture covers {case}");
    }
}

fn nested_rows(query: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/nested-go.cpg.json");
    let engine = CpgEngine::from_paths_for_query(&[path], query).unwrap();
    json!(engine.run(query).unwrap().tables[0].rows)
}

#[test]
fn nested_call_and_shared_binding_lead_to_both_outcomes_in_the_inner_body() {
    let rows = nested_rows(
        r#"
        nested(Outer, Inner, Symbol, Op, Truth) :-
            closure_entry(F, Outer, Parent), closure_entry(F, Inner, Body),
            flow_member(F, Parent, Inner),
            closure_invoke(F, Call, Inner, "direct"), flow_member(F, Parent, Call),
            closure_capture(F, Outer, Symbol, "exclusive"),
            closure_capture(F, Inner, Symbol, "exclusive"),
            flow_member(F, Body, Branch), branch_condition(F, Branch, Test),
            operator(F, Test, Op), branch_taken(F, Branch, _, Truth).
        nested(Outer, Inner, Symbol, Op, Truth)
        "#,
    );
    assert_eq!(
        rows,
        json!([
            ["fd6760b8e.n19", "fd6760b8e.n14", "fd6760b8e.s0", "gt", 0],
            ["fd6760b8e.n19", "fd6760b8e.n14", "fd6760b8e.s0", "gt", 1]
        ])
    );
}

#[test]
fn each_entry_reaches_only_its_own_exit_even_for_an_immediate_invocation() {
    let rows = nested_rows(
        r#"flow_member("go::example.org/nested.Make", Entry, Entry),
           cfg_exit("go::example.org/nested.Make", End, _),
           cfg_reaches("go::example.org/nested.Make", Entry, End)"#,
    );
    assert_eq!(
        rows,
        json!([
            ["fd6760b8e.entry", "fd6760b8e.exit"],
            ["fd6760b8e.n14.entry", "fd6760b8e.n14.exit"],
            ["fd6760b8e.n19.entry", "fd6760b8e.n19.exit"]
        ])
    );
}

#[test]
fn a_closure_without_a_body_graph_keeps_its_capture_and_all_call_sites() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../rstyle-core/src/cpg/testdata/callback-free-agreed-production.cpg.json");
    let query = r#"closure(F, C), closure_capture(F, C, S, "shared"),
                   closure_invoke(F, Call, C, "direct")"#;
    let engine = CpgEngine::from_paths_for_query(&[path], query).unwrap();
    assert!(!engine.counts().contains_key("flow_member"));
    let sites = engine.run(query).unwrap();
    assert_eq!(sites.tables[0].rows.len(), 4);
    let entries = engine.run("closure_entry(F, C, E)").unwrap();
    assert!(entries.tables[0].rows.is_empty());
}
