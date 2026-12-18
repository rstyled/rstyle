//! Derive a partial order for expressions with unsequenced sibling operands.
//! The control-flow graph establishes reachability but may choose one of many valid orders.
use super::Derived;
use crate::cpg::model::{AccessMode, Function, Node, NodeKind, TypeKind};
use crate::cpg::tree::{Body, Tables};
use crate::runtime_bounds::contracts::{CommunicationRoles, CommunicationRule};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EvaluationOrder {
    pub events: BTreeMap<String, String>,
    /// Operand completion and lexical effect ordering, conditional on execution.
    pub must_precede: Vec<[String; 2]>,
    /// No relative order is required by the language between these operations.
    pub unsequenced: Vec<[String; 2]>,
}

struct Context<'a, 'b> {
    body: &'b Body<'a>,
    tables: &'b Tables<'a>,
    roles: &'b CommunicationRoles,
    reads: HashSet<&'a str>,
}

fn short_circuit(roles: &CommunicationRoles, op: &str) -> bool {
    op == roles.logical_and || op == roles.logical_or
}

// Expression events and their transitive predecessor sets, capped at 48
// interesting operations. Larger expressions receive no partial summary.
struct Walk<'a, 'b, 'c> {
    ctx: &'c Context<'a, 'b>,
    reached: &'c HashSet<&'a str>,
    events: Vec<(&'a str, &'static str, u64)>,
    effect: Option<usize>,
    budget: usize,
}

impl<'a> Walk<'a, '_, '_> {
    fn event(&self, n: &Node, map_entry: bool) -> Option<(&'static str, bool)> {
        let roles = self.ctx.roles;
        match n.kind {
            NodeKind::Tuple if map_entry && n.original_kind == roles.map_entry => {
                Some(("map_store", false))
            }
            NodeKind::Call if n.original_kind == roles.call_expression => {
                let constant = self
                    .ctx
                    .tables
                    .extension(&roles.operand_modes)
                    .and_then(|m| m.get(&n.id))
                    .and_then(|v| v.get("constant"))
                    .and_then(|v| v.as_bool());
                (constant != Some(true)).then_some(("call", true))
            }
            NodeKind::Operator => match n.operator.as_deref()? {
                op if op == roles.receive => Some(("receive", true)),
                op if short_circuit(roles, op) => Some(("logical", true)),
                op if op == roles.dereference => Some(("indirection", false)),
                _ => None,
            },
            NodeKind::IndexAccess => Some(("index", false)),
            NodeKind::FieldAccess => Some(("field", false)),
            NodeKind::Identifier if self.ctx.reads.contains(n.id.as_str()) => Some(("read", false)),
            _ => None,
        }
    }

    fn walk(&mut self, n: &'a Node, state: (bool, u64), depth: usize) -> Option<u64> {
        let (map_entry, guard) = state;
        self.budget = self.budget.checked_sub(1)?;
        if depth > 96 || self.events.len() >= 48 {
            return None;
        }
        // Elided operands and closure bodies don't participate when values are evaluated.
        if !self.reached.contains(n.id.as_str()) || n.kind == NodeKind::Closure {
            return Some(0);
        }
        let map = n.kind == NodeKind::Array
            && n.ty
                .as_deref()
                .and_then(|id| self.ctx.tables.ty(id).ok())
                .is_some_and(|t| t.kind == TypeKind::Map);
        let short = n.kind == NodeKind::Operator
            && n.operator
                .as_deref()
                .is_some_and(|op| short_circuit(self.ctx.roles, op));
        let mut predecessors = guard;
        for (i, c) in n.children.iter().enumerate() {
            let prior = if short && i == 1 { predecessors } else { guard };
            predecessors |= self.walk(self.ctx.body.node(c).ok()?, (map, prior), depth + 1)?;
        }
        match self.event(n, map_entry) {
            Some(event) => self.record(n, event, predecessors),
            None => Some(predecessors),
        }
    }

    fn record(
        &mut self,
        n: &'a Node,
        event: (&'static str, bool),
        mut predecessors: u64,
    ) -> Option<u64> {
        let (kind, ordered) = event;
        let i = self.events.len();
        if i >= 48 {
            return None;
        }
        if ordered {
            if let Some(prior) = self.effect {
                predecessors |= (1 << prior) | self.events[prior].2;
            }
            self.effect = Some(i);
        }
        self.events.push((&n.id, kind, predecessors));
        Some(predecessors | (1 << i))
    }

    fn finish(self) -> Option<EvaluationOrder> {
        if self.events.len() < 2
            || !(self.effect.is_some() || self.events.iter().any(|e| e.1 == "map_store"))
        {
            return None;
        }
        let mut row = EvaluationOrder {
            events: BTreeMap::new(),
            must_precede: vec![],
            unsequenced: vec![],
        };
        for (i, (id, kind, ancestors)) in self.events.iter().enumerate() {
            row.events.insert((*id).into(), (*kind).into());
            for (j, (src, _, _)) in self.events[..i].iter().enumerate() {
                let pair = [(*src).into(), (*id).into()];
                if ancestors & (1 << j) != 0 {
                    row.must_precede.push(pair);
                } else {
                    row.unsequenced.push(pair);
                }
            }
        }
        Some(row)
    }
}

fn root<'a>(body: &Body<'a>, n: &Node) -> Option<&'a Node> {
    match n.kind {
        NodeKind::Return | NodeKind::LocalDeclaration | NodeKind::Assignment => {
            body.node(n.children.last()?).ok()
        }
        NodeKind::ExpressionStatement => {
            let v = body.child(n, 0).ok()?;
            (v.kind == NodeKind::Call).then_some(v)
        }
        _ => None,
    }
}

pub(crate) fn attach(tables: &Tables<'_>, f: &Function, derived: &mut Derived) {
    let Some(profile) = tables.flow_profile() else {
        return;
    };
    let roles = &profile.communication;
    if !roles.rules.contains(&CommunicationRule::LexicalEffects) {
        return;
    }
    if !f.nodes.iter().any(|n| {
        n.original_kind == roles.call_expression
            || n.original_kind == roles.map_entry
            || n.original_kind == roles.unary_expression
    }) {
        return;
    }
    let Ok(body) = Body::new(f) else { return };
    let ctx = Context {
        body: &body,
        tables,
        roles,
        reads: f
            .accesses
            .iter()
            .filter(|a| a.mode != AccessMode::Write)
            .map(|a| a.node.as_str())
            .collect(),
    };
    super::each_reached(f, derived, |_, reached, own| {
        for n in &f.nodes {
            let Some(rhs) = root(&body, n) else {
                continue;
            };
            if !reached.contains(rhs.id.as_str()) || own.evaluation_orders.contains_key(&rhs.id) {
                continue;
            }
            let mut w = Walk {
                ctx: &ctx,
                reached: &reached,
                events: vec![],
                effect: None,
                budget: 512,
            };
            if w.walk(rhs, (false, 0), 0).is_some()
                && let Some(rec) = w.finish()
            {
                own.evaluation_orders.insert(rhs.id.clone(), rec);
            }
        }
    });
}
