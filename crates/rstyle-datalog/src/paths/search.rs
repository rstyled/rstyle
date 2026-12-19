//! Explore the product of one CFG, ordered-site progress and branch constraints.
//! An opaque branch may lead to a candidate but cannot establish a witness.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use super::bounds::{Bounds, Test};
use super::{Constraints, Pair, Verdict};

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

struct Frontier<'a> {
    first: &'a str,
    seen: HashSet<State<'a>>,
    pending: VecDeque<State<'a>>,
}

impl<'a> Frontier<'a> {
    fn start(entry: &'a str, first: &'a str, input: Constraints<'a>) -> Self {
        let initial = State {
            at: entry,
            after_first: entry == first,
            bounds: input.bounds,
            opaque: input.opaque,
        };
        Self {
            first,
            seen: HashSet::from([initial.clone()]),
            pending: VecDeque::from([initial]),
        }
    }

    fn enqueue(&mut self, mut next: State<'a>, target: &'a str, closer: bool) {
        next.at = target;
        next.after_first |= target == self.first;
        if !self.seen.insert(next.clone()) {
            return;
        }
        if closer && !next.opaque {
            self.pending.push_front(next);
        } else {
            self.pending.push_back(next);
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
        self.search(pair, (&start, &end), input)
    }

    fn search(
        &self,
        Pair { entry, first, then }: Pair<'a>,
        (start, end): (&Distances<'a>, &Distances<'a>),
        input: Constraints<'a>,
    ) -> Verdict {
        let mut remaining = input.remaining;
        let widened = input.widened;
        let mut frontier = Frontier::start(entry, first, input);
        let mut result = ("infeasible", "no_path");

        while let Some(state) = frontier.pending.pop_front() {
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
                if state.after_first && target == then {
                    if widened {
                        return ("unknown", "alternative_budget");
                    }
                    if !next.opaque {
                        return ("feasible", "witness");
                    }
                    result = ("unknown", "unsupported");
                    continue;
                }
                frontier.enqueue(next, target, steps < distance[state.at]);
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
