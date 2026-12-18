//! Type, slot and member identity checks for flat, disjoint local storage.

use super::{AccessMode, Cursor, Evaluator, Kind, Node, NodeKind, Scalar, TypeKind};
use crate::cpg::bounds::scalars::expressions::projections::initializer_types;
use crate::cpg::model::Scope;

const MAX_PARTS: usize = 32;

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn product_types(&self, initial: &'a Node) -> Option<Vec<&'a String>> {
        let ty = self.facts.ty(initial)?;
        let length = initial.children.len();
        if !(1..=MAX_PARTS).contains(&length)
            || !ty.modifiers.is_empty()
            || !self.facts.tables.no_own_destructor(ty)
            || initial.member_index.is_some()
            || initial.member.is_some()
        {
            return None;
        }
        let roles = &self.profile.projections;
        match (initial.kind, ty.kind) {
            (NodeKind::Array, TypeKind::Sequence)
                if roles.contains("array_index")
                    && initial.members.is_none()
                    && ty.fixed == Some(true)
                    && ty.definition.is_none()
                    && usize::try_from(ty.length?).ok()? == length =>
            {
                Some(vec![ty.element.as_ref()?; length])
            }
            (NodeKind::Tuple, TypeKind::Tuple)
                if roles.contains("tuple_field")
                    && initial.members.is_none()
                    && ty.definition.is_none() =>
            {
                let items = ty.items.as_deref()?;
                (items.len() == length).then(|| items.iter().collect())
            }
            (NodeKind::RecordConstruction, TypeKind::Record) if roles.contains("record_field") => {
                self.disjoint_fields(initial)
            }
            _ => None,
        }
    }

    fn disjoint_fields(&self, initial: &'a Node) -> Option<Vec<&'a String>> {
        let ty = self.facts.ty(initial)?;
        let length = initial.children.len();
        let roles = self.profile.projected_writes.as_ref()?;
        let definition = self
            .facts
            .tables
            .definition(ty.definition.as_deref()?)
            .ok()?;
        let identity = definition.extensions.get(&roles.identity)?;
        let names = initial.members.as_deref()?;
        if names.len() != length
            || definition.scope != Scope::Unit
            || definition.standard
            || roles.disjoint_record.is_empty()
            || identity.get(&roles.declaration_kind)?.as_str()? != roles.disjoint_record
        {
            return None;
        }
        initializer_types(ty.fields.as_deref()?, names)
    }

    pub(super) fn projected_position(
        &self,
        node: &'a Node,
        initial: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<usize> {
        let base = self.facts.body.child(node, 0).ok()?;
        self.direct_base(base, initial)?;
        cursor.visit(base, Some(AccessMode::Read))?;
        let position = match (initial.kind, node.kind, node.children.as_slice()) {
            (NodeKind::Array, NodeKind::IndexAccess, [_, index])
                if node.member.is_none() && node.member_index.is_none() =>
            {
                let index = self.facts.body.node(index).ok()?;
                let Kind::Int(ty) = self.kind(index)? else {
                    return None;
                };
                if ty.signed {
                    return None;
                }
                let Scalar::Int(n) = self.operand(index, cursor, depth)? else {
                    return None;
                };
                usize::try_from(n).ok()?
            }
            (NodeKind::Tuple, NodeKind::FieldAccess, [_]) => {
                let index = node.member_index?;
                if node.member.as_ref()? != &index.to_string() {
                    return None;
                }
                usize::try_from(index).ok()?
            }
            (NodeKind::RecordConstruction, NodeKind::FieldAccess, [_]) => {
                self.member_position(initial, node)?
            }
            _ => return None,
        };
        let original = self.facts.body.node(initial.children.get(position)?).ok()?;
        (node.ty == original.ty).then_some(position)
    }

    fn member_position(&self, initial: &Node, node: &Node) -> Option<usize> {
        let fields = self.facts.ty(initial)?.fields.as_deref()?;
        let index = usize::try_from(node.member_index?).ok()?;
        let field = fields.get(index)?;
        if node.member.as_ref()? != &field.name || node.ty.as_ref()? != &field.ty {
            return None;
        }
        initial
            .members
            .as_ref()?
            .iter()
            .position(|member| member == &field.name)
    }
}
