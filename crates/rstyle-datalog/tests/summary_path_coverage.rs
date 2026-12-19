//! A missing summary or verdict must fail even when every remaining path is correct.

mod support;

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use rstyle_datalog::{Cell, CpgEngine};
use serde_json::{Value, json};

const MODELS: &str = r#"
    summary_model("go::example.org/summary.Close",0,"changes","closed").
    summary_model("go::example.org/summary.Take",0,"transfers","callee").
"#;
const EVIDENCE: &str = "summary_evidence(F,E,C,Site,Origin,Source)";
const PATHS: &str = r#"
    summary_path_candidate(F,E,E,-1,S,C) :- summary_evidence(F,E,C,S,_,_).
    summary_path_feasibility(F,E,Start,From,Site,C,Status,Reason)
"#;

// Case numbers are local to a program. Compare application and source sites
// when asking for phase three evidence with and without path validation.
fn sites(rows: &[Vec<Cell>]) -> HashSet<Value> {
    rows.iter()
        .map(|r| json!([r[0], r[1], r[3], r[4], r[5]]))
        .collect()
}

fn check_verdicts(path: &Path, evidence: &[Vec<Cell>], verdicts: &[Vec<Cell>]) {
    let mut pending: BTreeSet<_> = evidence
        .iter()
        .map(|r| [&r[0], &r[1], &r[2], &r[3]])
        .collect();
    for row in verdicts {
        assert_eq!(row[1], row[2], "{path:?} wrong starting site");
        assert_eq!(row[3], Cell::Int(-1), "{path:?} expected a plain entry");
        let key = [&row[0], &row[1], &row[5], &row[4]];
        assert!(
            pending.remove(&key),
            "{path:?} unexpected or duplicate verdict {row:?}"
        );
        assert!(
            matches!(
                (row[6].to_string().as_str(), row[7].to_string().as_str()),
                ("feasible", "witness") | ("infeasible", "no_path") | ("unknown", "unsupported")
            ),
            "{path:?} {row:?}"
        );
    }
    assert!(pending.is_empty(), "{path:?} missing {:?}", pending.first());
}

fn check_fixture(path: &Path) {
    let summaries = format!("{MODELS} {EVIDENCE}");
    let paths = format!("{MODELS} {PATHS}; {EVIDENCE}");
    let engine = CpgEngine::from_paths_for_queries(&[path], &[&summaries, &paths]).unwrap();
    let baseline = engine.run(&summaries).unwrap();
    let report = engine.run(&paths).unwrap();
    let verdicts = &report.tables[0].rows;
    let evidence = &report.tables[1].rows;
    assert_eq!(sites(&baseline.tables[0].rows), sites(evidence), "{path:?}");
    check_verdicts(path, evidence, verdicts);
    if path.ends_with("summary-go.cpg.json") {
        check_modeled_calls(path, verdicts);
    }
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

// Every dispatched call in these functions may close a handle, either directly,
// through a wrapper, recursively or via a closure. Derive sites and enclosing
// entries from the source so a gap in both phase three and four is visible.
fn check_modeled_calls(path: &Path, verdicts: &[Vec<Cell>]) {
    const CALLERS: [&str; 8] = [
        "Maybe",
        "Outer",
        "Recur",
        "Deferred",
        "Immediate",
        "ViaLocal",
        "Relay",
        "Many",
    ];
    let doc: Value = rstyle_core::cpg::transport::read_json(path).unwrap();
    let unit = &doc["unit"];
    let actual: HashSet<_> = verdicts
        .iter()
        .map(|row| json!([row[0], row[1], row[4]]))
        .collect();
    let mut expected = HashSet::new();
    for function in items(&unit["functions"]) {
        if !CALLERS.contains(&function["name"].as_str().unwrap_or_default()) {
            continue;
        }
        let def = items(&unit["definitions"])
            .iter()
            .find(|d| d["id"] == function["definition"])
            .unwrap();
        let cfg = &function["cfg"];
        for call in items(&function["refs"])
            .iter()
            .filter(|r| r.get("dispatch").is_some())
        {
            let site = &call["node"];
            let body = std::iter::once(cfg)
                .chain(items(&cfg["closures"]))
                .find(|g| items(&g["edges"]).iter().any(|e| e["target"] == *site))
                .unwrap();
            expected.insert(json!([def["stable_identity"], body["entry"], site]));
        }
    }
    assert_eq!(expected.len(), 27);
    assert_eq!(expected.difference(&actual).next(), None);
}

#[test]
fn all_fixture_effect_cases_receive_one_verdict_in_their_own_body() {
    for path in support::fixtures() {
        check_fixture(&path);
    }
}
