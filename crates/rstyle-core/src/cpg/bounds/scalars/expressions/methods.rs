//! Pure calls must resolve to specific operations, not just a matching name.
use super::{Evaluator, Kind, Node, NodeKind, Scalar};
use crate::cpg::model::{DefinitionKind, Dispatch, RefStatus, Scope, TargetKind};

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn call(&self, node: &Node, depth: usize) -> Option<Scalar> {
        self.layout_query(node)
            .or_else(|| self.byte_length(node))
            .or_else(|| self.metadata_length(node, depth))
            .or_else(|| self.float_bits(node, depth))
    }

    fn float_bits(&self, node: &Node, depth: usize) -> Option<Scalar> {
        let (operation, receiver) = self.unary_method(node)?;
        if !self.profile.float_bits.contains(operation) {
            return None;
        }
        let Kind::Int(integer) = self.kind(node)? else {
            return None;
        };
        let Kind::Real(width) = self.kind(receiver)? else {
            return None;
        };
        if integer.signed || u32::from(integer.bits) != width {
            return None;
        }
        let Scalar::Real(number) = self.value(receiver, depth)? else {
            return None;
        };
        representation(number, width).map(Scalar::Int)
    }

    /// Require the instantiated signature. A generic declaration alone does not
    /// identify the element type seen by this call.
    pub(super) fn unary_method(&self, node: &Node) -> Option<(&'a str, &'a Node)> {
        let [receiver] = node.children.as_slice() else {
            return None;
        };
        let receiver = self.facts.body.node(receiver).ok()?;
        let reference = self.facts.reference(node)?;
        let signature = reference.signature.as_ref()?;
        let (kind, definition) = self.facts.resolved(node)?;
        if node.kind != NodeKind::Call
            || !node.modifiers.is_empty()
            || node.value.is_some()
            || reference.status != RefStatus::Resolved
            || reference.dispatch != Some(Dispatch::Method)
            || reference.selected.is_some()
            || reference.selected_arguments.is_some()
            || reference.closure.is_some()
            || reference.instance.is_some()
            || reference.via.is_some()
            || reference.calls_back.as_ref()?.value
            || reference.drives.is_some()
            || kind != TargetKind::Definition
            || definition.kind != DefinitionKind::Method
            || definition.scope != Scope::Library
            || !definition.standard
            || signature.parameters.as_slice() != std::slice::from_ref(&receiver.ty)
            || signature.result != node.ty
        {
            return None;
        }
        Some((definition.operation.as_deref()?, receiver))
    }
}

// A widened NaN may already have lost its original payload.
fn representation(number: f64, width: u32) -> Option<i128> {
    if number.is_nan() {
        return None;
    }
    match width {
        32 if super::reals::fits(number, width) => Some(i128::from((number as f32).to_bits())),
        64 => Some(i128::from(number.to_bits())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::representation;
    #[test]
    fn only_lossless_representations_are_published() {
        assert_eq!(representation(f64::INFINITY, 32), Some(0x7f80_0000));
        assert_eq!(representation(f64::NEG_INFINITY, 32), Some(0xff80_0000));
        assert_eq!(representation(-0.0, 64), Some(1i128 << 63));
        assert_eq!(representation(f64::NAN, 32), None);
        assert_eq!(representation(f64::NAN, 64), None);
        assert_eq!(representation(16_777_217., 32), None);
        assert_eq!(representation(1., 16), None);
    }
}
