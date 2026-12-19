//! A positional constructor is pure only when the producer identifies the
//! declaration and the static call agrees with its instantiated signature.

use super::{Evaluator, MAX_FIELDS, Node, NodeKind, Scalar, TypeKind};
use crate::cpg::model::{Definition, DefinitionKind, Dispatch, Scope, TargetKind, TypeField};
use std::collections::BTreeSet;

mod tags;

pub(in super::super) struct Payload<'a> {
    constructor: &'a str,
    fields: &'a [TypeField],
    values: Vec<(&'a Node, Scalar)>,
}

impl<'a> Evaluator<'_, '_, 'a> {
    fn payload_fields(
        &self,
        call: &Node,
        name: &Node,
        constructor: &Definition,
    ) -> Option<&'a [TypeField]> {
        let roles = self.profile.field_patterns.as_ref()?;
        let ty = self.facts.ty(call)?;
        let owner = self
            .facts
            .tables
            .definition(ty.definition.as_deref()?)
            .ok()?;
        if !ty.modifiers.is_empty() {
            self.payload_tags(ty)?;
        }
        if !self.facts.tables.no_own_destructor(ty)
            || !ty.arguments.as_ref()?.is_empty()
            || owner.scope != Scope::Unit
            || owner.standard
            || constructor.kind != DefinitionKind::Other
            || constructor.scope != owner.scope
            || constructor.compilation.is_none()
            || constructor.compilation != owner.compilation
            || constructor.standard
            || constructor.callable.is_some()
            || roles.product_constructor == roles.variant_constructor
        {
            return None;
        }
        let identity = constructor.extensions.get(&roles.identity)?;
        let kind = identity.get(&roles.kind)?.as_str()?;
        match ty.kind {
            TypeKind::Record if kind == roles.product_constructor => self.product_fields(call),
            TypeKind::Sum if kind == roles.variant_constructor => {
                let variant = self.variant_identity(name, ty, TargetKind::Constructor)?;
                let mut choices = ty
                    .variants
                    .as_ref()?
                    .iter()
                    .filter(|v| v.definition.as_deref() == Some(variant));
                let selected = choices.next()?;
                if choices.next().is_some() || selected.shape.as_deref()? != "tuple" {
                    return None;
                }
                selected.fields.as_deref()
            }
            _ => None,
        }
    }

    // The producer can omit callback metadata for a direct local
    // constructor. An explicit callback or remapped argument is incompatible.
    fn product_callee(&self, call: &Node, name: &Node) -> Option<(&'a Definition, &'a [String])> {
        let target = self.resolved_target(call, TargetKind::Definition, Some(Dispatch::Static))?;
        let constructor = self.resolved_target(name, TargetKind::Constructor, None)?;
        let reference = self.facts.reference(call)?;
        let signature = self.facts.ty(name)?;
        let parameters = signature.parameters.as_deref()?;
        if call.kind != NodeKind::Call
            || name.kind != NodeKind::Identifier
            || !name.children.is_empty()
            || constructor.id != target.id
            || reference.arguments.is_some()
            || reference.signature.is_some()
            || reference.drives.is_some()
            || reference
                .calls_back
                .as_ref()
                .is_some_and(|cb| cb.value || cb.runs.is_some())
            || reference
                .instance_arguments
                .as_ref()
                .is_some_and(|v| !v.is_empty())
            || signature.kind != TypeKind::Function
            || signature.definition.as_ref()? != &constructor.id
            || signature.result.as_ref()? != call.ty.as_ref()?
            || reference.target.as_ref()?.operation.is_some()
            || !signature.modifiers.is_empty()
        {
            return None;
        }
        Some((constructor, parameters))
    }

    pub(in super::super) fn closed_product(
        &self,
        call: &Node,
        depth: usize,
    ) -> Option<Payload<'a>> {
        let (name, args) = call.children.split_first()?;
        let name = self.facts.body.node(name).ok()?;
        let (constructor, parameters) = self.product_callee(call, name)?;
        if args.is_empty() || args.len() > MAX_FIELDS || parameters.len() != args.len() {
            return None;
        }
        let fields = self.payload_fields(call, name, constructor)?;
        if fields.len() != args.len() {
            return None;
        }
        let mut names = BTreeSet::new();
        let mut values = Vec::new();
        for ((field, expected), id) in fields.iter().zip(parameters).zip(args) {
            let argument = self.facts.body.node(id).ok()?;
            if field.embedded
                || field.name.is_empty()
                || !names.insert(&field.name)
                || &field.ty != expected
                || argument.ty.as_ref()? != expected
            {
                return None;
            }
            values.push((argument, self.value(argument, depth.checked_sub(1)?)?));
        }
        Some(Payload {
            constructor: &constructor.id,
            fields,
            values,
        })
    }

    fn payload_order(
        &self,
        pattern: &Node,
        subject: &Node,
        payload: &Payload<'_>,
    ) -> Option<Vec<usize>> {
        let count = pattern.children.len();
        let width = payload.fields.len();
        let omitted = width.checked_sub(count)?;
        let target = self.facts.reference(pattern)?.target.as_ref()?;
        if target.kind == TargetKind::Definition && self.facts.ty(subject)?.kind == TypeKind::Record
        {
            let names = self.record_members(pattern, subject, width)?;
            let mut used = BTreeSet::new();
            return names
                .iter()
                .map(|name| {
                    let name = name.as_str()?;
                    used.insert(name).then_some(())?;
                    payload.fields.iter().position(|field| field.name == name)
                })
                .collect();
        }
        let constructor = self.resolved_target(pattern, TargetKind::Constructor, None)?;
        if constructor.id != payload.constructor {
            return None;
        }
        let gap = match self.optional_fields(pattern)? {
            None if omitted == 0 => count,
            Some(mapping) if mapping.len() == 1 => {
                usize::try_from(mapping.get("rest_index")?.as_u64()?).ok()?
            }
            _ => return None,
        };
        if gap > count {
            return None;
        }
        Some(
            (0..count)
                .map(|i| if i < gap { i } else { i + omitted })
                .collect(),
        )
    }

    pub(in super::super) fn match_product(
        &mut self,
        pattern: &Node,
        subject: &Node,
        payload: &Payload<'_>,
    ) -> Option<bool> {
        if pattern.ty != subject.ty || pattern.members.is_some() {
            return None;
        }
        if pattern.kind == NodeKind::PatternWildcard
            && pattern.children.is_empty()
            && self.plain(pattern)
        {
            return Some(true);
        }
        if pattern.kind != NodeKind::PatternConstructor {
            return None;
        }
        if self.other_payload(pattern, subject, payload)? {
            return Some(false);
        }
        let order = self.payload_order(pattern, subject, payload)?;
        let mut matched = true;
        for (id, index) in pattern.children.iter().zip(order) {
            let part = self.facts.body.node(id).ok()?;
            let (argument, value) = payload.values.get(index)?;
            matched &= self.match_field(part, argument, value)?;
        }
        Some(matched)
    }
}
