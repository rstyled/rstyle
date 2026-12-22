//! Derive only the requested site pairs before supplying their verdicts to user rules.

mod bounds;
mod cases;
mod output;
mod search;

use datafox::{DatafoxEnvironment, FactStore, Program, Value};
use std::collections::{BTreeSet, HashMap};
use std::num::NonZeroUsize;

use cases::Constraints;
pub(crate) use cases::{Applied, Bindings, Operand};
pub(crate) use output::{Frame, Link};
use output::{Output, Witness};
use search::Graph;
type Verdict = (&'static str, &'static str);

#[derive(Clone, Copy)]
struct Pair<'a> {
    entry: &'a str,
    first: &'a str,
    then: &'a str,
}

pub(crate) const SUMMARY_INPUT: &str = "summary_path_candidate";
pub(crate) const FRAMES: &str = "summary_path_frame";

// Public query predicate and the internal rows computed by the solver.
type Projection = (&'static str, &'static str);
const FRAME_ROWS: Projection = (FRAMES, "rstyle_summary_path_frame");

#[derive(Clone, Copy)]
struct Family {
    input: &'static str,
    args: &'static str,
    verdict: Projection,
    trace: Projection,
    witness: Projection,
}

const LOCAL: Family = Family {
    input: "path_candidate",
    args: "F,E,A,B",
    verdict: ("path_feasibility", "rstyle_path_result"),
    trace: ("path_trace", "rstyle_path_trace"),
    witness: ("path_witness", "rstyle_path_witness"),
};
const SUMMARY: Family = Family {
    input: SUMMARY_INPUT,
    args: "F,E,A,X,B,Y",
    verdict: ("summary_path_feasibility", "rstyle_summary_path_result"),
    trace: ("summary_path_trace", "rstyle_summary_path_trace"),
    witness: ("summary_path_witness", "rstyle_summary_path_witness"),
};

type Names = BTreeSet<String>;

impl Family {
    fn outputs(self) -> impl Iterator<Item = (Projection, &'static str)> {
        let standard = [
            (self.verdict, "S,R"),
            (self.trace, "I,U,V,K"),
            (self.witness, "Symbol,Value"),
        ];
        let frames =
            (self.input == SUMMARY_INPUT).then_some((FRAME_ROWS, "End,D,Owner,Entry,Site,K"));
        standard.into_iter().chain(frames)
    }

    fn requested(self, used: &Names) -> bool {
        self.outputs().any(|((name, _), _)| used.contains(name))
    }

    fn output<'a>(self, used: &Names, program: &'a mut Program) -> Output<'a> {
        let requested = |(name, result): Projection| used.contains(name).then_some(result);
        Output {
            verdict: requested(self.verdict),
            edges: requested(self.trace),
            values: requested(self.witness),
            frames: requested(FRAME_ROWS),
            facts: &mut program.facts,
        }
    }
}

pub(crate) fn summary_output(name: &str) -> bool {
    SUMMARY.outputs().any(|((output, _), _)| output == name)
}

// The bridge keeps selection dependencies visible when a strict batch
// discards a query, even if that query only requested one kind of evidence.
pub(crate) fn prepare(program: &mut Program) -> Result<(), String> {
    let used = program.used();
    let families = [LOCAL, SUMMARY];
    for family in families.into_iter().filter(|f| f.requested(&used)) {
        let Family { input, args, .. } = family;
        let needed = program.needed([input]);
        for ((name, _), _) in families.into_iter().flat_map(Family::outputs) {
            if needed.contains(name) {
                return Err(format!("{input} cannot depend on {name}"));
            }
        }
        for ((output, result), extra) in family
            .outputs()
            .filter(|((name, _), _)| used.contains(*name))
        {
            let defined = program.defined();
            if defined.contains(output) || defined.contains(result) || used.contains(result) {
                return Err(format!("{output} and {result} are engine outputs"));
            }
            let bridge = datafox::parse_program(&format!(
                "{output}({args},{extra}) :- {input}({args}), {result}({args},{extra})."
            ))
            .expect("built-in path projection parses");
            program.extend(bridge);
        }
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
    let used = program.used();
    let families: Vec<_> = [LOCAL, SUMMARY]
        .into_iter()
        .filter(|f| f.requested(&used))
        .collect();
    if families.is_empty() {
        return Ok(());
    }
    let inputs: Vec<_> = families.iter().map(|r| r.input).collect();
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
    for family in families {
        let mut output = family.output(&used, program);
        for row in selection.tuples(family.input) {
            let graph = &graphs[id(&row[0])?];
            validation.emit(graph, row, &mut output)?;
        }
    }
    Ok(())
}

pub(crate) struct Validation<'a> {
    pub budget: NonZeroUsize,
    pub cases: &'a [Applied<'a>],
    pub frames: &'a [Frame<'a>],
}

impl<'a> Validation<'a> {
    fn emit(
        &self,
        graph: &Graph<'a>,
        row: &'a [Value],
        output: &mut Output<'_>,
    ) -> Result<(), String> {
        let mut trace = output.trace();
        let verdict = self.check(graph, row, &mut trace)?;
        if verdict == ("feasible", "witness")
            && let [_, _, _, Value::Integer(x), _, Value::Integer(y)] = row
        {
            for (end, index) in [("first", *x), ("then", *y)] {
                if let Some(case) = self.cases.get(index as usize) {
                    output.chain(row, (end, case.frame), self.frames);
                }
            }
        }
        output.emit(row, verdict, trace);
        Ok(())
    }

    fn check(
        &self,
        graph: &Graph<'a>,
        row: &'a [Value],
        trace: &mut Witness<'a>,
    ) -> Result<Verdict, String> {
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
        Ok(graph.validate(pair, constraints, trace))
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
