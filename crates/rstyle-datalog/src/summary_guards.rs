//! Branch outcomes required on every path from a body's entry to a site.

use std::collections::HashMap;
use std::ops::Range;

use rstyle_core::cpg::flow::{Flow, Vertex};
use rstyle_core::cpg::model::{CfgEdge, Function};

use crate::emit::{Arg, Emitter, Rel};
use crate::emit_syntax::condition;

pub(crate) fn emit_guards(emitter: &mut Emitter, owner: Arg<'_>, function: &Function) {
    let tests = function
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), condition(node)))
        .collect();
    let guards = Guards { owner, tests };
    let cfg = &function.cfg;
    guards.emit_body(emitter, (&cfg.entry, &cfg.edges), Flow::of(function));
    for body in &cfg.closures {
        guards.emit_body(emitter, (&body.entry, &body.edges), Flow::of_closure(body));
    }
}

struct Guards<'a> {
    owner: Arg<'a>,
    tests: HashMap<&'a str, &'a str>,
}

impl Guards<'_> {
    fn emit_body(
        &self,
        emitter: &mut Emitter,
        (entry, edges): (&str, &[CfgEdge]),
        flow: Option<Flow<'_>>,
    ) {
        let entry = Arg::Str(entry);
        let Some(flow) = flow else {
            // An edgeless CFG still reaches its entry.
            emitter.row(Rel::SummarySite, &[self.owner, entry, entry]);
            return;
        };
        let order = flow.order();
        for &vertex in &order {
            let site = Arg::Str(flow.id(vertex));
            emitter.row(Rel::SummarySite, &[self.owner, entry, site]);
        }

        if edges.iter().any(|edge| outcome(edge).is_some()) {
            let tree = Dominated::new(&flow, &order);
            self.emit_outcomes(emitter, entry, (&tree, edges));
        }
    }

    fn emit_outcomes(
        &self,
        emitter: &mut Emitter,
        entry: Arg<'_>,
        (tree, edges): (&Dominated<'_>, &[CfgEdge]),
    ) {
        let guards = tree.required(edges);
        for &target in &tree.sites {
            let Some(&Some((source, truth))) = guards.get(target) else {
                continue;
            };
            let Some(&test) = self.tests.get(source) else {
                continue;
            };
            for &site in &tree.sites[tree.subtrees[target].clone()] {
                emitter.row(
                    Rel::SummaryGuard,
                    &[
                        self.owner,
                        entry,
                        Arg::Str(site),
                        Arg::Str(test),
                        Arg::Bool(truth),
                    ],
                );
            }
        }
    }
}

fn outcome(edge: &CfgEdge) -> Option<(&str, bool)> {
    let truth = match edge.kind.as_str() {
        "true" => true,
        "false" => false,
        _ => return None,
    };
    Some((&edge.source, truth))
}

fn dominator_children(flow: &Flow<'_>, order: &[Vertex]) -> Vec<Vec<Vertex>> {
    let dominators = flow.dominators();
    let mut children = vec![Vec::new(); order.iter().max().copied().unwrap_or(0) + 1];
    for &vertex in &order[1..] {
        // Core omits the root from immediate dominators.
        let parent = dominators.parent(vertex).unwrap_or(flow.entry());
        children[parent].push(vertex);
    }
    children
}

/// Each dominator subtree is a contiguous slice of the preorder. This keeps
/// back-edge checks constant time and visits a guarded site once per fact.
struct Dominated<'a> {
    sites: Vec<&'a str>,
    subtrees: HashMap<&'a str, Range<usize>>,
}

impl<'a> Dominated<'a> {
    fn new(flow: &Flow<'a>, order: &[Vertex]) -> Self {
        let children = dominator_children(flow, order);
        let mut sites = Vec::with_capacity(order.len());
        let mut subtrees = HashMap::with_capacity(order.len());
        let mut stack = vec![(flow.entry(), None)];
        while let Some((vertex, start)) = stack.pop() {
            if let Some(start) = start {
                subtrees.insert(flow.id(vertex), start..sites.len());
            } else {
                stack.push((vertex, Some(sites.len())));
                sites.push(flow.id(vertex));
                stack.extend(children[vertex].iter().map(|&child| (child, None)));
            }
        }
        Self { sites, subtrees }
    }

    /// An edge from inside the target's subtree cannot be the first arrival
    /// there. All other reachable arrivals must agree on the test and truth,
    /// including parallel edges. The outcome then guards the entire subtree.
    fn required<'e>(&self, edges: &'e [CfgEdge]) -> HashMap<&'e str, Option<(&'e str, bool)>> {
        let mut guards = HashMap::new();
        for edge in edges {
            let Some(source) = self.subtrees.get(edge.source.as_str()) else {
                continue;
            };
            let target = edge.target.as_str();
            if self.subtrees[target].contains(&source.start) {
                continue;
            }
            let guard = outcome(edge);
            let first = guards.entry(target).or_insert(guard);
            if *first != guard {
                *first = None;
            }
        }
        guards
    }
}
