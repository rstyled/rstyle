//! Nodes of a language's own registered extensions, lowered by the role library contract data
//! gives each one, so core needs no table of any language's syntax.

use super::super::model::{
    AccessMode, Dispatch, Node, NodeKind, Ref, RefStatus, Spread, TargetKind,
};
use super::super::tree::{Argument, passes_alone, spread_of};
use super::Collector;
use super::frame::is_pattern;
use crate::runtime_bounds::contracts::{Contracts, Extension, Implicit};
use crate::runtime_bounds::{Action, Callee, Flow, Value};
use std::collections::BTreeSet;

type Lowered = Result<u32, String>;

impl<'a> Collector<'_, '_, 'a> {
    // rstyle-allow(mutation_per_target): the collector accumulates the program in self by design
    /// The node's children once, in the order the profile writes them, with each pattern among
    /// them a binding it writes; then, when its role says so, the operation it runs with no callee
    /// the document names, as an unresolved call. `None` is an extension without a role.
    pub(super) fn extension(&mut self, node: &'a Node, next: u32) -> Result<Option<u32>, String> {
        let Some(role) = node
            .extension
            .as_deref()
            .and_then(|name| Contracts::embedded().extension(name))
        else {
            return Ok(None);
        };
        if let Some(control) = role.control {
            return self.control(node, (role, control), next);
        }
        if role
            .lazy
            .as_ref()
            .is_some_and(|lazy| node.modifiers.contains(lazy))
            && !self.consumed_where_made(node, role)?
        {
            let reason = "A lazy value not consumed by the call it's an argument of is unmodeled";
            return Ok(Some(self.unsupported(node, next, reason)));
        }
        let operates = match role.implicit {
            Implicit::Never => false,
            Implicit::Always => true,
            Implicit::WithoutMember => node.member.is_none(),
        };
        let mut entry = match operates {
            true => self.implicit_call(node, next),
            false => next,
        };
        for child in self.facts.body.children(node)?.into_iter().rev() {
            entry = match is_pattern(child.kind) {
                true => self.pattern_writes(child, entry)?,
                false => self.expr(child, entry)?,
            };
        }
        Ok(Some(entry))
    }

    /// Whether the call a lazy node is an argument of runs all of it before returning, seeing what
    /// it would where it's written. CPython unpacks a spread where it's written when another
    /// argument passes values by position too. Otherwise the call runs the node once its other
    /// arguments are evaluated, as a spread passing the only such values or the first positional
    /// argument of an operation `consumed_by` names, so only when none of those writes a binding
    /// the node's code holds. A call that could keep it, by a keyword, a later argument or a callee
    /// of the workspace's own, doesn't drain it.
    fn consumed_where_made(&self, node: &'a Node, role: &Extension) -> Result<bool, String> {
        let Some((call, written)) = self.argument_of(node) else {
            return Ok(false);
        };
        let Some(reference) = self.facts.reference(call) else {
            return Ok(false);
        };
        let arguments = self.facts.body.arguments(call)?;
        let Some(at) = arguments
            .iter()
            .position(|argument| argument.node.id == written.id)
        else {
            return Ok(false);
        };
        let unpacked = spread_of(reference, at) == Some(Spread::Sequence);
        let alone = passes_alone(reference, &arguments, at);
        if unpacked && !alone {
            return Ok(true);
        }
        let made = self.makes_its_receiver(call, reference);
        let handed =
            written.id == node.id && self.drains(reference, &arguments[at], (role, alone, made));
        Ok((unpacked || handed) && !self.written_beside(node, &arguments, at)?)
    }

    /// Whether a call makes the receiver of what it runs itself, as a class's call binds the
    /// `self` or `cls` of its `__init__` or `__new__`, so what it's handed first binds the
    /// parameter after that.
    fn makes_its_receiver(&self, call: &'a Node, reference: &Ref) -> bool {
        let method = matches!(
            reference.dispatch,
            Some(Dispatch::Method | Dispatch::Dynamic)
        );
        let callee = (!method).then(|| self.facts.body.child(call, 0).ok());
        callee
            .flatten()
            .is_some_and(|callee| self.facts.type_call(call, callee).is_some())
    }

    /// The call a lazy node is written as an argument of, and that argument: the node, or what
    /// holds it, as a spread or a keyword does.
    fn argument_of(&self, node: &'a Node) -> Option<(&'a Node, &'a Node)> {
        let parent = |child: &Node| {
            let nodes = &self.facts.body.function.nodes;
            nodes
                .iter()
                .find(|candidate| candidate.children.contains(&child.id))
        };
        let holder = parent(node)?;
        let (call, written) = match holder.kind {
            NodeKind::Extension => (parent(holder)?, holder),
            _ => (holder, node),
        };
        (call.kind == NodeKind::Call).then_some((call, written))
    }

    /// Whether the operation a call runs drains the lazy node it's handed as `argument`: its first
    /// positional one, after any receiver the call `made`, to an operation `consumed_by` names,
    /// unless `compared_by` names it too and the call passes other values by position, which it
    /// compares the node with instead, and can return it unrun.
    fn drains(
        &self,
        reference: &Ref,
        argument: &Argument<'_>,
        (role, alone, made): (&Extension, bool, bool),
    ) -> bool {
        let first = argument.position == Some(usize::from(made)) && argument.parameter.is_none();
        let operation = (reference.status == RefStatus::Resolved)
            .then(|| self.facts.declared(reference))
            .flatten()
            .and_then(|definition| definition.operation.as_deref());
        let names = |operations: &[String]| {
            operation.is_some_and(|operation| operations.iter().any(|it| it == operation))
        };
        first && names(&role.consumed_by) && (alone || !names(&role.compared_by))
    }

    /// Whether an argument of a call besides the one at `at` writes a binding the code of the lazy
    /// `node` reads or writes. The call can evaluate it once the node is made and before running
    /// it, as it does each written after it and, for a spread, each keyword.
    fn written_beside(
        &self,
        node: &'a Node,
        arguments: &[Argument<'a>],
        at: usize,
    ) -> Result<bool, String> {
        let accesses = &self.facts.body.function.accesses;
        let code = self.subtree(node)?;
        let held: BTreeSet<&str> = accesses
            .iter()
            .filter(|access| code.contains(access.node.as_str()))
            .map(|access| access.symbol.as_str())
            .collect();
        let others = arguments
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != at);
        let mut beside = BTreeSet::new();
        for (_, argument) in others {
            beside.extend(self.subtree(argument.node)?);
        }
        Ok(accesses.iter().any(|access| {
            access.mode != AccessMode::Read
                && held.contains(access.symbol.as_str())
                && beside.contains(access.node.as_str())
        }))
    }

    // rstyle-allow(mutation_per_target): the collector accumulates the program in self by design
    pub(super) fn implicit_call(&mut self, node: &'a Node, next: u32) -> u32 {
        let action = Action::Call {
            callee: node.extension.clone().unwrap_or_default(),
            target: Callee::Unresolved,
            arguments: Vec::new(),
            may_modify: false,
            operation: None,
        };
        self.node(action, Flow::Goto(next), node)
    }

    /// What a pattern writes: each binding it holds, new or not, and the places it holds besides.
    pub(super) fn pattern_writes(&mut self, pattern: &'a Node, next: u32) -> Lowered {
        let mut entry = self.declaration_writes(pattern, next)?;
        let mut pending = vec![pattern];
        while let Some(part) = pending.pop() {
            if !is_pattern(part.kind) {
                continue;
            }
            pending.extend(self.facts.body.children(part)?);
            if part.kind == NodeKind::PatternBinding {
                entry = self.binding_write(part, entry);
            }
        }
        Ok(entry)
    }

    // rstyle-allow(mutation_per_target): the collector accumulates the program in self by design
    /// A binding pattern's write of what it binds: an unknown value for a counter.
    pub(super) fn binding_write(&mut self, binding: &'a Node, next: u32) -> u32 {
        let Some(symbol) = self.bound_symbol(binding) else {
            return next;
        };
        if let Some(&variable) = self.locals.get(symbol) {
            let action = Action::Assign {
                variable,
                value: Value::Unknown,
            };
            return self.node(action, Flow::Goto(next), binding);
        }
        let root = format!("{symbol}:");
        if self.extents.keys().any(|key| key.starts_with(&root)) {
            return self.unsupported(binding, next, "Declaration writes an extent source");
        }
        next
    }

    /// The symbol a binding declares, or the one it binds again in a language whose names
    /// belong to the whole function.
    fn bound_symbol(&self, binding: &'a Node) -> Option<&'a str> {
        self.declared(binding).or_else(|| {
            let target = self.facts.reference(binding)?.target.as_ref()?;
            (target.kind == TargetKind::Symbol)
                .then_some(target.id.as_deref())
                .flatten()
        })
    }
}
