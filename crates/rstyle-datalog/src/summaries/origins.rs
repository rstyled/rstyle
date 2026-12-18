//! Follow formal origins through guarded returns. A return adds an edge
//! from this caller's actual to this call only, with the callee's tests
//! rebound to that caller. This also handles calls discovered out of order.

use datafox::FactStore;
use std::collections::HashMap;

use super::inputs::{number, rows, text};
use super::{Conditions, Inputs, Point, Position, Worklist};

type Values<'a> = Worklist<'a, (Point<'a>, Position)>;
type Edges<'a> = HashMap<Point<'a>, Vec<(Point<'a>, Conditions<'a>)>>;

pub(super) struct Origins<'a>(Values<'a>);

impl<'a> Origins<'a> {
    pub fn derive(store: &'a impl FactStore, inputs: &Inputs<'a>) -> Result<Self, String> {
        let seeds = rows(store, "summary_origin");
        let mut flow = Flow::new(store, inputs, seeds.len());
        for [f, n, pos] in seeds {
            flow.push((text(f), text(n)), number(pos), Conditions::default())?;
        }
        flow.propagate()?;
        Ok(Self(flow.values))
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
        .flat_map(|(&(_, pos), choices)| {
            choices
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
    fn new(store: &'a impl FactStore, inputs: &'i Inputs<'a>, seeds: usize) -> Self {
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
            values: Worklist::with_capacity(seeds),
        }
    }

    fn propagate(&mut self) -> Result<(), String> {
        while let Some(((at, pos), guards)) = self.values.pop() {
            if let Some(&body) = self.returns.get(&at) {
                self.forward(body, pos, &guards)?;
            }
            for (next, required) in self.edges.get(&at).cloned().unwrap_or_default() {
                if let Some(combined) = guards.with(&required) {
                    self.push(next, pos, combined)?;
                }
            }
        }
        Ok(())
    }

    fn push(
        &mut self,
        node: Point<'a>,
        pos: Position,
        guards: Conditions<'a>,
    ) -> Result<(), String> {
        if let Some(bound) = self.inputs.at_site(node, guards) {
            self.values.insert((node, pos), bound)?;
        }
        Ok(())
    }

    fn forward(
        &mut self,
        body: Point<'a>,
        pos: Position,
        guards: &Conditions<'a>,
    ) -> Result<(), String> {
        for &(call, mode) in self.inputs.callers.get(&body).into_iter().flatten() {
            if mode == "direct" {
                self.push(call, pos, guards.clone())?;
            } else if mode == "call"
                && let Some(bound) = self.inputs.instantiate(guards, call)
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
                        self.push(call, origin, conditions)?;
                    }
                }
            }
        }
        Ok(())
    }
}
