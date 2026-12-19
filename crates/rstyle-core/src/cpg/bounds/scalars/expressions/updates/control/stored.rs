//! One payload slot can coexist with the direct primitive accumulator. Resolve
//! every constructor relative to the same condition, so a missing payload can
//! only mean the certified other variant. The slot survives a loop back edge.

use super::super::direct_place;
use super::{Action, Edge, Evaluator, Kind, Node, NodeKind, Program, Scalar, TypeKind};
use crate::cpg::model::{Function, Symbol};
use crate::cpg::tree::parents;
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
pub(super) struct SumSlot<'a> {
    pub(super) symbol: &'a Symbol,
    pub(super) declaration: &'a Node,
    pub(super) condition: &'a Node,
    pub(super) binding: &'a Node,
    pattern: &'a Node,
}

#[derive(Default)]
pub(super) struct Frame {
    pub(super) result: Option<Scalar>,
    stored: Option<Payload>,
    pub(super) pending: Option<Scalar>,
}

enum Payload {
    Empty,
    Present(Scalar),
}

impl Frame {
    pub(super) fn store(
        &mut self,
        eval: &Evaluator<'_, '_, '_>,
        input: Option<&Node>,
        initial: bool,
        depth: usize,
    ) -> Option<()> {
        if initial != self.stored.is_none() {
            return None;
        }
        self.stored = Some(match input {
            Some(arg) => Payload::Present(eval.value(arg, depth)?),
            None => Payload::Empty,
        });
        Some(())
    }
}

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn execute_pattern(
        &mut self,
        (action, next): (Action<'a>, Edge<'a>),
        frame: &mut Frame,
        depth: usize,
    ) -> Option<Edge<'a>> {
        let (binding, value, yes) = match action {
            Action::StartPair(_) | Action::RetryPair(_, _) => {
                return self.execute_retry((action, next), frame, depth);
            }
            Action::Pattern(binding, input, yes) => {
                let value = match input {
                    Some(arg) => Some(self.value(arg, depth)?),
                    None => None,
                };
                (binding, value, yes)
            }
            Action::Tuple(pattern, subject, yes) => {
                let Scalar::Tuple(items) = self.scrutinee(subject, depth)? else {
                    return None;
                };
                return Some(if self.match_tuple(pattern, subject, &items)? {
                    yes
                } else {
                    next
                });
            }
            Action::ReadSum(binding, yes) => {
                let value = match frame.stored.as_ref()? {
                    Payload::Empty => None,
                    Payload::Present(n) => Some(n.clone()),
                };
                (binding, value, yes)
            }
            _ => return None,
        };
        let matched = value.is_some();
        self.bind_sites(&[binding], value)?;
        Some(if matched { yes } else { next })
    }

    pub(super) fn guard_pair(
        &self,
        function: &'a Function,
        plan: &mut Program<'a>,
    ) -> Option<BTreeSet<&'a str>> {
        if !self.profile.structured_control.as_ref()?.local_sum_guards
            || function.symbols.len() != 3
        {
            return None;
        }
        let slot = self.sum_slot(function)?;
        let scalar = self.mutable_slot()?;
        let primitive = self.facts.body.node(scalar.node.as_deref()?).ok()?;
        if !matches!(self.kind(primitive)?, Kind::Int(_) | Kind::Bool) {
            return None;
        }
        let mut writes = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for place in &function.places {
            let node = self.facts.body.node(&place.node).ok()?;
            let symbol = self.facts.body.symbol(self.facts.local(node)?).ok()?;
            if !symbol.mutable
                || !direct_place(place, symbol)
                || !writes.insert(place.node.as_str())
                || !ids.insert(&place.id)
            {
                return None;
            }
        }
        plan.local_sum = Some(slot);
        Some(writes)
    }

    fn sum_slot(&self, function: &'a Function) -> Option<SumSlot<'a>> {
        let mut tests = function
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::PatternCondition);
        let condition = tests.next()?;
        let parents = parents(function);
        let owner = parents.get(condition.id.as_str())?;
        let pattern = self.facts.body.child(condition, 0).ok()?;
        let subject = self.facts.body.child(condition, 1).ok()?;
        let symbol = self.facts.body.symbol(self.facts.local(subject)?).ok()?;
        let site = symbol.node.as_deref()?;
        let declaration = *parents.get(site)?;
        let initial = self.facts.body.child(declaration, 1).ok()?;
        if tests.next().is_some()
            || owner.kind != NodeKind::While
            || owner.children.first()? != &condition.id
            || !symbol.mutable
            || subject.synthetic
            || self.facts.ty(subject)?.kind != TypeKind::Sum
            || subject.ty != symbol.ty
            || declaration.kind != NodeKind::LocalDeclaration
            || declaration.children.first()? != site
            || declaration.ty != symbol.ty
            || initial.ty != symbol.ty
        {
            return None;
        }
        let (binding, _) = self.constructor_inputs(pattern, initial)?;
        Some(SumSlot {
            symbol,
            declaration,
            condition,
            binding,
            pattern,
        })
    }

    pub(super) fn sum_declaration(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let slot = plan.local_sum?;
        let local = self.facts.body.child(node, 0).ok()?;
        let initial = self.facts.body.child(node, 1).ok()?;
        if local.synthetic || local.ty != slot.symbol.ty {
            return None;
        }
        let (_, value) = self.constructor_inputs(slot.pattern, initial)?;
        let bind = plan.put(local, Action::StoreSum(value, true), next)?;
        let declare = plan.put(node, Action::Join, Edge::normal(bind))?;
        self.sum_input(initial, (Action::Join, Edge::normal(declare)), plan, depth)
    }

    pub(super) fn sum_replacement(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let slot = plan.local_sum?;
        let place = self.facts.body.child(node, 0).ok()?;
        let rhs = self.facts.body.child(node, 1).ok()?;
        if node.kind != NodeKind::Assignment
            || self.facts.ty(node)?.kind != TypeKind::Unit
            || node.children.len() != 2
            || place.synthetic
            || place.ty != slot.symbol.ty
            || rhs.ty != slot.symbol.ty
        {
            return None;
        }
        let (_, value) = self.constructor_inputs(slot.pattern, rhs)?;
        let store = plan.put(node, Action::StoreSum(value, false), next)?;
        let write = plan.put(place, Action::Join, Edge::normal(store))?;
        self.sum_input(rhs, (Action::Join, Edge::normal(write)), plan, depth)
    }
}
