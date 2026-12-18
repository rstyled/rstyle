//! A successful declaration has one immutable payload. On failure the
//! adjacent bottom-typed block must return directly to the function exit.

use super::super::TypeKind;
use super::{Action, Edge, Evaluator, Node, NodeKind, Program};

impl<'a> Evaluator<'_, '_, 'a> {
    pub(in super::super) fn conditional_binding(&self, node: &Node) -> bool {
        node.kind == NodeKind::LocalDeclaration
            && node.children.len() == 3
            && self
                .profile
                .structured_control
                .as_ref()
                .is_some_and(|c| c.conditional_bindings)
    }

    pub(in super::super) fn return_adjustment(&self, node: &Node) -> Option<bool> {
        let [step] = node.adjustments.as_deref()? else {
            return None;
        };
        let roles = self.profile.structured_control.as_ref()?;
        Some(
            roles.conditional_bindings
                && node.kind == NodeKind::Return
                && self.facts.ty(node)?.kind == TypeKind::Bottom
                && step.kind == roles.bottom_coercion
                && step.mode.is_none()
                && step.target.as_ref()? == node.ty.as_ref()?,
        )
    }

    pub(in super::super) fn branch_declaration(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let [symbol] = self.facts.body.function.symbols.as_slice() else {
            return None;
        };
        let pattern = self.facts.body.child(node, 0).ok()?;
        let fallback = self.facts.body.child(node, 2).ok()?;
        if !self.guards_enabled()
            || symbol.mutable
            || pattern.ty != node.ty
            || pattern.synthetic
            || next.kind != "normal"
            || next.role.is_some()
        {
            return None;
        }
        let target = self.fallback_return(fallback, plan, depth)?;
        let yes = Edge {
            kind: "true",
            ..next
        };
        let no = Edge {
            target,
            kind: "false",
            role: None,
        };
        self.guard_condition(node, (yes, no), plan, depth)
    }

    fn fallback_return(
        &self,
        block: &'a Node,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let function = self.facts.body.function;
        let [exit] = function.cfg.exits.as_slice() else {
            return None;
        };
        let jump = self.facts.body.child(block, 0).ok()?;
        let value = self.facts.body.child(jump, 0).ok()?;
        if block.kind != NodeKind::Block
            || block.children.len() != 1
            || jump.children.len() != 1
            || block.synthetic
            || block.label.is_some()
            || self.facts.adjusted_of(block)
            || self.facts.ty(block)?.kind != TypeKind::Bottom
            || jump.synthetic
            || jump.kind != NodeKind::Return
            || jump.ty != block.ty
            || value.ty.as_ref()? != &function.signature.result
        {
            return None;
        }
        // The block has no reachable join after an unconditional return.
        plan.omitted += 1;
        let leave = Edge {
            target: &exit.id,
            kind: "return",
            role: None,
        };
        let target = plan.put(jump, Action::Join, leave)?;
        self.eager(
            value,
            (Action::Output(value), Edge::normal(target)),
            plan,
            depth.checked_sub(2)?,
        )
    }
}
