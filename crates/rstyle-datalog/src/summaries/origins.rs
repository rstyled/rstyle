//! Follow formal origins through guarded returns. A return adds an edge
//! from this caller's actual to this call only, with the callee's tests
//! rebound to that caller. This also handles calls discovered out of order.

use datafox::FactStore;
use std::collections::{BTreeSet, HashMap};
use std::num::NonZeroUsize;

use super::inputs::{number, rows, text};
use super::{Conditions, Inputs, Point, Position, Worklist};

type Values<'a> = Worklist<'a, (Point<'a>, Position)>;
type Edges<'a> = HashMap<Point<'a>, Vec<(Point<'a>, Conditions<'a>)>>;

pub(super) struct Origins<'a>(Values<'a>);

impl<'a> Origins<'a> {
    pub fn derive(store: &'a impl FactStore, inputs: &Inputs<'a>, limit: NonZeroUsize) -> Self {
        let seeds = rows(store, "summary_origin");
        let mut flow = Flow::new(store, inputs, Worklist::new(seeds.len(), limit));
        for [f, n, pos] in seeds {
            flow.push((text(f), text(n)), number(pos), Conditions::default());
        }
        flow.propagate();
        Self(flow.values)
    }

    pub fn widened_functions(&self) -> BTreeSet<&'a str> {
        self.0
            .known
            .iter()
            .filter_map(|(&((f, _), _), alternatives)| alternatives.merged.then_some(f))
            .collect()
    }

    pub fn at(&self, node: Point<'a>, guards: &Conditions<'a>) -> Vec<(Position, Conditions<'a>)> {
        values_at(&self.0, node, guards)
    }
}

fn values_at<'a>(
    values: &Values<'a>,
    node: Point<'a>,
    guards: &Conditions<'a>,
) -> Vec<(Position, Conditions<'a>)> {
    values
        .known
        .range((node, 0)..=(node, i64::MAX))
        .flat_map(|(&(_, pos), alternatives)| {
            alternatives
                .choices
                .iter()
                .filter_map(move |g| Some((pos, guards.with(g)?)))
        })
        .collect()
}

struct Flow<'i, 'a> {
    inputs: &'i Inputs<'a>,
    values: Values<'a>,
    edges: Edges<'a>,
    returns: HashMap<Point<'a>, Point<'a>>,
}

impl<'i, 'a> Flow<'i, 'a> {
    fn new(store: &'a impl FactStore, inputs: &'i Inputs<'a>, values: Values<'a>) -> Self {
        let mut edges = Edges::new();
        for [f, from, to, _] in rows(store, "value_step") {
            edges
                .entry((text(f), text(from)))
                .or_default()
                .push(((text(f), text(to)), Conditions::default()));
        }
        for [f, from, to] in rows(store, "value_field_source") {
            edges
                .entry((text(f), text(from)))
                .or_default()
                .push(((text(f), text(to)), Conditions::default()));
        }
        let returns = rows(store, "value_return")
            .into_iter()
            .filter(|[f, e, n]| inputs.entries.get(&(text(f), text(n))) == Some(&text(e)))
            .map(|[f, e, n]| ((text(f), text(n)), (text(f), text(e))))
            .collect();
        Self {
            inputs,
            edges,
            returns,
            values,
        }
    }

    fn propagate(&mut self) {
        while let Some(((at, pos), guards)) = self.values.pop() {
            if let Some(&body) = self.returns.get(&at) {
                self.forward(body, pos, &guards);
            }
            for (next, required) in self.edges.get(&at).cloned().unwrap_or_default() {
                if let Some(combined) = guards.with(&required) {
                    self.push(next, pos, combined);
                }
            }
        }
    }

    fn push(&mut self, node: Point<'a>, pos: Position, guards: Conditions<'a>) {
        if let Some(bound) = self.inputs.at_site(node, guards) {
            self.values.insert((node, pos), bound, node.0);
        }
    }

    fn forward(&mut self, body: Point<'a>, pos: Position, guards: &Conditions<'a>) {
        for &(call, mode) in self.inputs.callers.get(&body).into_iter().flatten() {
            if mode == "direct" {
                self.push(call, pos, guards.clone());
            } else if mode == "call"
                && let Some(bound) = self.inputs.instantiate(guards, body.0, call)
            {
                for &arg in self
                    .inputs
                    .arguments
                    .get(&(call, pos))
                    .into_iter()
                    .flatten()
                {
                    let from = (call.0, arg);
                    self.edges
                        .entry(from)
                        .or_default()
                        .push((call, bound.clone()));
                    for (origin, conditions) in values_at(&self.values, from, &bound) {
                        self.push(call, origin, conditions);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use datafox::{InMemoryStorage, Value, parse_program};

    // A value returned along 65 independent paths is dereferenced by a
    // caller. A second caller receives the requirement via its argument.
    fn guarded_returns() -> InMemoryStorage {
        let mut store = InMemoryStorage::new();
        for n in 0..65 {
            let branch = Value::string(format!("branch{n}"));
            store.insert(
                "summary_origin",
                vec!["pick".into(), branch.clone(), 0.into()],
            );
            store.insert(
                "summary_guard",
                vec![
                    "pick".into(),
                    "entry".into(),
                    branch.clone(),
                    branch.clone(),
                    1.into(),
                ],
            );
            store.insert(
                "value_step",
                vec!["pick".into(), branch, "result".into(), "copy".into()],
            );
        }
        store
    }

    fn program_facts() -> InMemoryStorage {
        let mut store = guarded_returns();
        let program = parse_program(
            r#"
            value_entry("pick","entry").
            value_return("pick","entry","result").
            summary_site("pick","entry","result").
            summary_guard("pick","entry","result","shared",1).
            value_entry("use","entry").
            value_call("use","call","pick").
            value_argument("use","call",0,"arg").
            summary_origin("use","arg",0).
            summary_site("use","entry","read").
            summary_effect("use","read","call","requires","valid").
            value_call("outer","invoke","use").
            value_argument("outer","invoke",0,"input").
            summary_origin("outer","input",0).
            summary_site("outer","entry","invoke").
        "#,
        )
        .unwrap();
        for atom in program.facts {
            let values = atom
                .args
                .iter()
                .map(|t| t.const_value().unwrap().clone())
                .collect();
            store.insert(atom.predicate, values);
        }
        store
    }

    #[test]
    fn propagated_effects_retain_the_return_precision_and_common_guard() {
        let store = program_facts();
        let program = parse_program(
            r#"
            summary_precision(F,E,C,P,R);
            summary_condition(F,E,C,T,N,B);
            call_summary("outer",S,P,K,D,C)
        "#,
        )
        .unwrap();
        let limit = std::num::NonZeroUsize::new(64).unwrap();
        let exact = crate::summaries::derive(&store, &program, crate::DEFAULT_SUMMARY_ALTERNATIVES)
            .unwrap();
        assert!(exact.widened_functions.is_empty());
        let analysis = crate::summaries::derive(&store, &program, limit).unwrap();
        assert_eq!(analysis.widened_functions, ["pick"]);
        let error = analysis.strict_error(&program, 2, limit).unwrap();
        assert!(error.contains("pick exceeds 64"), "{error}");
        let actual: Vec<_> = analysis.facts.iter().map(ToString::to_string).collect();
        assert_eq!(
            actual,
            [
                r#"summary_precision("outer", "entry", 0, "widened", "alternative_budget")"#,
                r#"call_summary("outer", "invoke", 0, "requires", "valid", 0)"#,
                r#"summary_condition("outer", "entry", 0, "pick", "shared", 1)"#,
                r#"summary_precision("use", "entry", 1, "widened", "alternative_budget")"#,
                r#"summary_condition("use", "entry", 1, "pick", "shared", 1)"#,
            ]
        );
    }
}
