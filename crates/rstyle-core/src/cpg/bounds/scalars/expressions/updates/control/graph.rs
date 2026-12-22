//! The destination of a back edge is the first operand reached on entry.
//! Resolve these forward references only after lowering the entire tree.

use super::{Node, NodeKind, retry::Retry, returning::TupleReturn, stored::SumSlot};
use crate::cpg::model::Function;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
pub(super) struct Edge<'a> {
    pub(super) target: &'a str,
    pub(super) kind: &'static str,
    pub(super) role: Option<&'static str>,
}

impl<'a> Edge<'a> {
    pub(super) fn normal(target: &'a str) -> Self {
        Self {
            target,
            kind: "normal",
            role: None,
        }
    }

    pub(super) fn repeat(owner: &'a Node, kind: &'static str) -> Self {
        Self {
            target: &owner.id,
            kind,
            role: Some("back_edge"),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Action<'a> {
    Join,
    Divergent,
    Branch(&'a Node, Edge<'a>),
    Pattern(&'a Node, Option<&'a Node>, Edge<'a>),
    StoreSum(Option<&'a Node>, bool),
    Tuple(&'a Node, &'a Node, Edge<'a>),
    ReadSum(&'a Node, Edge<'a>),
    StartPair(Retry<'a>),
    RetryPair([&'a Node; 2], Edge<'a>),
    EndGuard,
    Declare(&'a Node, &'a Node),
    Assign(&'a Node, &'a Node, &'a Node),
    Output(&'a Node),
}

#[derive(Default)]
pub(super) struct Program<'a> {
    steps: BTreeMap<&'a str, (Action<'a>, Edge<'a>)>,
    pub(super) tuple_return: Option<TupleReturn<'a>>,
    pub(super) retry: Option<Retry<'a>>,
    pub(super) local_sum: Option<SumSlot<'a>>,
    pub(super) scopes: Vec<&'a Node>,
    pub(super) heads: BTreeMap<&'a str, &'a str>,
    pub(super) omitted: usize,
}

/// A cursor that can only be started at the verified entry point.
pub(super) struct Execution<'p, 'a> {
    program: &'p Program<'a>,
    at: &'a str,
    exit: &'a str,
}

impl<'a> Execution<'_, 'a> {
    pub(super) fn current(&self) -> Option<(Action<'a>, Edge<'a>)> {
        self.program.steps.get(self.at).copied()
    }

    /// Follow one transfer and report whether it reached the normal exit.
    pub(super) fn advance(&mut self, edge: Edge<'a>) -> Option<bool> {
        self.at = self.program.target(edge)?;
        Some(self.at == self.exit)
    }
}

impl<'a> Program<'a> {
    pub(super) fn put(
        &mut self,
        node: &'a Node,
        action: Action<'a>,
        next: Edge<'a>,
    ) -> Option<&'a str> {
        self.steps
            .insert(&node.id, (action, next))
            .is_none()
            .then_some(node.id.as_str())
    }

    fn target(&self, edge: Edge<'a>) -> Option<&'a str> {
        if edge.role == Some("back_edge") {
            self.heads.get(edge.target).copied()
        } else {
            Some(edge.target)
        }
    }

    /// Resolve against enclosing scopes before inspecting any CFG edges.
    pub(super) fn transfer(&self, node: &Node) -> Option<(&'a Node, Edge<'a>)> {
        let mut crossed_loop = false;
        for &scope in self.scopes.iter().rev() {
            let repeating = scope.kind != NodeKind::Block;
            crossed_loop |= repeating;
            let matching = match &node.label {
                Some(label) => scope.label.as_ref() == Some(label),
                None => repeating,
            };
            if matching {
                let edge = match node.kind {
                    NodeKind::Continue if repeating => Edge::repeat(scope, "continue"),
                    NodeKind::Break => Edge {
                        target: &scope.id,
                        kind: "break",
                        role: crossed_loop.then_some("loop_exit"),
                    },
                    _ => return None,
                };
                return Some((scope, edge));
            }
        }
        None
    }

    /// Verify both outcomes of every reachable test, including statically
    /// false ones. Syntax after an unconditional transfer has no incoming edge.
    pub(super) fn verify(
        &self,
        function: &Function,
        first: &'a str,
        exit: &'a str,
    ) -> Option<Execution<'_, 'a>> {
        let cfg = &function.cfg;
        if self.steps.len() + self.omitted != function.nodes.len() {
            return None;
        }
        let mut edges = recorded_edges(function)?;
        if !edges.remove(&(cfg.entry.as_str(), first, "normal", None)) {
            return None;
        }
        let mut work = vec![first];
        let mut seen = BTreeSet::new();
        while let Some(at) = work.pop() {
            if at == exit || !seen.insert(at) {
                continue;
            }
            let &(action, next) = self.steps.get(at)?;
            let alternative = match action {
                Action::Branch(_, yes)
                | Action::Pattern(_, _, yes)
                | Action::ReadSum(_, yes)
                | Action::RetryPair(_, yes)
                | Action::Tuple(_, _, yes) => Some(yes),
                Action::Divergent => return None,
                _ => None,
            };
            for edge in [Some(next), alternative].into_iter().flatten() {
                let to = self.target(edge)?;
                if !edges.remove(&(at, to, edge.kind, edge.role)) {
                    return None;
                }
                work.push(to);
            }
        }
        edges.is_empty().then_some(Execution {
            program: self,
            at: first,
            exit,
        })
    }
}

type Link<'a> = (&'a str, &'a str, &'a str, Option<&'a str>);

/// A recorded transfer must be unique by both identity and endpoints with roles.
fn recorded_edges(function: &Function) -> Option<BTreeSet<Link<'_>>> {
    let cfg = &function.cfg;
    let mut ids = BTreeSet::new();
    let mut edges = BTreeSet::new();
    for edge in &cfg.edges {
        let link = (
            edge.source.as_str(),
            edge.target.as_str(),
            edge.kind.as_str(),
            edge.loop_role.as_deref(),
        );
        if !ids.insert(&edge.id) || !edges.insert(link) {
            return None;
        }
    }
    Some(edges)
}
