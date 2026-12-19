//! Derive only the requested site pairs before supplying their verdicts to user rules.

mod bounds;
mod cases;
mod search;

use datafox::{Atom, DatafoxEnvironment, FactStore, Program, Term, Value};
use std::collections::HashMap;
use std::num::NonZeroUsize;

use cases::Constraints;
pub(crate) use cases::{Applied, Bindings, Operand};
use search::Graph;
type Verdict = (&'static str, &'static str);

#[derive(Clone, Copy)]
struct Pair<'a> {
    entry: &'a str,
    first: &'a str,
    then: &'a str,
}

#[derive(Clone, Copy)]
struct Relation {
    input: &'static str,
    output: &'static str,
    result: &'static str,
    args: &'static str,
}

const LOCAL: Relation = Relation {
    input: "path_candidate",
    output: "path_feasibility",
    result: "rstyle_path_result",
    args: "F,E,A,B",
};
pub(crate) const SUMMARY_OUTPUT: &str = "summary_path_feasibility";
pub(crate) const SUMMARY_INPUT: &str = "summary_path_candidate";
const SUMMARY: Relation = Relation {
    input: SUMMARY_INPUT,
    output: SUMMARY_OUTPUT,
    result: "rstyle_summary_path_result",
    args: "F,E,A,X,B,Y",
};

fn relations(program: &Program) -> impl Iterator<Item = Relation> {
    let used = program.used();
    [LOCAL, SUMMARY]
        .into_iter()
        .filter(move |r| used.contains(r.output))
}

// Make the implicit dependencies visible to strict scoping and query pruning.
// Both forms select candidates before either starts validating paths.
pub(crate) fn prepare(program: &mut Program) -> Result<(), String> {
    let used = program.used();
    for Relation {
        input,
        output,
        result,
        args,
    } in relations(program).collect::<Vec<_>>()
    {
        let defined = program.defined();
        if defined.contains(output) || defined.contains(result) || used.contains(result) {
            return Err(format!("{output} and {result} are engine outputs"));
        }
        let needed = program.needed([input]);
        for other in [LOCAL, SUMMARY] {
            if needed.contains(other.output) {
                return Err(format!("{input} cannot depend on {}", other.output));
            }
        }
        let bridge = datafox::parse_program(&format!(
            "{output}({args},S,R) :- {input}({args}), {result}({args},S,R)."
        ))
        .expect("built-in path projection parses");
        program.extend(bridge);
        program.arities().map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub(crate) fn materialize(
    env: &DatafoxEnvironment,
    program: &mut Program,
    store: &impl FactStore,
    validation: Validation<'_>,
) -> Result<(), String> {
    let relations: Vec<_> = relations(program).collect();
    if relations.is_empty() {
        return Ok(());
    }
    let inputs: Vec<_> = relations.iter().map(|r| r.input).collect();
    let selection = datafox::evaluate_in(env, program, store, Some(&inputs))
        .map_err(|e| format!("path candidate evaluation error: {e}"))?;
    let mut graphs = HashMap::new();
    for input in inputs {
        for row in selection.tuples(input) {
            graphs.entry(id(&row[0])?).or_insert_with(Graph::default);
        }
    }
    if graphs.is_empty() {
        return Ok(());
    }
    load_graphs(store, &mut graphs);
    for relation in relations {
        for row in selection.tuples(relation.input) {
            let graph = &graphs[id(&row[0])?];
            let verdict = validation.check(graph, row)?;
            let fields = row
                .iter()
                .cloned()
                .chain([verdict.0.into(), verdict.1.into()]);
            program.facts.push(Atom {
                predicate: relation.result.into(),
                args: fields.map(Term::Const).collect(),
            });
        }
    }
    Ok(())
}

pub(crate) struct Validation<'a> {
    pub budget: NonZeroUsize,
    pub cases: &'a [Applied<'a>],
}

impl<'a> Validation<'a> {
    fn check(&self, graph: &Graph<'a>, row: &'a [Value]) -> Result<Verdict, String> {
        let pair = Pair {
            entry: id(&row[1])?,
            first: id(&row[2])?,
            then: id(&row[if row.len() == 4 { 3 } else { 4 }])?,
        };
        let mut constraints = Constraints::new(self.budget);
        if let [owner, _, _, x, _, y] = row {
            for (site, value) in [(pair.first, x), (pair.then, y)] {
                let Value::Integer(index) = value else {
                    return Err("summary_path_candidate expects integer case IDs".into());
                };
                if *index == -1 {
                    continue;
                }
                let Some(case) = self.cases.get(*index as usize) else {
                    return Ok(("unknown", "invalid_case"));
                };
                if (id(owner)?, pair.entry, site) != case.at {
                    return Ok(("unknown", "invalid_case"));
                }
                constraints.include(case);
            }
        }
        Ok(graph.validate(pair, constraints))
    }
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
