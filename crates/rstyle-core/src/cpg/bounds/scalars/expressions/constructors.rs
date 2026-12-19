//! Closed sum values. Constructor and variant declarations are separate graph
//! identities. Follow the producer's links before comparing any variants.

use super::{Evaluator, Kind, Node, NodeKind, Scalar, TypeKind};
use crate::cpg::model::{Definition, DefinitionKind, Dispatch, RefStatus, Scope, TargetKind, Type};

mod nested;

pub(super) use nested::Nested;

#[cfg(test)]
mod tests;

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn resolved_target(
        &self,
        node: &Node,
        kind: TargetKind,
        dispatch: Option<Dispatch>,
    ) -> Option<&'a Definition> {
        let reference = self.facts.reference(node)?;
        let target = reference.target.as_ref()?;
        if node.synthetic
            || !node.modifiers.is_empty()
            || self.facts.adjusted_of(node)
            || node.label.is_some()
            || node.definition.is_some()
            || node.value.is_some()
            || target.kind != kind
            || reference.status != RefStatus::Resolved
            || reference.dispatch != dispatch
            || reference.selected.is_some()
            || reference.selected_arguments.is_some()
            || reference.via.is_some()
            || reference.closure.is_some()
            || reference.instance.is_some()
        {
            return None;
        }
        self.facts.tables.definition(target.id.as_deref()?).ok()
    }

    pub(super) fn variant_identity(
        &self,
        node: &Node,
        sum: &Type,
        kind: TargetKind,
    ) -> Option<&'a str> {
        let roles = self.profile.constructors.as_ref()?;
        if sum.kind != TypeKind::Sum || !self.facts.tables.no_own_destructor(sum) {
            return None;
        }
        let owner = self
            .facts
            .tables
            .definition(sum.definition.as_deref()?)
            .ok()?;
        let member = self.resolved_target(node, kind, None)?;
        let variant = match kind {
            TargetKind::Variant => member,
            TargetKind::Constructor if member.kind == DefinitionKind::Other => {
                self.sum_member(owner, member)?;
                let facts = member.extensions.get(&roles.identity)?;
                self.facts
                    .tables
                    .definition(facts.get(&roles.variant)?.as_str()?)
                    .ok()?
            }
            _ => return None,
        };
        self.sum_member(owner, variant)?;
        (variant.kind == DefinitionKind::Variant).then_some(variant.id.as_str())
    }

    pub(super) fn sum_member(&self, owner: &Definition, member: &Definition) -> Option<()> {
        let roles = self.profile.constructors.as_ref()?;
        let links = member.extensions.get(&roles.identity)?;
        (owner.compilation.is_some()
            && member.compilation == owner.compilation
            && member.scope == owner.scope
            && member.standard == owner.standard
            && links.get(&roles.nominal)?.as_str()? == owner.id.as_str())
        .then_some(())
    }

    pub(super) fn unit_variant(&self, node: &Node, expected: NodeKind) -> Option<&'a str> {
        if node.kind != expected || !node.children.is_empty() {
            return None;
        }
        let kind = match expected {
            NodeKind::Identifier => TargetKind::Constructor,
            NodeKind::PatternConstructor => TargetKind::Variant,
            _ => return None,
        };
        let sum = self.facts.ty(node)?;
        let tag = self.variant_identity(node, sum, kind)?;
        let mut entries = sum
            .variants
            .as_ref()?
            .iter()
            .filter(|v| v.definition.as_deref() == Some(tag));
        let entry = entries.next()?;
        (entries.next().is_none()
            && entry.shape.as_deref() == Some("unit")
            && entry.fields.as_ref()?.is_empty())
        .then_some(tag)
    }

    pub(super) fn constructor_condition(
        &self,
        node: &Node,
        [condition, yes, no]: [&Node; 3],
        depth: usize,
    ) -> Option<Scalar> {
        self.profile.constructors.as_ref()?;
        if !self.profile.ordered_patterns
            || !node.modifiers.is_empty()
            || !condition.modifiers.is_empty()
            || self.kind(condition)? != Kind::Bool
            || yes.ty != node.ty
            || no.ty != node.ty
        {
            return None;
        }
        let mut scope = self.clone();
        let take = match (condition.kind, condition.children.as_slice()) {
            (NodeKind::Literal, []) => self.truth(condition, depth)?,
            (NodeKind::PatternCondition, _) => scope.bind_constructor(condition, depth)?,
            (NodeKind::Operator, [first, guard]) if self.operator(condition)? == "and" => {
                let first = self.facts.body.node(first).ok()?;
                let guard = self.facts.body.node(guard).ok()?;
                scope.bind_constructor(first, depth)? && scope.truth(guard, depth)?
            }
            _ => return None,
        };
        if take {
            scope.value(yes, depth)
        } else {
            self.value(no, depth)
        }
    }

    fn truth(&self, node: &Node, depth: usize) -> Option<bool> {
        let Scalar::Bool(value) = self.value(node, depth)? else {
            return None;
        };
        Some(value)
    }

    // A failed test can skip a guard only when both distinct variants are
    // known. Missing payload or identity evidence stops the enclosing branch.
    fn bind_constructor(&mut self, condition: &Node, depth: usize) -> Option<bool> {
        let [pattern, subject] = condition.children.as_slice() else {
            return None;
        };
        let pattern = self.facts.body.node(pattern).ok()?;
        let subject = self.facts.body.node(subject).ok()?;
        if condition.kind != NodeKind::PatternCondition
            || self.kind(condition)? != Kind::Bool
            || !condition.modifiers.is_empty()
        {
            return None;
        }
        let (binding, payload) = self.constructor_inputs(pattern, subject)?;
        let value = match payload {
            Some(input) => Some(self.value(input, depth)?),
            None => None,
        };
        self.bind_sites(&[binding], value)?;
        Some(payload.is_some())
    }

    fn library_sum(&self, subject: &Node) -> Option<&'a Type> {
        let sum = self.facts.ty(subject)?;
        let roles = self.profile.constructors.as_ref()?;
        let owner = self
            .facts
            .tables
            .definition(sum.definition.as_deref()?)
            .ok()?;
        (sum.kind == TypeKind::Sum
            && owner.standard
            && owner.scope == Scope::Library
            && roles.single_payload.contains(sum.key.as_deref()?))
        .then_some(sum)
    }

    /// Verify all declaration links without executing a possibly skipped operand.
    pub(super) fn constructor_inputs(
        &self,
        pattern: &Node,
        subject: &Node,
    ) -> Option<(&'a Node, Option<&'a Node>)> {
        let [binding] = pattern.children.as_slice() else {
            return None;
        };
        let binding = self.facts.body.node(binding).ok()?;
        let sum = self.library_sum(subject)?;
        if pattern.kind != NodeKind::PatternConstructor
            || binding.kind != NodeKind::PatternBinding
            || pattern.ty != subject.ty
            || !binding.children.is_empty()
            || binding.value.is_some()
            || sum.arguments.as_deref()? != std::slice::from_ref(binding.ty.as_ref()?)
        {
            return None;
        }

        let expected = self.variant_identity(pattern, sum, TargetKind::Constructor)?;
        let value = match (subject.kind, subject.children.as_slice()) {
            (NodeKind::Identifier, []) => {
                let actual = self.variant_identity(subject, sum, TargetKind::Constructor)?;
                if actual == expected {
                    return None;
                }
                None
            }
            (NodeKind::Call, [_, _]) => {
                let (constructor, argument) = self.payload_argument(subject, sum)?;
                let expected = self.resolved_target(pattern, TargetKind::Constructor, None)?;
                if constructor.id != expected.id {
                    return None;
                }
                Some(argument)
            }
            _ => return None,
        };
        Some((binding, value))
    }

    fn payload_argument(&self, call: &Node, sum: &Type) -> Option<(&'a Definition, &'a Node)> {
        let [name, argument] = call.children.as_slice() else {
            return None;
        };
        let name = self.facts.body.node(name).ok()?;
        let argument = self.facts.body.node(argument).ok()?;
        let reference = self.facts.reference(call)?;
        let target = self.resolved_target(call, TargetKind::Definition, Some(Dispatch::Static))?;
        let constructor = self.resolved_target(name, TargetKind::Constructor, None)?;
        let function = self.facts.ty(name)?;
        if name.kind != NodeKind::Identifier
            || !name.children.is_empty()
            || constructor.id != target.id
            || reference.calls_back.as_ref()?.value
            || reference.instance_arguments.as_deref()? != sum.arguments.as_deref()?
            || function.kind != TypeKind::Function
            || function.definition.as_ref()? != &constructor.id
            || function.result.as_ref()? != &sum.id
            || function.parameters.as_deref()? != sum.arguments.as_deref()?
            || function.parameters.as_deref()? != std::slice::from_ref(argument.ty.as_ref()?)
        {
            return None;
        }
        Some((constructor, argument))
    }
}
