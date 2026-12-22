//! Evaluate membership only for a fresh interval and closed, equal-typed
//! integer literals. An existing interval could already have been consumed.

mod calls;
#[cfg(test)]
mod tests;
mod types;

use super::{Evaluator, Facts, Node, NodeKind, Scalar};
use crate::cpg::model::{Definition, Origin, Type, TypeKind};
use crate::runtime_bounds::contracts::intervals::{Endpoint, Form, IntervalMembership, Layout};
use std::cmp::Ordering;

enum Side {
    Lower,
    Upper,
}

struct Interval<'f, 'a> {
    facts: &'f Facts<'f, 'a>,
    roles: &'f IntervalMembership,
    form: &'f Form,
    owner: &'a Definition,
    record: &'a Type,
    element: &'a Type,
    result: &'a Type,
}

impl Evaluator<'_, '_, '_> {
    pub(super) fn membership(&self, call: &Node, receiver: &str, argument: &str) -> Option<Scalar> {
        let roles = self.profile.interval_membership.as_ref()?;
        let receiver = self.facts.body.node(receiver).ok()?;
        let record = self.facts.ty(receiver)?;
        let form = roles.forms.get(record.key.as_ref()?)?;
        let owner = self.facts.tables.type_without_destructor(record)?;
        let argument = self.facts.body.node(argument).ok()?;
        let site = Interval {
            facts: self.facts,
            roles,
            form,
            owner,
            record,
            element: self.reborrowed_target(argument)?,
            result: self.facts.ty(call)?,
        };
        site.types()?;
        site.method(call, receiver, argument)?;
        let [point] = argument.children.as_slice() else {
            return None;
        };
        let point = site.literal(point)?;
        let inputs = site.inputs(receiver)?;
        let lower = site.test(inputs, point, Side::Lower)?;
        let upper = site.test(inputs, point, Side::Upper)?;
        Some(Scalar::Bool(lower && upper))
    }
}

/// A record provides named values. A constructor provides positional values
/// after its function item. Both must account for every operand exactly once.
#[derive(Clone, Copy)]
struct Inputs<'a> {
    values: &'a [String],
    names: Option<&'a [String]>,
}

impl Inputs<'_> {
    fn index(self, endpoint: &Endpoint) -> Option<usize> {
        let Some(names) = self.names else {
            return endpoint.argument;
        };
        let member = endpoint.member.as_ref()?;
        names.iter().position(|name| name == member)
    }
}

impl<'a> Interval<'_, 'a> {
    fn inputs(&self, receiver: &'a Node) -> Option<Inputs<'a>> {
        if !plain(receiver) || receiver.value.is_some() {
            return None;
        }
        if self.form.layout == Layout::Constructor {
            let (item, values) = receiver.children.split_first()?;
            if receiver.kind != NodeKind::Call
                || receiver.members.is_some()
                || values.len() != self.form.endpoints().count()
            {
                return None;
            }
            self.constructor(receiver, self.facts.body.node(item).ok()?)?;
            return Some(Inputs {
                values,
                names: None,
            });
        }
        let names = receiver.members.as_deref()?;
        let values = receiver.children.as_slice();
        (receiver.kind == NodeKind::RecordConstruction
            && self.facts.reference(receiver).is_none()
            && names.len() == values.len()
            && values.len() == self.form.endpoints().count())
        .then_some(Inputs {
            values,
            names: Some(names),
        })
    }

    fn literal(&self, id: &str) -> Option<u128> {
        let node = self.facts.body.node(id).ok()?;
        let literal = node.value.as_ref()?;
        let value = literal.integer_magnitude()?;
        let domain = self.roles.domains.get(self.element.key.as_ref()?)?;
        let width = domain.bits.checked_sub(u32::from(domain.signed))?;
        (plain(node)
            && node.kind == NodeKind::Literal
            && node.ty.as_ref()? == &self.element.id
            && node.children.is_empty()
            && node.adjustments.is_none()
            && node.members.is_none()
            && self.facts.reference(node).is_none()
            && value < 1_u128.checked_shl(width)?)
        .then_some(value)
    }

    fn test(&self, inputs: Inputs<'_>, point: u128, side: Side) -> Option<bool> {
        let (endpoint, required) = match side {
            Side::Lower => (self.form.lower.as_ref(), Ordering::Greater),
            Side::Upper => (self.form.upper.as_ref(), Ordering::Less),
        };
        let Some(endpoint) = endpoint else {
            return Some(true);
        };
        let value = self.literal(inputs.values.get(inputs.index(endpoint)?)?)?;
        Some(point.cmp(&value) == required || (endpoint.inclusive && point == value))
    }
}

fn plain(node: &Node) -> bool {
    !node.synthetic
        && matches!(node.provenance.origin, Origin::Source | Origin::Desugaring)
        && node.label.is_none()
        && node.definition.is_none()
        && node.literal.is_none()
        && node.modifiers.is_empty()
        && node.captures.is_none()
        && node.binding_mode.is_none()
        && node.member.is_none()
        && node.member_index.is_none()
        && node.operator.is_none()
        && node.token.is_none()
        && node.reason.is_none()
        && node.extension.is_none()
}
