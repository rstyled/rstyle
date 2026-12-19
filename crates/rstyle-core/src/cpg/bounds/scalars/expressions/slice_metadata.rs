//! Recover a count carried by a pointer. The result says nothing about the
//! alignment, readable size, or validity of the storage behind that pointer.

use super::{Evaluator, Integer, Kind, Node, NodeKind, Scalar, TypeKind};
use crate::cpg::model::{Origin, Type};
use crate::runtime_bounds::contracts::SliceMetadata;

#[cfg(test)]
mod tests;

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn metadata_length(&self, node: &Node, depth: usize) -> Option<Scalar> {
        let roles = self.profile.slice_metadata.as_ref()?;
        let (operation, outer) = self.unary_method(node)?;
        let count = self.facts.ty(node)?;
        let bits = self.facts.pointer_bits;
        if operation != roles.length
            || count.key.as_deref()? != roles.count_type
            || count.pointer_sized != Some(true)
            || count.bits? != u32::from(bits)
            || self.kind(node)? != Kind::Int(Integer::unsigned(bits))
        {
            return None;
        }

        let inner = self.metadata_input(outer, NodeKind::Cast, &roles.cast)?;
        let borrow = self.metadata_input(inner, NodeKind::Cast, &roles.cast)?;
        let destination = self.slice_element(outer, roles)?;
        let source = self.slice_element(inner, roles)?;
        let call = self.facts.reference(node)?;
        let arguments = call.instance_arguments.as_deref()?;
        if arguments != std::slice::from_ref(&destination.id)
            || call.arguments.is_some()
            || call.bounds.is_some()
            || call.item.is_some()
            || call.reason.is_some()
        {
            return None;
        }
        let fixed = self.metadata_input(borrow, NodeKind::Reference, &roles.borrow)?;
        self.unsized_borrow(borrow, fixed, inner)?;
        let length = self.repeated_count(fixed, source, roles, depth)?;
        Some(Scalar::Int(i128::from(length)))
    }

    fn slice_element(&self, cast: &Node, roles: &SliceMetadata) -> Option<&'a Type> {
        let id = pointer_target(self.facts.ty(cast)?)?;
        let view = self.facts.type_of(id)?;
        let element = self.facts.type_of(view.element.as_deref()?)?;
        let integer = self.facts.integer(Some(element))?;
        if view.kind != TypeKind::Sequence
            || view.key.as_deref()? != roles.slice_type
            || view.fixed.is_some()
            || view.length.is_some()
            || element.bits? != u32::from(integer.bits)
            || !self.profile.types.contains(element.key.as_ref()?)
        {
            return None;
        }
        Some(element)
    }

    /// Both intermediate adjustments must point back to the very same array.
    /// Only the final coercion may change its type to the unsized view.
    fn unsized_borrow(&self, borrow: &Node, fixed: &Node, cast: &Node) -> Option<()> {
        let [read, address, unsize] = borrow.adjustments.as_deref()? else {
            return None;
        };
        let reference = self.facts.ty(borrow)?;
        let pointer = self.facts.type_of(address.target.as_deref()?)?;
        let array = fixed.ty.as_deref()?;
        if reference.kind != TypeKind::Reference
            || reference.mode.as_deref()? != "shared"
            || reference.target.as_deref()? != array
            || read.kind != "auto_deref"
            || read.mode.is_some()
            || read.target.as_deref()? != array
            || address.kind != "auto_ref"
            || address.mode.as_deref()? != "raw"
            || pointer_target(pointer)? != array
            || unsize.kind != "unsize"
            || unsize.mode.is_some()
            || unsize.target.as_deref()? != cast.ty.as_deref()?
        {
            return None;
        }
        Some(())
    }

    fn repeated_count(
        &self,
        fixed: &Node,
        source: &Type,
        roles: &SliceMetadata,
        depth: usize,
    ) -> Option<u64> {
        let initial = self.metadata_input(fixed, NodeKind::Array, &roles.repeat)?;
        let sequence = self.facts.ty(fixed)?;
        if sequence.kind != TypeKind::Sequence
            || sequence.fixed != Some(true)
            || sequence.element.as_deref()? != source.id
            || initial.ty.as_deref()? != source.id
            || initial.kind != NodeKind::Literal
            || !initial.modifiers.is_empty()
            || !matches!(self.value(initial, depth)?, Scalar::Int(_))
        {
            return None;
        }
        sequence.length
    }

    fn metadata_input(&self, node: &Node, kind: NodeKind, role: &str) -> Option<&'a Node> {
        let [child] = node.children.as_slice() else {
            return None;
        };
        if node.kind != kind
            || node.original_kind != role
            || node.synthetic
            || node.provenance.origin != Origin::Source
            || node.label.is_some()
            || node.definition.is_some()
            || node.value.is_some()
            || !node.modifiers.is_empty()
            || self.facts.reference(node).is_some()
            || (kind != NodeKind::Reference && self.facts.adjusted_of(node))
        {
            return None;
        }
        self.facts.body.node(child).ok()
    }
}

fn pointer_target(ty: &Type) -> Option<&str> {
    if ty.kind != TypeKind::Pointer || ty.mode.as_deref()? != "raw" {
        return None;
    }
    ty.target.as_deref()
}
