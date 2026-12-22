//! Direct calls into one closed, non-calling body in the same unit. No frame
//! shares bindings or writes with its caller. A declaration alone is insufficient.

use super::{Evaluator, Facts, Node, NodeKind, Scalar, TypeKind};
use crate::cpg::model::{AccessMode, Callable, Function, Ref, RefStatus, Scope, TargetKind};
use crate::cpg::tree::Body;
use crate::runtime_bounds::contracts::LeafCalls;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct OperandOrder<'a> {
    order: Vec<&'a str>,
    seen: BTreeSet<&'a str>,
}

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn leaf(&self, call: &Node, depth: usize) -> Option<Scalar> {
        let roles = self.profile.leaf_calls.as_ref()?;
        let (id, args) = call.children.split_first()?;
        let name = self.facts.body.node(id).ok()?;
        let function = self.direct_target(call, name, roles)?;
        if args.len() != function.signature.parameters.len() || !leaf_body(function) {
            return None;
        }

        let body = Body::new(function).ok()?;
        let facts = Facts {
            body: &body,
            ..*self.facts
        };
        let mut frame = Evaluator {
            facts: &facts,
            profile: self.profile,
            locals: Default::default(),
            parameters: Default::default(),
        };
        for (i, id) in args.iter().enumerate() {
            let arg = self.facts.body.node(id).ok()?;
            let parameter = frame.parameter(i, arg)?;
            frame.parameters.insert(parameter, self.value(arg, depth)?);
        }
        let result = frame.returned(roles)?;
        frame.value(result, depth)
    }

    fn direct_target(&self, call: &Node, name: &Node, roles: &LeafCalls) -> Option<&'a Function> {
        let reference = self.facts.reference(call)?;
        let function = self.facts.tables.static_callee(reference)?;
        let named = self.facts.reference(name)?;
        let (kind, definition) = self.facts.resolved(name)?;
        let ty = self.facts.ty(name)?;
        if !unmodified(call)
            || !unmodified(name)
            || name.kind != NodeKind::Identifier
            || !name.children.is_empty()
            || self.facts.adjusted_of(name)
            || named.dispatch.is_some()
            || !direct(named)
            || !direct(reference)
            || kind != TargetKind::Definition
            || definition.id != function.definition
            || definition.scope != Scope::Unit
            || ty.kind != TypeKind::Function
            || ty.definition.as_ref()? != &definition.id
            || call.ty.as_ref()? != &function.signature.result
        {
            return None;
        }
        let declared = definition.callable.as_ref()?;
        (ty.result.as_ref()? == &declared.result
            && ty.parameters.as_ref()? == &declared.parameters
            && signature_matches(function, declared, roles))
        .then_some(function)
    }

    fn parameter(&self, i: usize, arg: &Node) -> Option<String> {
        let parameter = self.facts.body.function.signature.parameters.get(i)?;
        let symbol = self.facts.body.symbol(&parameter.symbol).ok()?;
        if parameter.position != i
            || parameter.bindings.as_deref()? != std::slice::from_ref(&parameter.symbol)
            || self.parameters.contains_key(&parameter.symbol)
            || symbol.kind != "parameter"
            || symbol.node.is_some()
            || symbol.mutable
            || symbol.ty != arg.ty
            || arg.ty.as_ref()? != &parameter.ty
        {
            return None;
        }
        Some(parameter.symbol.clone())
    }

    fn returned(&self, roles: &LeafCalls) -> Option<&'a Node> {
        let root = self.facts.body.root().ok()?;
        let function = self.facts.body.function;
        let result = &function.signature.result;
        if root.kind != NodeKind::Block || !unmodified(root) {
            return None;
        }
        if root.ty.as_ref()? == result {
            return self.single_path(root, None).then_some(root);
        }

        // A single explicit return makes the surrounding block divergent.
        let [coercion] = root.adjustments.as_deref()? else {
            return None;
        };
        if coercion.kind != roles.bottom_coercion
            || coercion.mode.is_some()
            || coercion.target.as_ref()? != result
            || self.facts.ty(root)?.kind != TypeKind::Bottom
        {
            return None;
        }
        let statement = self.inner(root, NodeKind::Block)?;
        let transfer = self.inner(statement, NodeKind::ExpressionStatement)?;
        let expression = self.inner(transfer, NodeKind::Return)?;
        (statement.ty.is_none()
            && !self.facts.adjusted_of(statement)
            && !self.facts.adjusted_of(transfer)
            && transfer.ty == root.ty
            && expression.ty.as_ref()? == result
            && self.single_path(expression, Some(transfer)))
        .then_some(expression)
    }

    fn single_path(&self, expression: &'a Node, transfer: Option<&'a Node>) -> bool {
        let function = self.facts.body.function;
        let mut operands = OperandOrder::default();
        if !self.operand_order(expression, &mut operands, 32) {
            return false;
        }
        let mut order = operands.order;
        if let Some(jump) = transfer {
            order.push(&jump.id);
        }
        let wrappers = if transfer.is_some() { 2 } else { 0 };
        order.len() + wrappers == function.nodes.len()
            && returns_normally(function, &order, transfer.is_some())
    }

    fn operand_order(&self, node: &'a Node, operands: &mut OperandOrder<'a>, depth: usize) -> bool {
        if depth == 0 || !operands.seen.insert(&node.id) {
            return false;
        }
        match (node.kind, node.children.len()) {
            (NodeKind::Literal | NodeKind::Identifier, 0)
            | (NodeKind::Block | NodeKind::Cast, 1)
            | (NodeKind::Operator, 1 | 2) => {}
            _ => return false,
        }
        for id in &node.children {
            let Ok(child) = self.facts.body.node(id) else {
                return false;
            };
            if !self.operand_order(child, operands, depth - 1) {
                return false;
            }
        }
        operands.order.push(&node.id);
        true
    }

    fn inner(&self, node: &Node, kind: NodeKind) -> Option<&'a Node> {
        let [only] = node.children.as_slice() else {
            return None;
        };
        if node.kind != kind || !unmodified(node) || self.facts.reference(node).is_some() {
            return None;
        }
        self.facts.body.node(only).ok()
    }
}

fn direct(reference: &Ref) -> bool {
    reference.status == RefStatus::Resolved
        && reference.selected.is_none()
        && reference.selected_arguments.is_none()
        && reference.instance_arguments.is_none()
        && reference.calls_back.is_none()
        && reference.drives.is_none()
        && reference.arguments.is_none()
        && reference.closure.is_none()
        && reference.via.is_none()
        && reference.instance.is_none()
        && reference.signature.is_none()
}

fn unmodified(node: &Node) -> bool {
    node.modifiers.is_empty()
        && !node.synthetic
        && node.label.is_none()
        && node.definition.is_none()
        && node.value.is_none()
}

fn signature_matches(function: &Function, declared: &Callable, roles: &LeafCalls) -> bool {
    let sig = &function.signature;
    declared.generics == 0
        && declared.owner_type.is_none()
        && declared.receiver.is_none()
        && sig.generics.is_empty()
        && sig.constants.is_empty()
        && sig.lifetimes.is_empty()
        && sig.receiver.is_none()
        && sig.owner_type.is_none()
        && sig.modifiers == declared.modifiers
        && sig
            .modifiers
            .iter()
            .all(|tag| roles.modifiers.contains(tag))
        && sig.result == declared.result
        && sig
            .parameters
            .iter()
            .map(|p| &p.ty)
            .eq(&declared.parameters)
}

fn leaf_body(function: &Function) -> bool {
    function.nodes.len() <= 128
        && function.signature.parameters.len() <= 32
        && function.places.is_empty()
        && function.coverage.is_none()
        && function.accesses.iter().all(|a| a.mode == AccessMode::Read)
        && function
            .nodes
            .iter()
            .all(|n| n.kind != NodeKind::Call && n.captures.is_none())
}

fn returns_normally(function: &Function, order: &[&str], explicit: bool) -> bool {
    let cfg = &function.cfg;
    let [exit] = cfg.exits.as_slice() else {
        return false;
    };
    if exit.kind != "normal" || !cfg.closures.is_empty() || cfg.edges.len() != order.len() + 1 {
        return false;
    }
    let mut edges = BTreeMap::new();
    for edge in &cfg.edges {
        if edge.loop_role.is_some() || edges.insert(edge.source.as_str(), edge).is_some() {
            return false;
        }
    }
    let mut at = cfg.entry.as_str();
    for &target in order {
        if !edges
            .remove(at)
            .is_some_and(|edge| edge.kind == "normal" && edge.target == target)
        {
            return false;
        }
        at = target;
    }
    let kind = if explicit { "return" } else { "normal" };
    edges
        .get(at)
        .is_some_and(|edge| edge.kind == kind && edge.target == exit.id)
}

#[cfg(test)]
mod tests;
