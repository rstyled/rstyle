//! Select boundary and branch pairs in Datalog. Compute the same candidates
//! from the raw fixture graphs so missing edges or bodies cannot hide a gap.

mod support;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rstyle_datalog::CpgEngine;
use serde_json::{Value, json};

const QUERY: &str = r#"
    path_candidate(F,E,E,T) :- flow_member(F,E,E), cfg_edge(F,E,T,_,_).
    path_candidate(F,E,E,X) :- flow_member(F,E,X), cfg_exit(F,X,_).
    path_candidate(F,E,X,E) :- flow_member(F,E,X), cfg_exit(F,X,_).
    path_candidate(F,E,S,T) :- flow_member(F,E,S), branch_taken(F,S,T,_).
    path_candidate(F,E,S,T) :- flow_member(F,E,S), cfg_edge(F,S,T,"case",_).
    path_feasibility(F,E,S,T,Status,Reason)
"#;

type Outgoing<'a> = HashMap<&'a Value, Vec<&'a Value>>;
type Expected = HashMap<Value, (bool, Option<&'static str>)>;

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

// A strict path needs at least one edge. The deterministic walk stops before
// any split or unsupported control edge, independently of predicate extraction.
fn reaches(edges: &Outgoing<'_>, start: &Value, end: &Value, deterministic: bool) -> bool {
    let mut pending = vec![start];
    let mut seen = HashSet::new();
    while let Some(source) = pending.pop() {
        if !seen.insert(source) {
            continue;
        }
        let next = edges.get(source).map_or(&[][..], Vec::as_slice);
        for edge in next {
            let kind = edge["kind"].as_str().unwrap();
            if deterministic
                && (next.len() != 1 || !matches!(kind, "normal" | "return" | "break" | "continue"))
            {
                continue;
            }
            if edge["target"] == *end {
                return true;
            }
            pending.push(&edge["target"]);
        }
    }
    false
}

fn verdict(
    edges: &Outgoing<'_>,
    entry: &Value,
    first: &Value,
    then: &Value,
) -> Option<&'static str> {
    let prefix = |strict| first == entry || reaches(edges, entry, first, strict);
    if !prefix(false) || !reaches(edges, first, then, false) {
        return Some("infeasible");
    }
    if prefix(true) {
        if reaches(edges, first, then, true) {
            return Some("feasible");
        }
        if edges[first].iter().all(|edge| edge["kind"] == "case") {
            return Some("unknown");
        }
    }
    // Boolean guards may rule out a structurally reachable pair.
    None
}

fn candidates(owner: &Value, graph: &Value) -> Expected {
    let entry = &graph["entry"];
    let closure = graph.get("node").is_some();
    let mut edges = Outgoing::new();
    let mut pairs = Vec::new();
    for edge in items(&graph["edges"]) {
        let source = &edge["source"];
        edges.entry(source).or_default().push(edge);
        if source == entry || matches!(edge["kind"].as_str(), Some("true" | "false" | "case")) {
            pairs.push((source, &edge["target"]));
        }
    }
    for exit in items(&graph["exits"]) {
        let id = &exit["id"];
        pairs.extend([(entry, id), (id, entry)]);
    }
    pairs
        .into_iter()
        .map(|(s, t)| {
            let key = json!([owner, entry, s, t]);
            (key, (closure, verdict(&edges, entry, s, t)))
        })
        .collect()
}

fn expected(unit: &Value) -> Expected {
    let mut pairs = Expected::new();
    for function in items(&unit["functions"]) {
        let def = items(&unit["definitions"])
            .iter()
            .find(|d| d["id"] == function["definition"])
            .unwrap();
        let cfg = &function["cfg"];
        for graph in std::iter::once(cfg).chain(items(&cfg["closures"])) {
            pairs.extend(candidates(&def["stable_identity"], graph));
        }
    }
    pairs
}

fn check_fixture(path: &Path) -> HashSet<(bool, &'static str)> {
    let doc: Value = rstyle_core::cpg::transport::read_json(path).unwrap();
    let mut pairs = expected(&doc["unit"]);
    let engine = CpgEngine::from_paths_for_query(&[path], QUERY).unwrap();
    let report = engine.run(QUERY).unwrap();
    let mut covered = HashSet::new();
    for row in &report.tables[0].rows {
        let key = json!(&row[..4]);
        let (closure, status) = pairs
            .remove(&key)
            .expect("unexpected or duplicate candidate");
        let actual = row[4].to_string();
        let reason = row[5].to_string();
        assert!(
            matches!(
                (actual.as_str(), reason.as_str()),
                ("feasible", "witness") | ("infeasible", "no_path") | ("unknown", "unsupported")
            ),
            "{path:?} {row:?}"
        );
        if let Some(want) = status {
            assert_eq!(actual, want, "{path:?} {key}");
            covered.insert((closure, want));
        }
    }
    assert!(
        pairs.is_empty(),
        "{path:?} missing {:?}",
        pairs.keys().next()
    );
    covered
}

const REQUIRED_OUTCOMES: [(bool, &str); 5] = [
    (false, "feasible"),
    (false, "infeasible"),
    (false, "unknown"),
    (true, "feasible"),
    (true, "infeasible"),
];

#[test]
fn every_fixture_candidate_has_one_verdict_including_closure_bodies() {
    let covered: HashSet<_> = support::fixtures()
        .flat_map(|path| check_fixture(&path))
        .collect();
    let required = HashSet::from(REQUIRED_OUTCOMES);
    assert!(required.is_subset(&covered), "covered {covered:?}");
}

#[test]
fn real_go_branches_cover_boolean_negation_nil_and_signed_integer_tests() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = [
        root.join("tests/data/summary-go.cpg.json"),
        root.join("tests/data/nested-go.cpg.json"),
        root.join("../../tests/frontends/go/testdata/go-values.cpg.json.zst"),
    ];
    // Make's captured parameter is mutated. Unlike the other four formals it
    // cannot be treated as one stable symbol across all branch evaluations.
    let query = r#"
        selected("go::example.org/summary.Outer").
        selected("go::example.org/summary.Maybe").
        selected("go::example.org/summary.Write").
        selected("go::example.org/values.descend").
        selected("go::example.org/nested.Make").
        predicate(S,Op,V,Lo,Hi) :- selected(F), path_test(F,B,S,Op,V,Lo,Hi), branch_condition(F,B,_).
        predicate(S,Op,V,Lo,Hi)
    "#;
    let engine = CpgEngine::from_paths_for_query(&files, query).unwrap();
    let report = engine.run(query).unwrap();
    let lo = i64::MIN.to_string();
    let hi = i64::MAX.to_string();
    let expected = [
        ["f44961c42.s1", "ne", "1", "0", "1"],                 // Maybe
        ["f47cf6724.s0", "ne", "0", "0", "1"],                 // Write
        ["f6445f892.s0", "eq", "1", "0", "1"],                 // Outer
        ["fb98d7fcc.s0", "eq", "0", lo.as_str(), hi.as_str()], // descend
    ];
    assert_eq!(json!(report.tables[0].rows), json!(expected));
}
