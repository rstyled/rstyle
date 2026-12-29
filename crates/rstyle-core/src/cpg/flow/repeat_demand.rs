//! How many times a repeat expression evaluates its operand, where that operand is a constant:
//! a block evaluated as a constant, or a path resolved to a constant item. Such an operand is
//! evaluated once for each element of the repeat's fixed length, so not at all for a length of
//! 0. Any other operand, a call among them, is evaluated once whatever the length; it has no
//! entry, and a missing entry says nothing of an operand.
//!
//! A count holds for each evaluation of the repeat, in the flow that reaches it. It says
//! nothing of how a constant ends when it's evaluated (a block's required constant says that),
//! nor of when it's evaluated, nor of what its values do after. A repeat gets no entry when its
//! sequence type doesn't fix its length, when its operand's type isn't the element type or the
//! operand is adjusted, or when its path doesn't resolve to a declaration the unit identifies as
//! a constant item.

#[cfg(test)]
mod tests;

use super::Derived;
use crate::cpg::model::{
    DefinitionKind, Function, Node, NodeKind, RefStatus, TargetKind, TypeKind,
};
use crate::cpg::tree::{Body, Tables};
use crate::runtime_bounds::contracts::RepeatDemand;
use serde::{Deserialize, Serialize};

/// What one evaluation of a repeat demands of its constant operand.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Demand {
    pub form: Form,
    /// Times the operand is evaluated: the repeat's length.
    pub evaluations: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// A block evaluated as a constant.
    Block,
    /// A path to a constant item.
    Item,
}

/// Each reached repeat's constant operand, by the operand's node, in the flow that reaches both.
pub(crate) fn attach(tables: &Tables<'_>, function: &Function, derived: &mut Derived) {
    let Some(roles) = tables
        .pure_expressions()
        .and_then(|p| p.repeat_demand.as_ref())
    else {
        return;
    };
    let mut repeats = function
        .nodes
        .iter()
        .filter(|node| repeat(node, roles))
        .peekable();
    if repeats.peek().is_none() {
        return;
    }
    let Ok(body) = Body::new(function) else {
        return;
    };
    let sites = Sites {
        tables,
        body: &body,
        roles,
    };
    let found: Vec<(&Node, &Node, Demand)> = repeats
        .filter_map(|node| {
            sites
                .demand(node)
                .map(|(operand, demand)| (node, operand, demand))
        })
        .collect();
    super::each_reached(function, derived, |_, reached, own| {
        for (node, operand, demand) in &found {
            if reached.contains(node.id.as_str()) && reached.contains(operand.id.as_str()) {
                own.repeat_demands
                    .insert(operand.id.clone(), demand.clone());
            }
        }
    });
}

fn repeat(node: &Node, roles: &RepeatDemand) -> bool {
    node.kind == NodeKind::Array && node.original_kind == roles.repeat
}

struct Sites<'a, 'b> {
    tables: &'b Tables<'a>,
    body: &'b Body<'a>,
    roles: &'a RepeatDemand,
}

impl<'a> Sites<'a, '_> {
    fn demand(&self, repeat: &'a Node) -> Option<(&'a Node, Demand)> {
        let [operand] = repeat.children.as_slice() else {
            return None;
        };
        let sequence = self.tables.ty(repeat.ty.as_deref()?).ok()?;
        if repeat.synthetic
            || repeat.value.is_some()
            || repeat.label.is_some()
            || repeat.definition.is_some()
            || !repeat.modifiers.is_empty()
            || self.body.reference(&repeat.id).is_some()
            || sequence.kind != TypeKind::Sequence
            || sequence.fixed != Some(true)
            || sequence.definition.is_some()
            || !sequence.modifiers.is_empty()
        {
            return None;
        }
        let operand = self.body.node(operand).ok()?;
        if operand.synthetic
            || operand.has_adjustments()
            || operand.ty.as_deref()? != sequence.element.as_deref()?
        {
            return None;
        }
        let form = self.form(operand)?;
        let evaluations = sequence.length?;
        Some((operand, Demand { form, evaluations }))
    }

    fn form(&self, operand: &Node) -> Option<Form> {
        match operand.kind {
            NodeKind::Block
                if operand.label.is_none()
                    && operand.value.is_none()
                    && operand
                        .modifiers
                        .iter()
                        .any(|m| self.roles.blocks.contains(m)) =>
            {
                Some(Form::Block)
            }
            NodeKind::Identifier if operand.children.is_empty() && self.constant_item(operand) => {
                Some(Form::Item)
            }
            _ => None,
        }
    }

    /// A path the unit resolves to a declaration it identifies as a constant item.
    fn constant_item(&self, path: &Node) -> bool {
        let Some(reference) = self.body.reference(&path.id) else {
            return false;
        };
        let target = reference.target.as_ref();
        let named = target.filter(|target| {
            reference.status == RefStatus::Resolved && target.kind == TargetKind::Definition
        });
        let Some(definition) = named.and_then(|t| self.tables.named_definition(t.id.as_deref()))
        else {
            return false;
        };
        let identity = definition.extensions.get(&self.roles.identity);
        let declared = identity.and_then(|fact| fact.get(&self.roles.declaration_kind));
        definition.kind == DefinitionKind::Constant
            && declared
                .and_then(|kind| kind.as_str())
                .is_some_and(|kind| self.roles.items.contains(kind))
    }
}
