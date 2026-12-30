//! Resolve the operation, the generic member and its concrete application
//! together. A default method alone says nothing about the receiver's bounds.

use super::types::{library, shape};
use super::{Interval, Node, NodeKind, TypeKind, plain};
use crate::cpg::model::{
    Callable, Definition, DefinitionKind, Dispatch, Ref, RefStatus, RefTarget, TargetKind,
};
use crate::runtime_bounds::contracts::intervals::Owner;

fn definition(target: &RefTarget) -> Option<&str> {
    (target.kind == TargetKind::Definition && target.operation.is_none())
        .then_some(target.id.as_deref()?)
}

fn direct(reference: &Ref) -> Option<&str> {
    (reference.status == RefStatus::Resolved
        && reference.closure.is_none()
        && reference.via.is_none()
        && reference.instance.is_none()
        && reference.arguments.is_none()
        && reference.bounds.is_none()
        && reference.drives.is_none()
        && reference.item.is_none()
        && reference.reason.is_none())
    .then_some(definition(reference.target.as_ref()?)?)
}

fn ordinary(reference: &Ref) -> bool {
    reference.selected.is_none() && reference.selected_arguments.is_none()
}

fn unadorned(node: &Node) -> bool {
    plain(node) && node.value.is_none() && node.members.is_none()
}

impl<'a> Interval<'_, 'a> {
    fn operation(
        &self,
        reference: &Ref,
        dispatch: Dispatch,
        operation: &str,
    ) -> Option<(&'a Definition, &'a Callable)> {
        let callbacks = reference.calls_back.as_ref()?;
        let target = self.facts.tables.definition(direct(reference)?).ok()?;
        let signature = target.callable.as_ref()?;
        let kind = if dispatch == Dispatch::Method {
            DefinitionKind::Method
        } else {
            DefinitionKind::Function
        };
        (reference.dispatch == Some(dispatch)
            && !callbacks.value
            && callbacks.runs.is_none()
            && library(target, kind)
            && target.compilation == self.owner.compilation
            && target.operation.as_deref()? == operation
            && signature.modifiers == self.roles.callable_modifiers)
            .then_some((target, signature))
    }

    fn library_owner(&self, def: &Definition, kind: DefinitionKind) -> Option<&'a Definition> {
        let owner = self.facts.tables.named_definition(def.owner.as_deref())?;
        (library(owner, kind)
            && owner.compilation == self.owner.compilation
            && owner.callable.is_none()
            && owner.owner.is_none()
            && owner.operation.is_none())
        .then_some(owner)
    }

    /// The accepted call borrows its receiver with one shared `auto_ref` and
    /// takes the point as a shared reference expression, whose own adjustments
    /// `reborrowed_target` checks. A call that passes them in any other way has
    /// no result.
    pub(super) fn method(&self, node: &Node, receiver: &Node, argument: &Node) -> Option<()> {
        let call = self.facts.reference(node)?;
        let (def, member) = self.operation(call, Dispatch::Method, &self.form.operation.key)?;
        let signature = call.signature.as_ref()?;
        let [Some(loan), Some(point)] = signature.parameters.as_slice() else {
            return None;
        };
        let [borrow] = receiver.adjustments.as_deref()? else {
            return None;
        };
        if !unadorned(node)
            || node.adjustments.is_some()
            || !unadorned(argument)
            || argument.kind != NodeKind::Reference
            || self.facts.reference(argument).is_some()
            || argument.ty.as_ref()? != point
            || self.shared(point)? != self.element.id
            || self.shared(loan)? != self.record.id
            || borrow.kind != "auto_ref"
            || borrow.mode.as_deref()? != "shared"
            || borrow.target.as_ref()? != loan
            || signature.result != node.ty
            || member.generics != self.form.operation.generics
            || member.result != self.result.id
        {
            return None;
        }
        self.receiver(call, def, member)
    }

    fn receiver(&self, call: &Ref, def: &Definition, member: &Callable) -> Option<()> {
        let [argument] = member.parameters.as_slice() else {
            return None;
        };
        let operation = &self.form.operation;
        let receiver = self.shared(member.receiver.as_deref()?)?;
        self.parameter(self.shared(argument)?, operation.point)?;
        if !self.applied(call.instance_arguments.as_deref()?, &operation.arguments) {
            return None;
        }
        match &operation.owner {
            Owner::Trait {
                identity,
                receiver: index,
            } => {
                let owner = self.library_owner(def, DefinitionKind::Trait)?;
                self.parameter(receiver, *index)?;
                (member.owner_type.is_none()
                    && &owner.stable_identity == identity
                    && definition(call.selected.as_ref()?)? == def.id
                    && call.selected_arguments == call.instance_arguments)
                    .then_some(())
            }
            Owner::Implementation(owner) => {
                self.library_owner(def, owner.kind)?;
                self.declared(receiver, owner)?;
                (ordinary(call) && member.owner_type.as_deref()? == receiver).then_some(())
            }
        }
    }

    /// One element for each end, however many ends the form has.
    fn ends(&self, types: &[String], element: &str) -> bool {
        types.len() == self.form.endpoints().count() && types.iter().all(|id| id == element)
    }

    pub(super) fn constructor(&self, node: &Node, name: &Node) -> Option<()> {
        let call = self.facts.reference(node)?;
        let created = self.form.constructor.as_ref()?;
        let (def, member) = self.operation(call, Dispatch::Static, &created.key)?;
        self.library_owner(def, created.owner.kind)?;
        let parameter = self.declared(&member.result, &created.owner)?.first()?;
        if member.receiver.is_some()
            || member.generics != created.generics
            || member.owner_type.as_ref()? != &member.result
            || !self.ends(&member.parameters, parameter)
            || !ordinary(call)
            || call.signature.is_some()
            || !self.applied(call.instance_arguments.as_deref()?, &created.arguments)
        {
            return None;
        }
        self.function_item(name, def)
    }

    fn function_item(&self, name: &Node, def: &Definition) -> Option<()> {
        let reference = self.facts.reference(name)?;
        let ty = self.facts.ty(name)?;
        (name.kind == NodeKind::Identifier
            && unadorned(name)
            && name.children.is_empty()
            && name.adjustments.is_none()
            && direct(reference)? == def.id
            && ordinary(reference)
            && reference.dispatch.is_none()
            && reference.calls_back.is_none()
            && reference.instance_arguments.is_none()
            && reference.signature.is_none()
            && shape(ty, TypeKind::Function)
            && ty.definition.as_ref()? == &def.id
            && ty.result.as_ref()? == &self.record.id
            && self.ends(ty.parameters.as_deref()?, &self.element.id))
        .then_some(())
    }
}
