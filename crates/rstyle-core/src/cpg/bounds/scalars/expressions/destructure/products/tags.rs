//! Disjoint tuple alternatives. Skipping a pattern needs a different declared
//! variant of the same sum, not merely a different constructor reference.

use super::{DefinitionKind, Evaluator, Node, NodeKind, Payload, TargetKind, TypeKind};
use crate::cpg::model::{Type, TypeField, Variant};

fn single_field(fields: &[TypeField]) -> Option<&TypeField> {
    let [field] = fields else {
        return None;
    };
    Some(field)
}

impl Evaluator<'_, '_, '_> {
    pub(super) fn payload_tags(&self, ty: &Type) -> Option<()> {
        let tags = self.profile.tagged_payloads.as_ref()?;
        let roles = self.profile.field_patterns.as_ref()?;
        let owner = self
            .facts
            .tables
            .definition(ty.definition.as_deref()?)
            .ok()?;
        let identity = owner.extensions.get(&roles.identity)?;
        if ty.kind != TypeKind::Sum
            || owner.kind != DefinitionKind::Type
            || identity.get(&roles.kind)?.as_str()? != tags.nominal
        {
            return None;
        }
        let [a, b] = ty.variants.as_deref()? else {
            return None;
        };
        let left = self.payload_tag(owner, a)?;
        let right = self.payload_tag(owner, b)?;
        if left == right || a.definition == b.definition {
            return None;
        }
        match ty.modifiers.as_slice() {
            [] => Some(()),
            [key] => {
                let width = *tags.unsigned.get(key)?;
                let limit = 1_u64.checked_shl(u32::from(width))?;
                (width > 0 && left < limit && right < limit).then_some(())
            }
            _ => None,
        }
    }

    fn payload_tag(&self, owner: &super::Definition, variant: &Variant) -> Option<u64> {
        let field = single_field(variant.fields.as_deref()?)?;
        let id = variant.definition.as_deref()?;
        let member = self.facts.tables.definition(id).ok()?;
        self.sum_member(owner, member)?;
        if member.kind != DefinitionKind::Variant
            || variant.shape.as_deref()? != "tuple"
            || field.name.is_empty()
            || field.embedded
        {
            return None;
        }
        self.facts.type_of(&field.ty)?;
        u64::try_from(variant.discriminant?).ok()
    }

    pub(super) fn other_payload(
        &mut self,
        pattern: &Node,
        subject: &Node,
        payload: &Payload<'_>,
    ) -> Option<bool> {
        let ty = self.facts.ty(subject)?;
        if ty.kind != TypeKind::Sum {
            return Some(false);
        }
        let kind = TargetKind::Constructor;
        let candidate = self.resolved_target(pattern, kind, None)?;
        if candidate.id == payload.constructor {
            return Some(false);
        }
        self.payload_tags(ty)?;
        let name = self.facts.body.node(subject.children.first()?).ok()?;
        let actual = self.variant_identity(name, ty, kind)?;
        let other = self.variant_identity(pattern, ty, kind)?;
        if actual == other || self.optional_fields(pattern)?.is_some() {
            return None;
        }
        let field = single_field(self.payload_fields(subject, pattern, candidate)?)?;
        self.skipped_binding(pattern, &field.ty)?;
        Some(true)
    }

    fn skipped_binding(&mut self, pattern: &Node, ty: &str) -> Option<()> {
        let [id] = pattern.children.as_slice() else {
            return None;
        };
        let reference = self.facts.reference(pattern)?;
        if reference.target.as_ref()?.operation.is_some()
            || reference.arguments.is_some()
            || reference.instance_arguments.is_some()
            || reference.calls_back.is_some()
            || reference.bounds.is_some()
            || reference.drives.is_some()
            || reference.signature.is_some()
        {
            return None;
        }
        let part = self.facts.body.node(id).ok()?;
        if !self.plain(part)
            || !part.children.is_empty()
            || part.kind != NodeKind::PatternBinding
            || part.ty.as_deref()? != ty
        {
            return None;
        }
        // Verify the binding's symbol and write without binding the other payload.
        self.bind_sites(&[part], None)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::with_tagged_sum;

    #[test]
    fn distinct_tags_need_their_declared_sum_owner() {
        with_tagged_sum(|eval| {
            let mut sum = eval.facts.type_of("group").unwrap().clone();
            assert_eq!(eval.payload_tags(&sum), Some(()));
            for owner in ["other", "unknown"] {
                sum.definition = Some(owner.into());
                assert_eq!(eval.payload_tags(&sum), None);
            }
        });
    }
}
