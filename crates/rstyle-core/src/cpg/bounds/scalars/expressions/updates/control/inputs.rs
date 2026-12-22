//! Accesses and places describe syntactic sites. Check each once, including
//! unreachable sites, before allowing any repeated execution.

use super::super::{AccessMode, RefStatus, direct_writes};
use super::{Evaluator, Kind, LIMIT, Node, NodeKind, Program, TypeKind};
use crate::cpg::model::{Function, Origin, Symbol};
use crate::cpg::tree::parents;
use std::collections::BTreeMap;

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn control_inputs(&self, root: &'a Node, plan: &mut Program<'a>) -> Option<&'a str> {
        let function = self.facts.body.function;
        let cfg = &function.cfg;
        let [exit] = cfg.exits.as_slice() else {
            return None;
        };
        let roles = self.profile.structured_control.as_ref()?;
        let guarded = self.guarded_control();
        if roles.bottom_coercion.is_empty()
            || roles.while_lowering.is_empty()
            || root.kind != NodeKind::Block
            || root.ty.as_ref()? != &function.signature.result
            || !matches!(self.kind(root)?, Kind::Int(_) | Kind::Bool)
            || !bounded(function)
            || !function
                .signature
                .modifiers
                .iter()
                .all(|m| roles.modifiers.contains(m))
            || exit.kind != "normal"
            || exit.id == cfg.entry
            || !self.locals.is_empty()
            || !self.parameters.is_empty()
            || !(guarded || function.nodes.iter().any(structured))
        {
            return None;
        }
        let tuple = self.tuple_return(root, &exit.id);
        plan.retry = self.retry_inputs();
        for node in &function.nodes {
            let alias = tuple.is_some_and(|flow| flow.alias.id == node.id)
                || plan.retry.is_some_and(|retry| retry.sites[1].id == node.id);
            if node.id == cfg.entry || node.id == exit.id || !self.control_node(node, alias) {
                return None;
            }
        }
        if tuple.is_some() {
            plan.tuple_return = tuple;
        } else if guarded {
            self.guard_storage(function, plan)?;
        } else {
            self.control_storage(function)?;
        }
        Some(&exit.id)
    }

    fn control_node(&self, node: &Node, alias: bool) -> bool {
        let label = node.label.as_ref().is_none_or(|name| {
            !name.is_empty()
                && matches!(
                    node.kind,
                    NodeKind::Block
                        | NodeKind::Loop
                        | NodeKind::While
                        | NodeKind::Break
                        | NodeKind::Continue
                )
        });
        label
            && node.definition.is_none()
            && node.modifiers.is_empty()
            && node.captures.is_none()
            && node.extension.is_none()
            && node.reason.is_none()
            && (node.synthetic || node.provenance.origin == Origin::Source)
            && (node.kind == NodeKind::Literal || node.value.is_none())
            && (node.kind == NodeKind::PatternBinding || node.binding_mode.is_none())
            && (node.operator.is_none()
                || matches!(node.kind, NodeKind::CompoundAssignment | NodeKind::Operator))
            && (node.kind == NodeKind::Identifier
                || alias
                || self.facts.reference(node).is_none()
                || (self.guards_enabled()
                    && matches!(node.kind, NodeKind::Call | NodeKind::PatternConstructor)))
            && (!self.facts.adjusted_of(node) || self.control_adjustment(node) == Some(true))
    }

    pub(super) fn control_adjustment(&self, node: &Node) -> Option<bool> {
        let [step] = node.adjustments.as_deref()? else {
            return None;
        };
        let roles = self.profile.structured_control.as_ref()?;
        if self.facts.ty(node)?.kind != TypeKind::Bottom
            || step.kind != roles.bottom_coercion
            || step.mode.is_some()
        {
            return None;
        }
        let target = step.target.as_deref()?;
        Some(match node.kind {
            NodeKind::Return => roles.conditional_bindings && target == node.ty.as_deref()?,
            NodeKind::Break | NodeKind::Block | NodeKind::Loop => {
                self.facts.type_of(target)?.kind == TypeKind::Unit
            }
            _ => false,
        })
    }

    fn control_storage(&self, function: &'a Function) -> Option<()> {
        let symbol = match function.symbols.as_slice() {
            [] => {
                return (function.places.is_empty()
                    && function.refs.is_empty()
                    && function.accesses.is_empty()
                    && !function.nodes.iter().any(|n| {
                        matches!(n.kind, NodeKind::Identifier | NodeKind::PatternBinding)
                    }))
                .then_some(());
            }
            [s] if self.profile.local_bindings
                && self.profile.mutable_locals
                && s.kind == "local"
                && s.mutable =>
            {
                s
            }
            _ => return None,
        };
        self.symbol_sites(function, symbol)
    }

    pub(in crate::cpg::bounds::scalars::expressions::updates) fn symbol_sites(
        &self,
        function: &'a Function,
        symbol: &Symbol,
    ) -> Option<()> {
        let mut writes = direct_writes(function, symbol)?;
        let mut accesses = BTreeMap::new();
        for access in &function.accesses {
            if access.symbol != symbol.id
                || accesses.insert(access.node.as_str(), access.mode).is_some()
            {
                return None;
            }
        }
        let parents = parents(function);
        let mut references = 0;
        let binding = self.facts.body.node(symbol.node.as_deref()?).ok()?;
        if binding.kind != NodeKind::PatternBinding {
            return None;
        }
        for node in &function.nodes {
            let site = node.id.as_str();
            let mode = match node.kind {
                NodeKind::PatternBinding if node.id == binding.id => AccessMode::Write,
                NodeKind::PatternBinding => return None,
                NodeKind::Identifier => {
                    references += 1;
                    let mode = self.identifier_access(node, parents.get(site)?, symbol)?;
                    if mode != AccessMode::Read && !writes.remove(site) {
                        return None;
                    }
                    mode
                }
                _ => continue,
            };
            if accesses.remove(site)? != mode {
                return None;
            }
        }
        (references == function.refs.len() && accesses.is_empty() && writes.is_empty())
            .then_some(())
    }

    pub(super) fn identifier_access(
        &self,
        node: &Node,
        parent: &Node,
        symbol: &Symbol,
    ) -> Option<AccessMode> {
        if self.facts.local(node)? != symbol.id {
            return None;
        }
        self.plain_reference(node, symbol)?;
        let left = parent.children.first()? == &node.id;
        Some(match parent.kind {
            NodeKind::Assignment if left => AccessMode::Write,
            NodeKind::CompoundAssignment if left => AccessMode::ReadWrite,
            _ => AccessMode::Read,
        })
    }

    pub(in crate::cpg::bounds::scalars::expressions::updates) fn plain_reference(
        &self,
        node: &Node,
        symbol: &Symbol,
    ) -> Option<()> {
        if node.ty != symbol.ty || !node.children.is_empty() {
            return None;
        }
        self.direct_link(node)
    }

    pub(in super::super) fn direct_link(&self, node: &Node) -> Option<()> {
        let reference = self.facts.reference(node)?;
        if reference.status != RefStatus::Resolved
            || reference.dispatch.is_some()
            || reference.selected.is_some()
            || reference.via.is_some()
            || reference.instance.is_some()
            || reference.closure.is_some()
            || reference.selected_arguments.is_some()
            || reference.target.as_ref()?.operation.is_some()
            || reference.signature.is_some()
            || reference.arguments.is_some()
            || reference.instance_arguments.is_some()
            || reference.calls_back.is_some()
            || reference.bounds.is_some()
            || reference.item.is_some()
            || reference.drives.is_some()
            || reference.reason.is_some()
        {
            return None;
        }
        Some(())
    }

    /// Only the declared synthetic false-arm scaffold can follow the two
    /// runtime children. No call, cleanup or assignment can be hidden here.
    pub(super) fn while_suffix(&self, id: &str) -> Option<usize> {
        use NodeKind::{Block, Break, ExpressionStatement, If};
        let wrappers = [Block, If, Block, ExpressionStatement];
        let mut next = id;
        for kind in wrappers {
            let at = self.while_part(next, kind)?;
            let valid = if kind == ExpressionStatement {
                at.ty.is_none()
            } else {
                matches!(self.facts.ty(at)?.kind, TypeKind::Unit | TypeKind::Bottom)
            };
            if !valid {
                return None;
            }
            let [child] = at.children.as_slice() else {
                return None;
            };
            next = child;
        }
        let stop = self.while_part(next, Break)?;
        (self.facts.ty(stop)?.kind == TypeKind::Bottom && stop.children.is_empty())
            .then_some(wrappers.len() + 1)
    }

    fn while_part(&self, id: &str, kind: NodeKind) -> Option<&'a Node> {
        let roles = self.profile.structured_control.as_ref()?;
        let node = self.facts.body.node(id).ok()?;
        (node.synthetic
            && node.kind == kind
            && node.label.is_none()
            && node.provenance.origin == Origin::Desugaring
            && node.provenance.construct.as_ref()? == &roles.while_lowering)
            .then_some(node)
    }
}

fn bounded(function: &Function) -> bool {
    function.nodes.len() <= LIMIT
        && function.accesses.len() <= LIMIT
        && function.places.len() <= LIMIT
        && function.refs.len() <= LIMIT
        && function.cfg.edges.len() <= 2 * LIMIT + 1
        && function.cfg.closures.is_empty()
        && function.signature.parameters.is_empty()
        && function.signature.receiver.is_none()
        && function.signature.generics.is_empty()
        && function.signature.constants.is_empty()
}

fn structured(node: &Node) -> bool {
    matches!(node.kind, NodeKind::Loop | NodeKind::While)
        || (node.kind == NodeKind::Block && node.label.is_some())
}
