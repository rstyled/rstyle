//! Replay each witness in the source graph. A trace query must explain every
//! successful verdict without turning an inconclusive search into a witness.

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rstyle_datalog::{Cell, CpgEngine, QueryTable};
use serde_json::Value;

const VERDICTS: &str = r#"
    summary_model("go::example.org/summary.Close",0,"changes","closed").
    summary_model("go::example.org/summary.Take",0,"transfers","callee").
    path_candidate(F,E,E,T) :- flow_member(F,E,E), cfg_edge(F,E,T,_,_).
    path_candidate(F,E,E,X) :- flow_member(F,E,X), cfg_exit(F,X,_).
    path_candidate(F,E,X,E) :- flow_member(F,E,X), cfg_exit(F,X,_).
    path_candidate(F,E,S,T) :- flow_member(F,E,S), branch_taken(F,S,T,_).
    path_candidate(F,E,S,T) :- flow_member(F,E,S), cfg_edge(F,S,T,"case",_).
    summary_path_candidate(F,E,E,-1,S,C) :- summary_evidence(F,E,C,S,_,_).
    hop(F,N,G,Entry,"call") :- value_call(F,N,G), value_entry(G,Entry).
    hop(F,N,F,Entry,K) :- summary_closure(F,N,Entry,K).
    required(F,E,C,S,T) :- summary_condition_param(F,E,C,P,T), value_param(F,P,S,_).
    path_feasibility(F,E,A,B,Status,Reason);
    summary_path_feasibility(F,E,A,X,B,Y,Status,Reason)
"#;

const TRACES: &str = r#"
    path_trace(F,E,A,B,Step,From,To,Kind);
    path_witness(F,E,A,B,Symbol,Value);
    summary_path_trace(F,E,A,X,B,Y,Step,From,To,Kind);
    summary_path_witness(F,E,A,X,B,Y,Symbol,Value);
    path_test(F,Branch,Symbol,Op,Value,Min,Max);
    required(F,E,C,Symbol,Truth);
    summary_path_frame(F,E,A,X,B,Y,Endpoint,Depth,Owner,Body,Site,Kind);
    summary_evidence(F,E,C,N,G,Site);
    hop(F,Site,Target,Entry,Kind)
"#;

type Rows<'a> = BTreeMap<&'a [Cell], Vec<&'a [Cell]>>;
type Values<'a> = BTreeMap<&'a Cell, i128>;
type Bodies = BTreeMap<Vec<Cell>, Body>;

struct Body {
    closure: bool,
    edges: BTreeSet<Vec<Cell>>,
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn field(value: &Value, name: &str) -> Cell {
    Cell::Str(value[name].as_str().unwrap().to_owned())
}

fn bodies(unit: &Value) -> Bodies {
    let mut bodies = Bodies::new();
    for function in items(&unit["functions"]) {
        let def = items(&unit["definitions"])
            .iter()
            .find(|d| d["id"] == function["definition"])
            .unwrap();
        let cfg = &function["cfg"];
        for graph in std::iter::once(cfg).chain(items(&cfg["closures"])) {
            let key = vec![field(def, "stable_identity"), field(graph, "entry")];
            let edges = items(&graph["edges"])
                .iter()
                .map(|e| vec![field(e, "source"), field(e, "target"), field(e, "kind")])
                .collect();
            let closure = graph.get("node").is_some();
            bodies.insert(key, Body { closure, edges });
        }
    }
    bodies
}

fn grouped(table: &QueryTable, width: usize) -> Rows<'_> {
    let mut groups = Rows::new();
    for row in &table.rows {
        let (key, fields) = row.split_at(row.len() - width);
        groups.entry(key).or_default().push(fields);
    }
    groups
}

fn number(cell: &Cell) -> i128 {
    cell.to_string().parse().unwrap()
}

fn assignments<'a>(rows: &[&'a [Cell]]) -> Values<'a> {
    let mut values = Values::new();
    for row in rows {
        assert!(!row[0].to_string().is_empty());
        assert!(matches!(row[1], Cell::Str(_)));
        assert!(values.insert(&row[0], number(&row[1])).is_none());
    }
    values
}

fn outcome(test: &[Cell], values: &Values<'_>) -> bool {
    let (n, lo, hi) = (number(&test[2]), number(&test[3]), number(&test[4]));
    let symbol = &test[0];
    let literal = symbol.to_string().is_empty() && lo == hi;
    assert!(literal || values.contains_key(symbol), "missing {symbol}");
    let value = values.get(symbol).copied().unwrap_or(lo);
    assert!((lo..=hi).contains(&value));
    let ops = [
        ("eq", value == n),
        ("ne", value != n),
        ("lt", value < n),
        ("le", value <= n),
        ("gt", value > n),
        ("ge", value >= n),
    ];
    let op = test[1].to_string();
    ops.into_iter().find(|(name, _)| *name == op).unwrap().1
}

struct Fixture<'a> {
    bodies: Bodies,
    tests: Rows<'a>,
    required: Rows<'a>,
}

impl Fixture<'_> {
    fn replay(&self, key: &[Cell], steps: &[&[Cell]], values: &Values<'_>) {
        let body = &self.bodies[&key[..2]];
        let then = &key[if key.len() == 4 { 3 } else { 4 }];
        let mut at = &key[1];
        let mut visited = false;
        let mut symbols = BTreeSet::new();
        for (i, step) in steps.iter().enumerate() {
            assert_eq!(step[0], Cell::Int(i as i64), "{key:?}");
            assert_eq!(at, &step[1], "{key:?} broken route");
            assert!(body.edges.contains(&step[1..]), "{key:?} {step:?}");
            let kind = step[3].to_string();
            if matches!(kind.as_str(), "true" | "false") {
                let branch = [key[0].clone(), step[1].clone()];
                let tests = &self.tests[&branch[..]];
                assert_eq!(tests.len(), 1);
                assert_eq!(outcome(tests[0], values), kind == "true", "{key:?}");
                if !tests[0][0].to_string().is_empty() {
                    symbols.insert(&tests[0][0]);
                }
            }
            visited |= at == &key[2];
            at = &step[2];
            assert_eq!(visited && at == then, i + 1 == steps.len(), "{key:?}");
        }
        // Only an applied case can constrain a symbol outside the caller's route.
        if key.len() == 4 {
            assert_eq!(symbols.len(), values.len(), "{key:?}");
        } else {
            let case = [key[0].clone(), key[1].clone(), key[5].clone()];
            for test in self.required.get(&case[..]).into_iter().flatten() {
                assert_eq!(values[&test[0]], number(&test[1]), "{key:?}");
            }
        }
    }

    fn verify(
        &self,
        verdicts: &QueryTable,
        traces: &QueryTable,
        witnesses: &QueryTable,
    ) -> BTreeSet<bool> {
        let mut routes = grouped(traces, 4);
        let mut bindings = grouped(witnesses, 2);
        let mut covered = BTreeSet::new();
        for row in &verdicts.rows {
            let (key, result) = row.split_at(row.len() - 2);
            if result[0].to_string() == "feasible" {
                let steps = routes.remove(key).expect("missing feasible route");
                let rows = bindings.remove(key).unwrap_or_default();
                self.replay(key, &steps, &assignments(&rows));
                covered.insert(self.bodies[&key[..2]].closure);
            }
        }
        assert!(
            routes.is_empty(),
            "unexpected trace {:?}",
            routes.keys().next()
        );
        assert!(
            bindings.is_empty(),
            "unexpected witness {:?}",
            bindings.keys().next()
        );
        covered
    }
}

// Check each call boundary independently of the recorded derivation.
// Each selected case here is on the second endpoint only.
fn check_chains(tables: &[QueryTable]) {
    let mut chains = grouped(&tables[8], 6);
    let evidence = grouped(&tables[9], 3);
    let hops: BTreeSet<_> = tables[10].rows.iter().map(Vec::as_slice).collect();
    for row in &tables[1].rows {
        if row[6].to_string() != "feasible" {
            continue;
        }
        let chain = chains.remove(&row[..6]).expect("missing summary frames");
        let case = [row[0].clone(), row[1].clone(), row[5].clone()];
        let source = &evidence[&case[..]];
        assert_eq!(source.len(), 1);
        assert_eq!(source[0][0], row[4]);
        assert_eq!(chain[0][2..4], row[..2]);
        assert_eq!(chain[0][4], row[4]);
        for (depth, frame) in chain.iter().enumerate() {
            assert_eq!(frame[0].to_string(), "then");
            assert_eq!(frame[1], Cell::Int(depth as i64));
            if let Some(next) = chain.get(depth + 1) {
                let hop = [
                    frame[2].clone(),
                    frame[4].clone(),
                    next[2].clone(),
                    next[3].clone(),
                    frame[5].clone(),
                ];
                assert!(hops.contains(&hop[..]), "unresolved call {hop:?}");
            } else {
                assert_eq!(frame[5].to_string(), "effect");
                assert_eq!(frame[2], source[0][1]);
                assert_eq!(frame[4], source[0][2]);
            }
        }
    }
    assert!(
        chains.is_empty(),
        "unexpected frames {:?}",
        chains.keys().next()
    );
}

fn check(path: &Path) -> [BTreeSet<bool>; 2] {
    let input = format!("{VERDICTS}; {TRACES}");
    let engine = CpgEngine::from_paths_for_query(&[path], &input).unwrap();
    let baseline = engine.run(VERDICTS).unwrap();
    let tables = engine.run(&input).unwrap().tables;
    let doc: Value = rstyle_core::cpg::transport::read_json(path).unwrap();
    let fixture = Fixture {
        bodies: bodies(&doc["unit"]),
        tests: grouped(&tables[6], 5),
        required: grouped(&tables[7], 2),
    };
    check_chains(&tables);
    std::array::from_fn(|i| {
        assert_eq!(baseline.tables[i].rows, tables[i].rows, "{path:?}");
        fixture.verify(&tables[i], &tables[2 + i * 2], &tables[3 + i * 2])
    })
}

#[test]
fn replay_every_local_and_applied_witness_including_closures() {
    let mut local = BTreeSet::new();
    let mut applied = BTreeSet::new();
    for path in support::fixtures() {
        let [plain, summary] = check(&path);
        local.extend(plain);
        applied.extend(summary);
    }
    assert_eq!(local, BTreeSet::from([false, true]));
    assert_eq!(applied, local);
}
