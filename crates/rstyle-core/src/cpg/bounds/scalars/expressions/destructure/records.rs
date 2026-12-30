//! A field is selected by declaration identity and name. Initializer order,
//! pattern order and declaration order can all differ.

use super::super::projections::initializer_types;
use super::{Evaluator, MAX_FIELDS, Node, NodeKind, Scalar, TypeKind};
use crate::cpg::model::{DefinitionKind, RefStatus, TargetKind, TypeField};
use std::collections::{BTreeMap, BTreeSet};

struct Record<'a> {
    fields: &'a [TypeField],
    target: (TargetKind, &'a str),
    overlay: bool,
}

impl<'a> Evaluator<'_, '_, 'a> {
    fn record_shape(&self, node: &Node) -> Option<Record<'a>> {
        let roles = self.profile.field_patterns.as_ref()?;
        let ty = self.facts.ty(node)?;
        if !ty.modifiers.is_empty() {
            return None;
        }
        let owner = self.facts.tables.type_without_destructor(ty)?;
        match ty.kind {
            TypeKind::Record => {
                let identity = owner.extensions.get(&roles.identity)?;
                let kind = identity.get(&roles.kind)?.as_str()?;
                let overlay = kind == roles.overlay;
                if overlay == (kind == roles.product) {
                    return None;
                }
                Some(Record {
                    fields: ty.fields.as_deref()?,
                    target: (TargetKind::Definition, &owner.id),
                    overlay,
                })
            }
            TypeKind::Sum => {
                // The initializer has no variant reference. Only a singleton
                // declaration determines its variant without guessing.
                let [variant] = ty.variants.as_deref()? else {
                    return None;
                };
                let id = variant.definition.as_deref()?;
                let member = self.facts.tables.definition(id).ok()?;
                self.sum_member(owner, member)?;
                if variant.shape.as_deref()? != "record" || member.kind != DefinitionKind::Variant {
                    return None;
                }
                Some(Record {
                    fields: variant.fields.as_deref()?,
                    target: (TargetKind::Variant, id),
                    overlay: false,
                })
            }
            _ => None,
        }
    }

    pub(super) fn product_fields(&self, subject: &Node) -> Option<&'a [TypeField]> {
        let record = self.record_shape(subject)?;
        (!record.overlay).then_some(record.fields)
    }

    pub(in super::super) fn stored_record(&self, node: &Node, depth: usize) -> Option<Scalar> {
        let record = self.record_shape(node)?;
        if !self.profile.record_locals
            || self.facts.ty(node)?.kind != TypeKind::Record
            || record.overlay
        {
            return None;
        }
        self.record_values(node, record, depth)
    }

    pub(in super::super) fn record_subject(&self, node: &Node, depth: usize) -> Option<Scalar> {
        self.record_values(node, self.record_shape(node)?, depth)
    }

    fn record_values(&self, node: &Node, record: Record<'_>, depth: usize) -> Option<Scalar> {
        let names = node.members.as_deref()?;
        if node.kind != NodeKind::RecordConstruction
            || !self.plain(node)
            || record.fields.len() > MAX_FIELDS
        {
            return None;
        }
        if names.len() != node.children.len() {
            if record.overlay {
                return None;
            }
            let values = self.updated_fields(node, record.fields, depth)?;
            return Some(Scalar::Record(values.into()));
        }
        if names.is_empty() {
            return None;
        }
        let types = if record.overlay {
            let [active] = names else { return None };
            let mut fields = record.fields.iter().filter(|f| &f.name == active);
            let field = fields.next()?;
            if field.embedded || active.is_empty() || fields.next().is_some() {
                return None;
            }
            vec![&field.ty]
        } else {
            initializer_types(record.fields, names)?
        };

        let mut values = BTreeMap::new();
        for ((id, name), expected) in node.children.iter().zip(names).zip(types) {
            let field = self.facts.body.node(id).ok()?;
            if field.ty.as_ref()? != expected {
                return None;
            }
            values.insert(name.clone(), self.value(field, depth.checked_sub(1)?)?);
        }
        Some(Scalar::Record(values.into()))
    }

    fn record_target(&self, pattern: &Node, expected: (TargetKind, &str)) -> Option<()> {
        let reference = self.facts.reference(pattern)?;
        let target = reference.target.as_ref()?;
        (pattern.kind == NodeKind::PatternConstructor
            && pattern.members.is_none()
            && !pattern.synthetic
            && pattern.modifiers.is_empty()
            && pattern.definition.is_none()
            && pattern.label.is_none()
            && pattern.value.is_none()
            && !self.facts.adjusted_of(pattern)
            && reference.status == RefStatus::Resolved
            && reference.dispatch.is_none()
            && reference.selected.is_none()
            && reference.via.is_none()
            && reference.instance.is_none()
            && reference.closure.is_none()
            && target.kind == expected.0
            && target.id.as_deref()? == expected.1)
            .then_some(())
    }

    pub(in super::super) fn record_members(
        &self,
        pattern: &Node,
        subject: &Node,
        width: usize,
    ) -> Option<&'a [serde_json::Value]> {
        let record = self.record_shape(subject)?;
        self.record_target(pattern, record.target)?;
        let roles = self.field_observation(pattern)?;
        let members = roles.get("members")?.as_array()?;
        let rest = roles.get("rest")?.as_bool()?;
        if roles.len() != 2
            || pattern.children.len() != members.len()
            || members.len() > width
            || !rest && members.len() != width
            || record.overlay && (rest || members.len() != 1)
        {
            return None;
        }
        Some(members)
    }

    pub(in super::super) fn match_record(
        &mut self,
        pattern: &Node,
        subject: &Node,
        values: &BTreeMap<String, Scalar>,
    ) -> Option<bool> {
        if pattern.ty != subject.ty {
            return None;
        }
        if pattern.kind == NodeKind::PatternWildcard
            && pattern.children.is_empty()
            && self.plain(pattern)
        {
            return Some(true);
        }
        let members = self.record_members(pattern, subject, values.len())?;
        let mut seen = BTreeSet::new();
        let mut matched = true;
        for (id, name) in pattern.children.iter().zip(members) {
            let name = name.as_str()?;
            if !seen.insert(name) {
                return None;
            }
            let index = subject.members.as_ref()?.iter().position(|s| s == name)?;
            let field = self.facts.body.child(subject, index).ok()?;
            let part = self.facts.body.node(id).ok()?;
            let value = values.get(name)?;
            matched &= self.match_field(part, field, value)?;
        }
        Some(matched)
    }
}
