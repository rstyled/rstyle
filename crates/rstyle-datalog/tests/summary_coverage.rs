//! Check summary inputs against raw fixture JSON without using the CPG flow or syntax helpers.

mod support;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rstyle_datalog::CpgEngine;
use serde_json::{Value, json};

const QUERIES: &[&str] = &[
    "summary_site(F, Entry, Site)",
    "summary_guard(F, Entry, Site, Test, Truth)",
    "summary_effect(F, Site, Operand, Kind, Detail)",
];

type Facts = HashSet<(&'static str, Value)>;
type Outgoing<'a> = HashMap<&'a Value, Vec<&'a Value>>;

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn reachable<'a>(
    entry: &'a Value,
    outgoing: &Outgoing<'a>,
    omit: Option<(&Value, &Value)>,
) -> HashSet<&'a Value> {
    let mut pending = vec![entry];
    let mut seen = HashSet::new();
    while let Some(source) = pending.pop() {
        if !seen.insert(source) {
            continue;
        }
        for &edge in outgoing.get(source).into_iter().flatten() {
            if omit != Some((source, &edge["kind"])) {
                pending.push(&edge["target"]);
            }
        }
    }
    seen
}

fn condition<'a>(function: &'a Value, source: &Value) -> &'a Value {
    let node = items(&function["nodes"])
        .iter()
        .find(|node| node["id"] == *source)
        .expect("branch source");
    let children = items(&node["children"]);
    if node["kind"] == "block" && node["label"].is_null() {
        return children.last().unwrap_or(&node["id"]);
    }
    if node["kind"] == "expression_statement" && children.len() == 1 {
        return &children[0];
    }
    &node["id"]
}

fn graph_facts(owner: &Value, function: &Value, graph: &Value) -> Facts {
    let entry = &graph["entry"];
    let edges = items(&graph["edges"]);
    let mut outgoing = Outgoing::new();
    for edge in edges {
        outgoing.entry(&edge["source"]).or_default().push(edge);
    }
    let sites = reachable(entry, &outgoing, None);
    let mut facts: Facts = sites
        .iter()
        .map(|site| ("summary_site", json!([owner, entry, site])))
        .collect();

    // A required outcome is exactly one whose removal disconnects the site.
    // A join still reachable via the other arm must not carry this guard.
    for edge in edges {
        let (source, kind) = (&edge["source"], &edge["kind"]);
        if !matches!(kind.as_str(), Some("true" | "false")) || !sites.contains(source) {
            continue;
        }
        let test = condition(function, source);
        let truth = i64::from(kind == "true");
        let without = reachable(entry, &outgoing, Some((source, kind)));
        for site in sites.difference(&without) {
            facts.insert(("summary_guard", json!([owner, entry, site, test, truth])));
        }
    }
    facts
}

fn expected(unit: &Value) -> (Facts, HashSet<&'static str>) {
    let mut facts = Facts::new();
    let mut cases = HashSet::new();
    for function in items(&unit["functions"]) {
        let definition = items(&unit["definitions"])
            .iter()
            .find(|d| d["id"] == function["definition"])
            .unwrap();
        let owner = &definition["stable_identity"];
        let cfg = &function["cfg"];
        for graph in std::iter::once(cfg).chain(items(&cfg["closures"])) {
            let closure = graph.get("node").is_some();
            let body = graph_facts(owner, function, graph);
            for (name, row) in &body {
                cases.insert(match *name {
                    "summary_site" if closure => "closure site",
                    "summary_site" => "outer site",
                    "summary_guard" if closure => "closure guard",
                    "summary_guard" if row[4] == 1 => "true guard",
                    _ => "false guard",
                });
            }
            facts.extend(body);
        }

        for node in items(&function["nodes"]) {
            if node["kind"] == "operator"
                && node["operator"] == "deref"
                && let [operand] = items(&node["children"])
            {
                let row = json!([owner, node["id"], operand, "requires", "valid"]);
                facts.insert(("summary_effect", row));
                cases.insert("explicit dereference");
            }
        }
    }
    (facts, cases)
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

fn check_fixture(path: &Path) -> HashSet<&'static str> {
    let doc: Value = rstyle_core::cpg::transport::read_json(path).unwrap();
    let (expected, cases) = expected(&doc["unit"]);
    let actual = emitted(path);
    assert_eq!(
        expected.difference(&actual).next(),
        None,
        "{path:?} missing facts"
    );
    // Explicit dereferences are only a subset of the source effects.
    let extra = actual
        .difference(&expected)
        .find(|(name, _)| *name != "summary_effect");
    assert_eq!(extra, None, "{path:?} unexpected facts");

    cases
}

#[test]
fn all_fixture_summary_inputs_cover_the_source_json() {
    let cases: HashSet<_> = support::fixtures()
        .flat_map(|path| check_fixture(&path))
        .collect();
    check_cases(&cases);
}

fn check_cases(cases: &HashSet<&str>) {
    for case in [
        "outer site",
        "closure site",
        "closure guard",
        "true guard",
        "false guard",
        "explicit dereference",
    ] {
        assert!(cases.contains(case), "no fixture covers {case}");
    }
}

// Check that the source actions actually survive projection onto formals.
// The expected side uses only raw effects, reachable sites and incoming reads.
// Multiple origins, forwarded returns and call chains can add further cases.
const PROJECTION: &str = r#"
    direct(F,E,P,K,D,S) :- summary_effect(F,S,N,K,D), summary_site(F,E,S),
        value_seed(F,"param",Sym,N), value_param(F,P,Sym,_).
    reported(F,E,P,K,D,S) :- function_summary(F,E,P,K,D,C),
        summary_evidence(F,E,C,S,F,S).
    evidence(F,E,C) :- summary_evidence(F,E,C,_,_,_).
    marked(F,E,C) :- summary_precision(F,E,C,"exact","none").
    direct(F,E,P,K,D,S); reported(F,E,P,K,D,S); evidence(F,E,C); marked(F,E,C)
"#;

fn check_projection(path: &Path) -> usize {
    let engine = CpgEngine::from_paths_for_query(&[path], PROJECTION).unwrap();
    let report = engine.run_strict(PROJECTION).unwrap();
    assert!(report.widened_functions.is_empty(), "{path:?}");
    assert_eq!(
        report.tables[2].rows, report.tables[3].rows,
        "{path:?} precision coverage"
    );
    let direct = &report.tables[0].rows;
    let reported = &report.tables[1].rows;
    for row in direct {
        assert!(reported.contains(row), "{path:?} lost summary for {row:?}");
    }
    direct.len()
}

#[test]
fn direct_formal_operations_are_queryable_as_function_summaries() {
    let checked: usize = support::fixtures()
        .map(|path| check_projection(&path))
        .sum();
    assert!(checked > 0, "fixtures must include operations on formals");
}
