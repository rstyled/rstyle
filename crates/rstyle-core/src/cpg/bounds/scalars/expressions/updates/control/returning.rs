//! An irrefutable tuple alternative can return its binding immediately.
//! Check aliases and the exact transfer to the function exit. Both syntax
//! alternatives appear in the CFG, but only the first match binds the value.

use super::super::AccessMode;
use super::{Action, Edge, Evaluator, Node, NodeKind, Program, TypeKind};
use crate::cpg::model::TargetKind;

#[derive(Clone, Copy)]
pub(super) struct TupleReturn<'a> {
    pub(super) alias: &'a Node,
    condition: &'a Node,
    transfer: &'a Node,
    exit: &'a str,
}

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn tuple_return(&self, root: &'a Node, exit: &'a str) -> Option<TupleReturn<'a>> {
        let function = self.facts.body.function;
        if !self.profile.tuple_patterns
            || !self.profile.local_bindings
            || !self.profile.ordered_patterns
            || !self
                .profile
                .structured_control
                .as_ref()?
                .tuple_guard_returns
            || !function.places.is_empty()
            || function.refs.len() != 2
            || function.accesses.len() != 3
        {
            return None;
        }
        let (condition, transfer) = self.returning_loop(root)?;
        let pattern = self.facts.body.child(condition, 0).ok()?;
        let subject = self.facts.body.child(condition, 1).ok()?;
        let ty = self.facts.ty(subject)?;
        if condition.kind != NodeKind::PatternCondition
            || condition.children.len() != 2
            || subject.kind != NodeKind::Tuple
            || subject.children.len() != 2
            || ty.kind != TypeKind::Tuple
            || ty.definition.is_some()
            || !ty.modifiers.is_empty()
            || pattern.kind != NodeKind::PatternOr
            || pattern.children.len() != 2
        {
            return None;
        }
        for &part in &self.facts.body.children(subject).ok()? {
            if part.kind != NodeKind::Literal || !part.children.is_empty() {
                return None;
            }
        }
        let alias = self.shared_binding(pattern, transfer)?;
        Some(TupleReturn {
            alias,
            condition,
            transfer,
            exit,
        })
    }

    fn returning_loop(&self, root: &'a Node) -> Option<(&'a Node, &'a Node)> {
        let mut block = root;
        for _ in 0..super::LIMIT {
            if block.kind != NodeKind::Block || block.children.len() != 1 {
                break;
            }
            block = self.facts.body.child(block, 0).ok()?;
        }
        let statement = self.facts.body.child(block, 0).ok()?;
        let tail = self.facts.body.child(block, 1).ok()?;
        let owner = self.facts.body.child(statement, 0).ok()?;
        let condition = self.facts.body.child(owner, 0).ok()?;
        let body = self.facts.body.child(owner, 1).ok()?;
        let wrapper = self.facts.body.child(body, 0).ok()?;
        let transfer = self.facts.body.child(wrapper, 0).ok()?;
        if block.kind != NodeKind::Block
            || block.children.len() != 2
            || tail.kind != NodeKind::Literal
            || statement.kind != NodeKind::ExpressionStatement
            || owner.kind != NodeKind::While
            || owner.label.is_some()
            || body.kind != NodeKind::Block
            || body.children.len() != 1
            || body.label.is_some()
            || self.bottom_to_unit(body) != Some(true)
            || wrapper.kind != NodeKind::ExpressionStatement
            || transfer.kind != NodeKind::Return
            || transfer.children.len() != 1
            || self.facts.ty(transfer)?.kind != TypeKind::Bottom
        {
            return None;
        }
        Some((condition, transfer))
    }

    fn shared_binding(&self, pattern: &'a Node, transfer: &Node) -> Option<&'a Node> {
        let [symbol] = self.facts.body.function.symbols.as_slice() else {
            return None;
        };
        let first = self.facts.body.child(pattern, 0).ok()?;
        let second = self.facts.body.child(pattern, 1).ok()?;
        let primary = self.tuple_site(first)?;
        let alias = self.tuple_site(second)?;
        let read = self.facts.body.child(transfer, 0).ok()?;
        let reference = self.facts.reference(alias)?;
        self.plain_reference(alias, symbol)?;
        if symbol.kind != "local"
            || symbol.mutable
            || symbol.node.as_ref()? != &primary.id
            || reference.target.as_ref()?.kind != TargetKind::Symbol
            || reference.target.as_ref()?.id.as_ref()? != &symbol.id
            || read.ty.as_ref()? != &self.facts.body.function.signature.result
            || self.identifier_access(read, transfer, symbol)? != AccessMode::Read
        {
            return None;
        }
        Some(alias)
    }

    fn tuple_site(&self, alternative: &'a Node) -> Option<&'a Node> {
        if alternative.kind != NodeKind::PatternTuple || alternative.children.len() != 2 {
            return None;
        }
        let first = self.facts.body.child(alternative, 0).ok()?;
        let second = self.facts.body.child(alternative, 1).ok()?;
        match (first.kind, second.kind) {
            (NodeKind::PatternBinding, NodeKind::PatternWildcard) => Some(first),
            (NodeKind::PatternWildcard, NodeKind::PatternBinding) => Some(second),
            _ => None,
        }
    }

    pub(super) fn tuple_test(
        &self,
        guard: &'a Node,
        (yes, no): (Edge<'a>, Edge<'a>),
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let info = plan.tuple_return?;
        if guard.id != info.condition.id {
            return None;
        }
        let pattern = self.facts.body.child(guard, 0).ok()?;
        let subject = self.facts.body.child(guard, 1).ok()?;
        let target = self.tuple_steps(pattern, Edge::normal(yes.target), plan, depth)?;
        let action = Action::Tuple(pattern, subject, Edge { target, ..yes });
        let test = plan.put(guard, action, no)?;
        self.tuple_steps(subject, Edge::normal(test), plan, depth)
    }

    pub(super) fn tuple_steps(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let depth = depth.checked_sub(1)?;
        if node.synthetic {
            return None;
        }
        let mut target = plan.put(node, Action::Join, next)?;
        for id in node.children.iter().rev() {
            let part = self.facts.body.node(id).ok()?;
            target = self.tuple_steps(part, Edge::normal(target), plan, depth)?;
        }
        Some(target)
    }

    pub(super) fn return_binding(
        &self,
        node: &'a Node,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let info = plan.tuple_return?;
        if node.id != info.transfer.id {
            return None;
        }
        let value = self.facts.body.child(node, 0).ok()?;
        let exit = Edge {
            target: info.exit,
            kind: "return",
            role: Some("loop_exit"),
        };
        let jump = plan.put(node, Action::Join, exit)?;
        self.eager(
            value,
            (Action::Output(value), Edge::normal(jump)),
            plan,
            depth,
        )
    }
}
