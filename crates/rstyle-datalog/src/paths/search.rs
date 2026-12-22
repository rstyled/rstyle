//! Explore the product of one CFG, ordered-site progress and branch constraints.
//! An opaque branch may lead to a candidate but cannot establish a witness.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use super::bounds::{Bounds, Test};
use super::{Constraints, Pair, Verdict, Witness};

type Distances<'a> = HashMap<&'a str, usize>;
type Edge<'a> = (&'a str, &'a str);

#[derive(Default)]
pub(super) struct Graph<'a> {
    pub members: HashSet<(&'a str, &'a str)>,
    reverse: HashMap<&'a str, Vec<&'a str>>,
    edges: HashMap<&'a str, BTreeSet<Edge<'a>>>,
    pub tests: HashMap<&'a str, Test<'a>>,
    pub conflict: bool,
}

#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct State<'a> {
    at: &'a str,
    after_first: bool,
    opaque: bool,
    bounds: Bounds<'a>,
}

// Only newly enqueued states need a predecessor. Keep its index out of
// State so reaching the same symbolic state through a cycle still converges.
// Index zero is the empty route at the entry.
#[derive(Clone, Copy)]
struct Step<'a> {
    parent: usize,
    edge: (&'a str, &'a str, &'a str),
}

impl<'a> Step<'a> {
    fn path(mut self, history: &[Self]) -> Vec<(&'a str, &'a str, &'a str)> {
        let mut edges = vec![self.edge];
        while self.parent != 0 {
            self = history[self.parent - 1];
            edges.push(self.edge);
        }
        edges.reverse();
        edges
    }
}

struct Frontier<'a, 'w> {
    pair: Pair<'a>,
    widened: bool,
    seen: HashSet<State<'a>>,
    pending: VecDeque<(State<'a>, usize)>,
    history: Vec<Step<'a>>,
    trace: &'w mut Witness<'a>,
}

impl<'a, 'w> Frontier<'a, 'w> {
    fn start(pair: Pair<'a>, input: Constraints<'a>, trace: &'w mut Witness<'a>) -> Self {
        let initial = State {
            at: pair.entry,
            after_first: pair.entry == pair.first,
            bounds: input.bounds,
            opaque: input.opaque,
        };
        Self {
            pair,
            widened: input.widened,
            seen: HashSet::from([initial.clone()]),
            pending: VecDeque::from([(initial, 0)]),
            history: Vec::new(),
            trace,
        }
    }

    fn enqueue(&mut self, mut next: State<'a>, step: Step<'a>, closer: bool) {
        next.at = step.edge.1;
        next.after_first |= next.at == self.pair.first;
        if !self.seen.insert(next.clone()) {
            return;
        }
        if self.trace.edges.is_some() {
            self.history.push(step);
        }
        self.schedule(next, closer);
    }

    fn schedule(&mut self, next: State<'a>, closer: bool) {
        let parent = self.history.len();
        if closer && !next.opaque {
            self.pending.push_front((next, parent));
        } else {
            self.pending.push_back((next, parent));
        }
    }

    fn witness(&mut self, last: Step<'a>, bounds: &Bounds<'a>) {
        if let Some(edges) = &mut self.trace.edges {
            *edges = last.path(&self.history);
        }
        if let Some(values) = &mut self.trace.values {
            *values = bounds.values();
        }
    }
}

impl<'a> Graph<'a> {
    pub fn edge(&mut self, from: &'a str, to: &'a str, kind: &'a str) {
        if self.edges.entry(from).or_default().insert((to, kind)) {
            self.reverse.entry(to).or_default().push(from);
        }
    }

    // Distances ignore guards. They can rule out a structural dead end and
    // guide the search, but only a satisfiable path establishes a witness.
    fn distances(&self, entry: &str, goal: &'a str) -> HashMap<&'a str, usize> {
        let mut distance = HashMap::from([(goal, 0)]);
        let mut pending = VecDeque::from([goal]);
        while let Some(node) = pending.pop_front() {
            let steps = distance[node] + 1;
            for &source in self.reverse.get(node).into_iter().flatten() {
                if self.members.contains(&(entry, source)) && !distance.contains_key(source) {
                    distance.insert(source, steps);
                    pending.push_back(source);
                }
            }
        }
        distance
    }

    pub fn validate(
        &self,
        pair @ Pair { entry, first, then }: Pair<'a>,
        input: Constraints<'a>,
        trace: &mut Witness<'a>,
    ) -> Verdict {
        if self.conflict || input.conflict {
            return ("unknown", "conflicting_inputs");
        }
        if !self.members.contains(&(entry, first)) || !self.members.contains(&(entry, then)) {
            return ("unknown", "outside_body");
        }
        let start = self.distances(entry, first);
        let end = self.distances(entry, then);
        if input.impossible || !start.contains_key(entry) || !end.contains_key(first) {
            return ("infeasible", "no_path");
        }
        let remaining = input.remaining;
        let frontier = Frontier::start(pair, input, trace);
        self.search(frontier, (&start, &end), remaining)
    }

    fn search(
        &self,
        mut frontier: Frontier<'a, '_>,
        (start, end): (&Distances<'a>, &Distances<'a>),
        mut remaining: usize,
    ) -> Verdict {
        let mut result = ("infeasible", "no_path");

        while let Some((state, parent)) = frontier.pending.pop_front() {
            let Some(edges) = self.edges.get(state.at) else {
                continue;
            };
            let distance = if state.after_first { end } else { start };
            let cost = 1 + state.bounds.cost();
            for &(target, kind) in edges {
                if remaining < cost {
                    return ("unknown", "path_budget");
                }
                remaining -= cost;
                let Some(&steps) = distance.get(target) else {
                    continue;
                };
                let Some(next) = self.follow(state.clone(), kind, edges.len()) else {
                    continue;
                };
                let step = Step {
                    parent,
                    edge: (state.at, target, kind),
                };
                if state.after_first && target == frontier.pair.then {
                    if frontier.widened {
                        return ("unknown", "alternative_budget");
                    }
                    if !next.opaque {
                        frontier.witness(step, &next.bounds);
                        return ("feasible", "witness");
                    }
                    result = ("unknown", "unsupported");
                    continue;
                }
                frontier.enqueue(next, step, steps < distance[state.at]);
            }
        }
        result
    }

    fn follow(&self, mut state: State<'a>, kind: &str, fanout: usize) -> Option<State<'a>> {
        match kind {
            "true" | "false" => {
                if let Some(&test) = self.tests.get(state.at) {
                    return state.bounds.assume(test, kind == "true").then_some(state);
                }
            }
            "normal" | "return" | "break" | "continue" if fanout == 1 => return Some(state),
            _ => {}
        }
        state.opaque = true;
        Some(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroUsize;

    fn graph<'a>(edges: &[(&'a str, &'a str, &'a str)]) -> Graph<'a> {
        let mut graph = Graph::default();
        for &(from, to, kind) in edges {
            graph.members.insert(("entry", from));
            graph.members.insert(("entry", to));
            graph.edge(from, to, kind);
        }
        graph
    }

    #[test]
    fn only_the_winning_route_contributes_edges_and_values() {
        // The direct route is opaque. Via b the flag would need both values.
        let mut g = graph(&[
            ("entry", "a", "case"),
            ("entry", "b", "false"),
            ("entry", "c", "true"),
            ("b", "a", "true"),
            ("c", "a", "true"),
        ]);
        let flag = Test::new("flag", "eq", "1", ("0", "1"));
        let x = Test::new("x", "gt", "7", ("0", "10"));
        g.tests = HashMap::from([("entry", flag), ("b", flag), ("c", x)]);
        let mut input = Constraints::new(NonZeroUsize::new(32).unwrap());
        let exclude = Test::new("x", "ne", "8", ("0", "10"));
        assert!(input.bounds.assume(exclude, true));
        let pair = Pair {
            entry: "entry",
            first: "entry",
            then: "a",
        };
        let mut trace = Witness {
            edges: Some(Vec::new()),
            values: Some(Vec::new()),
        };
        assert_eq!(g.validate(pair, input, &mut trace), ("feasible", "witness"));
        let edges_found = trace.edges.unwrap();
        assert_eq!(edges_found, [("entry", "c", "true"), ("c", "a", "true")]);
        assert_eq!(trace.values.unwrap(), [("flag", 1), ("x", 9)]);
    }

    #[test]
    fn a_second_visit_requires_the_last_edge_and_the_same_budget() {
        let edges = [
            ("entry", "a", "normal"),
            ("a", "b", "normal"),
            ("b", "a", "continue"),
        ];
        let g = graph(&edges);
        let pair = Pair {
            entry: "entry",
            first: "a",
            then: "a",
        };
        for limit in [2, 3] {
            let input = || Constraints::new(NonZeroUsize::new(limit).unwrap());
            let mut trace = Witness {
                edges: Some(Vec::new()),
                values: Some(Vec::new()),
            };
            let verdict = g.validate(pair, input(), &mut trace);
            assert_eq!(verdict, g.validate(pair, input(), &mut Witness::default()));
            let edges_found = trace.edges.unwrap();
            if limit == 2 {
                assert_eq!(verdict, ("unknown", "path_budget"));
                assert!(edges_found.is_empty());
            } else {
                assert_eq!(verdict, ("feasible", "witness"));
                assert_eq!(edges_found, edges);
            }
        }
    }
}
