//! Derive only the requested site pairs before supplying their verdicts to user rules.

mod bounds;
mod search;

use datafox::{Atom, DatafoxEnvironment, FactStore, Program, Term, Value};
use std::collections::HashMap;
use std::num::NonZeroUsize;

use search::Graph;

struct Pair<'a> {
    entry: &'a str,
    first: &'a str,
    then: &'a str,
}

const INPUT: &str = "path_candidate";
const OUTPUT: &str = "path_feasibility";
const RESULT: &str = "rstyle_path_result";

// Make the implicit dependency visible to strict summary scoping and query pruning.
// A rule that consumes verdicts may never feed those verdicts back into selection.
pub(crate) fn prepare(program: &mut Program) -> Result<(), String> {
    let used = program.used();
    if !used.contains(OUTPUT) {
        return Ok(());
    }
    let defined = program.defined();
    if defined.contains(OUTPUT) || defined.contains(RESULT) || used.contains(RESULT) {
        return Err("path_feasibility and rstyle_path_result are engine outputs".into());
    }
    if program.needed([INPUT]).contains(OUTPUT) {
        return Err("path_candidate cannot depend on path_feasibility".into());
    }
    let bridge = datafox::parse_program(
        "path_feasibility(F,E,A,B,S,R) :- path_candidate(F,E,A,B), rstyle_path_result(F,E,A,B,S,R).",
    )
    .expect("built-in path projection parses");
    program.extend(bridge);
    program.arities().map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn materialize(
    env: &DatafoxEnvironment,
    program: &mut Program,
    store: &impl FactStore,
    budget: NonZeroUsize,
) -> Result<(), String> {
    if !program.used().contains(OUTPUT) {
        return Ok(());
    }
    let selection = datafox::evaluate_in(env, program, store, Some(&[INPUT]))
        .map_err(|e| format!("path candidate evaluation error: {e}"))?;
    let candidates = selection.tuples(INPUT);
    let mut graphs = HashMap::new();
    for row in candidates {
        let owner = id(&row[0])?;
        graphs.entry(owner).or_insert_with(Graph::default);
    }
    if graphs.is_empty() {
        return Ok(());
    }
    load_graphs(store, &mut graphs);
    for row in candidates {
        let pair = Pair {
            entry: id(&row[1])?,
            first: id(&row[2])?,
            then: id(&row[3])?,
        };
        let verdict = graphs[id(&row[0])?].validate(pair, budget);
        let fields = row
            .iter()
            .cloned()
            .chain([verdict.0.into(), verdict.1.into()]);
        program.facts.push(Atom {
            predicate: RESULT.into(),
            args: fields.map(Term::Const).collect(),
        });
    }
    Ok(())
}

fn id(v: &Value) -> Result<&str, String> {
    v.as_str()
        .ok_or_else(|| "path_candidate expects string IDs".to_owned())
}

fn load_graphs<'a>(store: &'a impl FactStore, graphs: &mut HashMap<&'a str, Graph<'a>>) {
    for [owner, entry, node] in rows(store, "flow_member") {
        if let Some(graph) = graphs.get_mut(owner) {
            graph.members.insert((entry, node));
        }
    }
    for [owner, from, to, kind, _] in rows(store, "cfg_edge") {
        if let Some(graph) = graphs.get_mut(owner) {
            graph.edge(from, to, kind);
        }
    }
    load_tests(store, graphs);
}

fn load_tests<'a>(store: &'a impl FactStore, graphs: &mut HashMap<&'a str, Graph<'a>>) {
    for [owner] in rows(store, "path_conflict") {
        if let Some(graph) = graphs.get_mut(owner) {
            graph.conflict = true;
        }
    }
    for [owner, node, symbol, op, value, min, max] in rows(store, "path_test") {
        if let Some(graph) = graphs.get_mut(owner) {
            graph
                .tests
                .insert(node, bounds::Test::new(symbol, op, value, (min, max)));
        }
    }
}

// These relations come from the immutable document store, before any user facts.
fn rows<'a, const N: usize>(
    store: &'a impl FactStore,
    name: &str,
) -> impl Iterator<Item = [&'a str; N]> {
    store
        .scan(name, &[const { None }; N])
        .map(|row| std::array::from_fn(|i| row[i].as_str().expect("string CPG column")))
}
