//! A direct cast of a unit constructor uses its declared tag. Keep the full
//! integer through conversion, including an unsigned result wider than i128.

use super::{Evaluator, ExactValue, Integer, Kind, Node, NodeKind, Scalar, TypeKind, narrow};
use crate::cpg::model::{Origin, Scope, Variant};
use serde::Deserialize;

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tag<'a> {
    constructor: &'a str,
    variant: &'a str,
    #[serde(rename = "type")]
    ty: &'a str,
    bits: u8,
    signed: bool,
    value: &'a str,
}

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn tag_cast(&self, root: &Node) -> Option<ExactValue> {
        let (raw, target) = self.tag_conversion(root)?;
        Some(ExactValue::Integer(convert(raw, target)))
    }

    /// Scalar operands have signed 128-bit storage. Keep larger unsigned
    /// results available at the root without treating them as negative.
    pub(super) fn tag_operand(&self, cast: &Node) -> Option<Scalar> {
        let (raw, target) = self.tag_conversion(cast)?;
        let value = match (target.bits, target.signed) {
            (128, false) => i128::try_from(raw).ok()?,
            (128, true) => raw.cast_signed(),
            _ => narrow(raw.cast_signed(), target),
        };
        Some(Scalar::Int(value))
    }

    fn tag_conversion(&self, root: &Node) -> Option<(u128, Integer)> {
        if !self.profile.casts.contains("tag_to_integer")
            || !self.profile.casts.contains("integer_to_integer")
            || !root.modifiers.is_empty()
        {
            return None;
        }
        let cast = match (root.kind, root.children.as_slice()) {
            (NodeKind::Block, [id]) => self.facts.body.node(id).ok()?,
            (NodeKind::Cast, [_]) => root,
            _ => return None,
        };
        let [id] = cast.children.as_slice() else {
            return None;
        };
        if cast.kind != NodeKind::Cast
            || cast.ty != root.ty
            || cast.provenance.origin != Origin::Source
            || cast.value.is_some()
            || !cast.modifiers.is_empty()
        {
            return None;
        }
        let target = self.tag_integer(cast.ty.as_deref()?)?;
        if self.kind(cast)? != Kind::Int(target) {
            return None;
        }
        let source = self.facts.body.node(id).ok()?;
        let tag = self.observed_tag(cast)?;
        let variant = self.tag_variant(source, &tag)?;
        let repr = self.tag_integer(tag.ty)?;
        if repr.bits != tag.bits || repr.signed != tag.signed {
            return None;
        }
        let raw = decode(tag.value, repr, variant.discriminant)?;
        Some((raw, target))
    }

    fn observed_tag(&self, cast: &Node) -> Option<Tag<'a>> {
        let roles = self.profile.node_observations.as_ref()?;
        let table = self
            .facts
            .body
            .function
            .extensions
            .as_ref()?
            .get(&roles.extension)?;
        let record = table.get(&cast.id)?.get(roles.discriminant.as_deref()?)?;
        Tag::deserialize(record).ok()
    }

    fn tag_variant(&self, node: &Node, tag: &Tag<'_>) -> Option<&'a Variant> {
        let member = self.unit_variant(node, NodeKind::Identifier)?;
        let reference = self.facts.reference(node)?;
        let sum = self.facts.ty(node)?;
        let owner = self
            .facts
            .tables
            .definition(sum.definition.as_deref()?)
            .ok()?;
        if node.provenance.origin != Origin::Source
            || owner.scope != Scope::Unit
            || owner.standard
            || reference.target.as_ref()?.id.as_deref()? != tag.constructor
            || member != tag.variant
            || reference.instance_arguments.is_some()
            || reference.arguments.is_some()
            || reference.bounds.is_some()
            || reference.calls_back.is_some()
            || reference.drives.is_some()
        {
            return None;
        }
        sum.variants
            .as_ref()?
            .iter()
            .find(|variant| variant.definition.as_deref() == Some(member))
    }

    fn tag_integer(&self, id: &str) -> Option<Integer> {
        let ty = self.facts.type_of(id)?;
        let bits = u8::try_from(ty.bits?).ok()?;
        if ty.kind != TypeKind::Integer
            || !self.profile.types.contains(ty.key.as_ref()?)
            || !matches!(bits, 8 | 16 | 32 | 64 | 128)
            || (ty.pointer_sized == Some(true) && bits != self.facts.pointer_bits)
        {
            return None;
        }
        Some(Integer {
            bits,
            signed: ty.signed?,
        })
    }
}

/// Use the declaration as an independent check wherever its field can
/// represent the tag. A wrapped approximation must never pass that check.
fn decode(text: &str, width: Integer, declared: Option<i64>) -> Option<u128> {
    if width.signed {
        let n = text.parse::<i128>().ok()?;
        if n.to_string() != text
            || (width.bits < 128 && narrow(n, width) != n)
            || i64::try_from(n).ok() != declared
        {
            return None;
        }
        Some(n.cast_unsigned())
    } else {
        let n = text.parse::<u128>().ok()?;
        if n.to_string() != text
            || (width.bits < 128 && n >= (1u128 << width.bits))
            || i64::try_from(n).ok() != declared
        {
            return None;
        }
        Some(n)
    }
}

fn convert(raw: u128, target: Integer) -> String {
    match (target.bits, target.signed) {
        (128, false) => raw.to_string(),
        (128, true) => raw.cast_signed().to_string(),
        _ => narrow(raw.cast_signed(), target).to_string(),
    }
}
