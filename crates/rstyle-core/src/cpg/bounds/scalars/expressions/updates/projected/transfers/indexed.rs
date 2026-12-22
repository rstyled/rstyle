//! Positional assignment to fixed slots. Every index sees the writes already
//! committed by earlier components. A failed path abandons this private state.

use super::super::{Kind, Storage, Symbol, Walk};
use super::{AccessMode, BTreeSet, Evaluator, Frame, Node, NodeKind, Plan, Scalar};

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn sequence_writes(&self, frame: &Frame<'a>) -> Option<BTreeSet<&'a str>> {
        let array = self.product_slot()?;
        if !array.mutable
            || !self.profile.mutable_locals
            || !self.profile.projected_writes.as_ref()?.indexed_compound
        {
            return None;
        }
        let offset = match frame.declarations.as_slice() {
            [_] => None,
            [_, declaration] => Some(self.offset_symbol(declaration)?),
            _ => return None,
        };
        self.sequence_sites(frame, offset)?;
        self.projected_places(array, offset)
    }

    fn offset_symbol(&self, declaration: &Node) -> Option<&'a Symbol> {
        if declaration.kind != NodeKind::LocalDeclaration || declaration.children.len() != 2 {
            return None;
        }
        let scalar = self.mutable_slot()?;
        let binding = self.facts.body.node(scalar.node.as_deref()?).ok()?;
        matches!(self.kind(binding)?, Kind::Int(ty) if !ty.signed).then_some(scalar)
    }

    fn sequence_sites(&self, frame: &Frame<'a>, offset: Option<&Symbol>) -> Option<()> {
        let function = self.facts.body.function;
        let source = || function.nodes.iter().filter(|n| !n.synthetic);
        if source()
            .filter(|n| n.kind == NodeKind::LocalDeclaration)
            .count()
            != frame.declarations.len()
        {
            return None;
        }
        for node in source().filter(|n| n.kind == NodeKind::IndexAccess) {
            let index = self.facts.body.child(node, 1).ok()?;
            if !matches!(self.kind(node)?, Kind::Int(_))
                || !matches!(self.kind(index)?, Kind::Int(ty) if !ty.signed)
                || offset.is_some_and(|s| index.ty != s.ty)
            {
                return None;
            }
        }
        Some(())
    }

    pub(super) fn sequence_transfers(
        &self,
        frame: &Frame<'a>,
        plan: &Plan<'a>,
        walk: &mut Walk<'_, 'a>,
    ) -> Option<Scalar> {
        let mut scope = self.clone();
        let storage = scope.written_sequence(frame, plan, walk)?;
        plan.finish(frame, walk.cursor)?;
        scope.read_part(frame.tail, &storage, walk)
    }

    fn written_sequence(
        &mut self,
        frame: &Frame<'a>,
        plan: &Plan<'a>,
        walk: &mut Walk<'_, 'a>,
    ) -> Option<Storage<'a>> {
        let storage = self.initialize_product(
            frame.declarations.first().copied()?,
            walk.cursor,
            walk.depth,
        )?;
        if storage.initial.kind != NodeKind::Array {
            return None;
        }
        if let Some(&offset) = frame.declarations.get(1) {
            self.initialize_local(offset, walk.cursor, walk.depth)?;
        }
        self.assign_slots(plan, storage, walk)
    }

    fn assign_slots(
        &mut self,
        plan: &Plan<'a>,
        mut storage: Storage<'a>,
        walk: &mut Walk<'_, 'a>,
    ) -> Option<Storage<'a>> {
        let snapshot = self.initial_slots(plan.right, walk.cursor, walk.depth)?;
        for &(target, slot) in &plan.steps {
            let Some(slot) = slot else {
                walk.cursor.visit(target, None)?;
                continue;
            };
            let index = self.destination_index(target, &storage, walk)?;
            *storage.slots.get_mut(index)? = snapshot.get(slot)?.clone();
        }
        Some(storage)
    }

    fn destination_index(
        &mut self,
        target: &'a Node,
        storage: &Storage<'a>,
        walk: &mut Walk<'_, 'a>,
    ) -> Option<usize> {
        let index = self.transfer_index(target, storage, walk)?;
        if !walk.cursor.writes.remove(target.id.as_str()) {
            return None;
        }
        walk.cursor.visit(target, Some(AccessMode::ReadWrite))?;
        Some(index)
    }

    fn transfer_index(
        &mut self,
        node: &'a Node,
        storage: &Storage<'a>,
        walk: &mut Walk<'_, 'a>,
    ) -> Option<usize> {
        let (NodeKind::IndexAccess, [base, index]) = (node.kind, node.children.as_slice()) else {
            return None;
        };
        let base = self.facts.body.node(base).ok()?;
        self.direct_base(base, storage.initial)?;
        walk.cursor.visit(base, Some(AccessMode::Read))?;
        let index = self.facts.body.node(index).ok()?;
        let value = match index.kind {
            NodeKind::IndexAccess => self.read_part(index, storage, walk)?,
            NodeKind::Block | NodeKind::Identifier | NodeKind::Literal => {
                self.run_tail(index, walk.cursor, walk.depth)?
            }
            _ => return None,
        };
        self.transfer_position(node, storage, value)
    }

    fn transfer_position(
        &self,
        node: &Node,
        storage: &Storage<'a>,
        value: Scalar,
    ) -> Option<usize> {
        let Scalar::Int(n) = value else {
            return None;
        };
        let position = usize::try_from(n).ok()?;
        let part = self
            .facts
            .body
            .node(storage.initial.children.get(position)?)
            .ok()?;
        (node.ty == part.ty).then_some(position)
    }
}
