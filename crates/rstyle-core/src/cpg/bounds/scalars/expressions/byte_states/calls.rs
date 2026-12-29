//! The contracted calls that move bytes: the bit-preserving conversion, the wrapper's
//! constructors and its read. Each resolves to the contracted library operation with the
//! instantiation that the call's own types state.

use super::super::representations::reinterpreted;
use super::super::{Evaluator, Node, NodeKind, TypeKind};
use super::Layout;
use crate::cpg::model::{Definition, Dispatch, Ref, RefStatus, Scope, Type};

/// Layout recursion for the two sides of a conversion.
const DEPTH: usize = 8;

impl<'a> Evaluator<'_, '_, 'a> {
    /// The operand of a contracted bit-preserving conversion between layouts of one width.
    pub(super) fn transmuted(&self, call: &Node) -> Option<&'a Node> {
        let contract = self.profile.reinterpretation.as_ref()?;
        let reference = self.facts.reference(call)?;
        let (operand, from, to) = reinterpreted(self.facts, contract, reference)?;
        (self.width(from, DEPTH)? == self.width(to, DEPTH)?).then_some(operand)
    }

    /// The receiver of the wrapper's contracted read as its type argument.
    pub(super) fn assumed(&self, call: &Node) -> Option<&'a Node> {
        let states = self.states()?;
        let (operation, receiver) = self.unary_method(call)?;
        let reference = self.facts.reference(call)?;
        let Layout::Wrapper(inner) = self.layout(self.facts.ty(receiver)?)? else {
            return None;
        };
        (operation == states.assume_init
            && reference.instance_arguments.as_deref() == Some(std::slice::from_ref(&inner.id))
            && call.ty.as_deref() == Some(inner.id.as_str())
            && !receiver.synthetic
            && !self.facts.adjusted_of(receiver))
        .then_some(receiver)
    }

    /// A contracted constructor of the wrapper: its operation and the wrapped type.
    pub(super) fn constructed(&self, call: &Node) -> Option<(&'a str, &'a Type)> {
        let (callee, operands) = call.children.split_first()?;
        let callee = self.facts.body.node(callee).ok()?;
        let reference = self.facts.reference(call)?;
        let definition = self
            .facts
            .tables
            .resolved_function(reference, Dispatch::Static)?;
        let Layout::Wrapper(inner) = self.layout(self.facts.ty(call)?)? else {
            return None;
        };
        let signature = definition.callable.as_ref()?;
        if call.kind != NodeKind::Call
            || !call.modifiers.is_empty()
            || call.value.is_some()
            || !direct(reference)
            || reference.instance_arguments.as_deref() != Some(std::slice::from_ref(&inner.id))
            || !definition.standard
            || definition.scope != Scope::Library
            || signature.receiver.is_some()
            || signature.parameters.len() != operands.len()
            || operands
                .iter()
                .any(|id| self.wrapped_operand(id, inner).is_none())
        {
            return None;
        }
        self.named_callee(callee, definition, call, inner)?;
        Some((definition.operation.as_deref()?, inner))
    }

    /// The only operand a constructor takes is the wrapped value.
    fn wrapped_operand(&self, id: &str, inner: &Type) -> Option<()> {
        let operand = self.facts.body.node(id).ok()?;
        (operand.ty.as_deref() == Some(inner.id.as_str())).then_some(())
    }

    /// The callee names the same definition, with the function type of this call.
    fn named_callee(
        &self,
        callee: &Node,
        definition: &Definition,
        call: &Node,
        inner: &Type,
    ) -> Option<()> {
        let reference = self.facts.reference(callee)?;
        let ty = self.facts.ty(callee)?;
        let parameters = ty.parameters.as_deref()?;
        let expected = std::iter::repeat_n(&inner.id, call.children.len() - 1);
        (callee.kind == NodeKind::Identifier
            && callee.children.is_empty()
            && callee.modifiers.is_empty()
            && !callee.synthetic
            && !self.facts.adjusted_of(callee)
            && direct(reference)
            && reference.status == RefStatus::Resolved
            && reference.dispatch.is_none()
            && reference.instance_arguments.is_none()
            && reference.target.as_ref()?.id.as_deref() == Some(definition.id.as_str())
            && ty.kind == TypeKind::Function
            && ty.definition.as_deref() == Some(definition.id.as_str())
            && ty.result == call.ty
            && parameters.iter().eq(expected))
        .then_some(())
    }
}

fn direct(reference: &Ref) -> bool {
    reference.arguments.is_none()
        && reference.closure.is_none()
        && reference.via.is_none()
        && reference.signature.is_none()
        && reference.selected.is_none()
        && reference.selected_arguments.is_none()
        && reference.instance.is_none()
        && reference.drives.is_none()
        && reference.calls_back.as_ref().is_none_or(|c| !c.value)
}
