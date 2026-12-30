//! How each access to one element of a sequence ends, from the sequence's length and the index.
//! An index outside the sequence is told apart from one that isn't known, and an access that
//! raises from a lookup that gives nothing.
use super::{DEPTH, Facts, Kind, Node, NodeKind, Operand, Reach, Scalar, Status, Survey};
use crate::cpg::bounds::facts::{is_shared_reference, referent};
use crate::cpg::model::{Type, TypeKind};
use crate::runtime_bounds::contracts::{ElementAccesses, Lookup};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Access {
    pub form: Form,
    pub container: Container,
    pub sequence: Sequence,
    pub index: Operand,
    pub reach: Reach,
    pub status: Status,
    /// What an access that completes gives, where the length and the index settle it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Found>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// The built-in operation, which has no result for an index outside the sequence.
    Index,
    /// A library method, which gives an empty value for one.
    Lookup,
}

/// Whether the type of what is accessed gives its length, before the access borrows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Container {
    Fixed,
    View,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sequence {
    pub node: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Found {
    Element,
    Nothing,
}

impl Survey<'_, '_, '_> {
    pub(super) fn access(&self, node: &Node) -> Option<Access> {
        let rules = self.part.elements?;
        let [sequence, index] = node.children.as_slice() else {
            return None;
        };
        if self.apart.contains(node.id.as_str()) {
            return None;
        }
        let facts = self.eval.facts;
        let (sequence, index) = (
            facts.body.node(sequence).ok()?,
            facts.body.node(index).ok()?,
        );
        if facts.ty(index)?.key.as_ref() != Some(&rules.index)
            || !matches!(self.eval.kind(index)?, Kind::Int(_))
        {
            return None;
        }
        let held = self.held(sequence)?;
        let form = if self.indexes(node, held.ty) {
            Form::Index
        } else if self.looks_up(node, held.ty, index) == Some(true) {
            Form::Lookup
        } else {
            return None;
        };
        let position = self.eval.value(index, DEPTH);
        let position = position.and_then(Scalar::into_integer);
        let (status, result) = ending(form, inside(held.length, position), rules.checked_index);
        Some(Access {
            form,
            container: match referent(facts, facts.ty(sequence)?)?.fixed {
                Some(true) => Container::Fixed,
                _ => Container::View,
            },
            sequence: Sequence {
                node: sequence.id.clone(),
                length: held.length.map(|n| n.to_string()),
            },
            index: Operand {
                node: index.id.clone(),
                value: position.map(|n| n.to_string()),
            },
            reach: self.reach(node),
            status,
            result,
        })
    }

    /// The built-in operation on a sequence. One a program defines has a reference.
    fn indexes(&self, node: &Node, sequence: &Type) -> bool {
        node.kind == NodeKind::IndexAccess
            && self.unmarked(node)
            && self.eval.facts.reference(node).is_none()
            && sequence.kind == TypeKind::Sequence
            && sequence.element.is_some()
            && sequence.element == node.ty
            && (sequence.fixed == Some(true) || self.is_view(sequence))
    }

    /// A listed method called on a shared borrow of a view with a single index. Its type holds
    /// a shared borrow of the element, or nothing.
    fn looks_up(&self, node: &Node, receiver: &Type, index: &Node) -> Option<bool> {
        let facts = self.eval.facts;
        let rule = lookup(facts, self.part.elements?, node)?;
        let parameters = [Some(receiver.id.clone()), index.ty.clone()];
        self.eval.library_method(node, &parameters)?;
        let view = facts.type_of(receiver.target.as_deref()?)?;
        let given = facts.ty(node)?;
        let [borrow] = given.arguments.as_deref()? else {
            return None;
        };
        let borrow = facts.type_of(borrow)?;
        Some(
            is_shared_reference(Some(receiver))
                && self.is_view(view)
                && given.key.as_ref()? == &rule.result
                && is_shared_reference(Some(borrow))
                && borrow.target.as_ref()? == view.element.as_ref()?,
        )
    }
}

/// The rule of the method a call resolves to.
pub(super) fn lookup<'b>(
    facts: &Facts<'_, '_>,
    rules: &'b ElementAccesses,
    call: &Node,
) -> Option<&'b Lookup> {
    let (_, definition) = facts.resolved(call)?;
    rules.lookups.get(definition.operation.as_deref()?)
}

/// Whether an index is one of a sequence's. None when that isn't known.
fn inside(length: Option<u64>, index: Option<i128>) -> Option<bool> {
    let index = index?;
    if index < 0 {
        return Some(false);
    }
    Some(index < i128::from(length?))
}

fn ending(form: Form, inside: Option<bool>, checked: bool) -> (Status, Option<Found>) {
    match (form, inside) {
        (_, Some(true)) => (Status::Completes, Some(Found::Element)),
        (Form::Lookup, Some(false)) => (Status::Completes, Some(Found::Nothing)),
        (Form::Lookup, None) => (Status::Completes, None),
        (Form::Index, Some(false)) if checked => (Status::Raises, None),
        (Form::Index, _) => (Status::Unknown, None),
    }
}

#[cfg(test)]
mod tests;
