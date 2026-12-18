//! Closed flat aggregates, initialized in source order and modified along one
//! verified path. The private slots correspond to initializer positions. A
//! named field must first resolve its declaration index and initializer name.

mod shapes;
#[cfg(test)]
mod tests;

use super::{
    AccessMode, BTreeSet, Cursor, Evaluator, Kind, LIMIT, Node, NodeKind, PlaceMode, RefStatus,
    Scalar, Symbol, TypeKind, fits,
};
use crate::cpg::model::{Origin, Place, Step};

struct Storage<'a> {
    initial: &'a Node,
    slots: Vec<Scalar>,
}

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn projected_result(
        &self,
        root: &'a Node,
        symbol: &Symbol,
        depth: usize,
    ) -> Option<Scalar> {
        let roles = self.profile.projected_writes.as_ref()?;
        let function = self.facts.body.function;
        self.closed_aggregate(root, &roles.modifiers)?;
        if function.refs.len() != function.places.len() + 1 {
            return None;
        }
        let mut cursor = Cursor::linear(function, symbol, || self.projected_places(symbol))?;
        let value = self.projected_block(root, &mut cursor, depth)?;
        (cursor.finished(function) && fits(&value, self.kind(root)?)).then_some(value)
    }

    pub(super) fn closed_aggregate(&self, root: &Node, modifiers: &BTreeSet<String>) -> Option<()> {
        let function = self.facts.body.function;
        let signature = &function.signature;
        if !signature.parameters.is_empty()
            || signature.receiver.is_some()
            || !signature.generics.is_empty()
            || !signature.constants.is_empty()
            || root.ty.as_ref()? != &signature.result
            || !signature.modifiers.iter().all(|m| modifiers.contains(m))
            || !self.parameters.is_empty()
            || function.cfg.edges.len() > LIMIT + 1
            || function.places.len() > LIMIT
            || function.accesses.len() > LIMIT
        {
            return None;
        }
        let inert = self.checked_sites()?;
        (function.cfg.edges.len() + inert == function.nodes.len() + 1).then_some(())
    }

    fn checked_sites(&self) -> Option<usize> {
        let function = self.facts.body.function;
        let mut edge_ids = BTreeSet::new();
        if !function
            .cfg
            .edges
            .iter()
            .all(|edge| edge_ids.insert(&edge.id))
        {
            return None;
        }
        let mut inert = 0;
        for node in &function.nodes {
            if node.provenance.origin != Origin::Source
                || node.extension.is_some()
                || node.captures.is_some()
                || node.reason.is_some()
                || (node.binding_mode.is_some() && node.kind != NodeKind::PatternBinding)
            {
                return None;
            }
            if node.kind == NodeKind::ItemDeclaration {
                if !self.inert_item(node) {
                    return None;
                }
                inert += 1;
            }
        }
        Some(inert)
    }

    fn projected_places(&self, symbol: &Symbol) -> Option<BTreeSet<&'a str>> {
        let mut sites = BTreeSet::new();
        let mut ids = BTreeSet::new();
        let function = self.facts.body.function;
        for place in &function.places {
            let target = self.facts.body.node(&place.node).ok()?;
            if place.root.symbol.as_ref()? != &symbol.id
                || place.root.definition.is_some()
                || place.mode != PlaceMode::Value
                || place.access != AccessMode::Write
                || place.escapes != Some(false)
                || place.region.is_some()
                || place.adjustments.as_ref().is_some_and(|a| !a.is_empty())
                || place.ty != target.ty
                || !same_projection(place, target)
                || !sites.insert(place.node.as_str())
                || !ids.insert(place.id.as_str())
            {
                return None;
            }
        }
        Some(sites)
    }

    fn projected_block(
        &self,
        block: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<Scalar> {
        let depth = depth.checked_sub(1)?;
        let children = self.facts.body.children(block).ok()?;
        let (&tail, statements) = children.split_last()?;
        if block.kind != NodeKind::Block || block.ty != tail.ty {
            return None;
        }
        let result = if statements.is_empty() {
            self.projected_block(tail, cursor, depth)?
        } else {
            self.projected_sequence(statements, tail, cursor, depth)?
        };
        cursor.visit(block, None)?;
        Some(result)
    }

    fn projected_sequence(
        &self,
        statements: &[&'a Node],
        tail: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<Scalar> {
        let start = statements
            .iter()
            .position(|part| part.kind != NodeKind::ItemDeclaration)?;
        let (&declaration, writes) = statements.get(start..)?.split_first()?;
        let mut storage = self.initialize_product(declaration, cursor, depth)?;
        for &statement in writes {
            self.store_part(statement, &mut storage, cursor, depth)?;
        }
        self.read_part(tail, &storage, cursor, depth)
    }

    fn read_part(
        &self,
        tail: &'a Node,
        storage: &Storage<'a>,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<Scalar> {
        let index = self.projected_position(tail, storage.initial, cursor, depth)?;
        cursor.visit(tail, None)?;
        storage.slots.get(index).cloned()
    }

    fn initialize_product(
        &self,
        node: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<Storage<'a>> {
        let (NodeKind::LocalDeclaration, [binding, initial]) =
            (node.kind, node.children.as_slice())
        else {
            return None;
        };
        let binding = self.facts.body.node(binding).ok()?;
        let initial = self.facts.body.node(initial).ok()?;
        let [symbol] = self.facts.body.function.symbols.as_slice() else {
            return None;
        };
        if binding.kind != NodeKind::PatternBinding
            || binding.binding_mode.as_deref()? != "value"
            || !binding.children.is_empty()
            || symbol.node.as_ref()? != &binding.id
            || symbol.ty != binding.ty
            || symbol.ty != node.ty
            || symbol.ty != initial.ty
        {
            return None;
        }
        let slots = self.initial_slots(initial, cursor, depth)?;
        cursor.visit(node, None)?;
        cursor.visit(binding, Some(AccessMode::Write))?;
        Some(Storage { initial, slots })
    }

    fn initial_slots(
        &self,
        initial: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<Vec<Scalar>> {
        let mut slots = Vec::new();
        let types = self.product_types(initial)?;
        for (id, ty) in initial.children.iter().zip(types) {
            let part = self.facts.body.node(id).ok()?;
            if part.ty.as_ref()? != ty || !matches!(self.kind(part)?, Kind::Int(_) | Kind::Bool) {
                return None;
            }
            slots.push(self.operand(part, cursor, depth)?);
        }
        cursor.visit(initial, None)?;
        Some(slots)
    }

    fn store_part(
        &self,
        statement: &'a Node,
        storage: &mut Storage<'a>,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<()> {
        let [child] = statement.children.as_slice() else {
            return None;
        };
        let update = self.facts.body.node(child).ok()?;
        let [left, right] = update.children.as_slice() else {
            return None;
        };
        let target = self.facts.body.node(left).ok()?;
        let rhs = self.facts.body.node(right).ok()?;
        if statement.kind != NodeKind::ExpressionStatement
            || statement.ty.is_some()
            || update.kind != NodeKind::Assignment
            || self.facts.ty(update)?.kind != TypeKind::Unit
            || rhs.ty != target.ty
        {
            return None;
        }
        let (index, value) = self.replacement((rhs, target), storage.initial, cursor, depth)?;
        // The containing object is both read and updated. Only the selected
        // component is the write place, so neighboring slots stay unchanged.
        cursor.write(target, AccessMode::ReadWrite, update)?;
        cursor.visit(statement, None)?;
        *storage.slots.get_mut(index)? = value;
        Some(())
    }

    fn replacement(
        &self,
        (rhs, target): (&'a Node, &'a Node),
        initial: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<(usize, Scalar)> {
        let value = self.operand(rhs, cursor, depth)?;
        let index = self.projected_position(target, initial, cursor, depth)?;
        Some((index, value))
    }

    fn direct_base(&self, base: &Node, initial: &Node) -> Option<()> {
        let [symbol] = self.facts.body.function.symbols.as_slice() else {
            return None;
        };
        let reference = self.facts.reference(base)?;
        (base.children.is_empty()
            && base.ty == initial.ty
            && self.facts.local(base)? == symbol.id
            && reference.status == RefStatus::Resolved
            && reference.dispatch.is_none()
            && reference.selected.is_none()
            && reference.via.is_none()
            && reference.instance.is_none()
            && reference.selected_arguments.is_none()
            && reference.closure.is_none()
            && reference.instance_arguments.is_none()
            && reference.target.as_ref()?.operation.is_none()
            && reference.signature.is_none()
            && reference.arguments.is_none()
            && reference.calls_back.is_none()
            && reference.drives.is_none()
            && reference.bounds.is_none()
            && reference.item.is_none()
            && reference.reason.is_none())
        .then_some(())
    }
}

/// A producer can omit the index ID from a place when its own access node
/// identifies the sole index operand. That operand still runs on the CFG.
fn same_projection(place: &Place, node: &Node) -> bool {
    match (node.kind, node.children.as_slice(), place.path.as_slice()) {
        (NodeKind::IndexAccess, [_, index], [Step::Index(step)]) => {
            step.index.as_ref().is_none_or(|id| id == index)
        }
        (NodeKind::FieldAccess, [_], [Step::Field(step)]) => {
            step.definition.is_none() && node.member.as_ref() == Some(&step.field)
        }
        _ => false,
    }
}
