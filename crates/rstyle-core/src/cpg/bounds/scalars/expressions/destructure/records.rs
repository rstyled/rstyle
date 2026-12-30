//! A field is selected by declaration identity and name. Initializer order,
//! pattern order and declaration order can all differ.

use super::super::projections::initializer_types;
use super::{Evaluator, MAX_FIELDS, Node, NodeKind, Scalar, TypeKind};
use crate::cpg::model::{DefinitionKind, RefStatus, TargetKind, TypeField};
use std::collections::{BTreeMap, BTreeSet};

/// How many levels of records one stored record may hold, itself included.
const MAX_NESTING: usize = 4;

/// The fields one stored record may still take, over all its levels together.
pub(in super::super) struct Allowance(usize);

impl Default for Allowance {
    fn default() -> Self {
        Self(MAX_FIELDS)
    }
}

impl Allowance {
    /// The budget of the outermost record built under this allowance.
    pub(in super::super) fn budget(&mut self) -> Budget<'_> {
        Budget {
            fields: &mut self.0,
            levels: MAX_NESTING,
        }
    }

    #[cfg(test)]
    pub(in super::super) fn left(&self) -> usize {
        self.0
    }
}

/// What a record about to be built may still take: the fields left to its whole stored
/// record, one count shared by every sibling and nested record, and the levels left here.
pub(in super::super) struct Budget<'r> {
    fields: &'r mut usize,
    levels: usize,
}

/// The evaluation depth and the budget of one record or field.
pub(in super::super) type Limits<'r> = (usize, Budget<'r>);

impl<'r> Budget<'r> {
    /// Reserve one record level of `width` fields before any of them is evaluated, named
    /// or stored. The result is the budget of the records nested in that level.
    pub(in super::super) fn enter(self, width: usize) -> Option<Budget<'r>> {
        let levels = self.levels.checked_sub(1)?;
        *self.fields = self.fields.checked_sub(width)?;
        Some(Budget {
            fields: self.fields,
            levels,
        })
    }

    /// The budget of one field of this level. Its siblings draw on the same count.
    pub(in super::super) fn share(&mut self) -> Budget<'_> {
        Budget {
            fields: &mut *self.fields,
            levels: self.levels,
        }
    }

    /// Charge a value that is kept as it is, such as a field taken from an update's base,
    /// for the records it holds. Its own place is reserved with the level that holds it.
    pub(in super::super) fn keep(&mut self, value: &Scalar) -> Option<()> {
        let Scalar::Record(inner) = value else {
            return Some(());
        };
        let mut nested = self.share().enter(inner.len())?;
        inner.values().try_for_each(|value| nested.keep(value))
    }
}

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

    pub(in super::super) fn product_fields(&self, subject: &Node) -> Option<&'a [TypeField]> {
        let record = self.record_shape(subject)?;
        (!record.overlay).then_some(record.fields)
    }

    /// A record stored whole, with an allowance of its own.
    pub(in super::super) fn stored_record(&self, node: &Node, depth: usize) -> Option<Scalar> {
        self.held_record(node, (depth, Allowance::default().budget()))
    }

    /// A product record construction under the budget of the record that holds it.
    pub(in super::super) fn held_record(
        &self,
        node: &Node,
        (depth, budget): Limits<'_>,
    ) -> Option<Scalar> {
        let record = self.record_shape(node)?;
        if !self.profile.record_locals
            || self.facts.ty(node)?.kind != TypeKind::Record
            || record.overlay
        {
            return None;
        }
        self.record_values(node, record, (depth, budget))
    }

    pub(in super::super) fn record_subject(&self, node: &Node, depth: usize) -> Option<Scalar> {
        let record = self.record_shape(node)?;
        self.record_values(node, record, (depth, Allowance::default().budget()))
    }

    fn record_values(
        &self,
        node: &Node,
        record: Record<'_>,
        (depth, budget): Limits<'_>,
    ) -> Option<Scalar> {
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
            let values = self.updated_within(node, record.fields, (depth, budget))?;
            return Some(Scalar::Record(values.into()));
        }
        if names.is_empty() {
            return None;
        }
        // The whole level is reserved before any of its fields is evaluated.
        let mut nested = budget.enter(names.len())?;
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
            let value = self.field_value(field, (depth.checked_sub(1)?, nested.share()))?;
            values.insert(name.clone(), value);
        }
        Some(Scalar::Record(values.into()))
    }

    /// A field's value: a primitive, or under the producer contract a disjoint
    /// product record constructed in its place, within the budget of its holder.
    pub(in super::super) fn field_value(
        &self,
        node: &Node,
        (depth, budget): Limits<'_>,
    ) -> Option<Scalar> {
        if node.kind != NodeKind::RecordConstruction {
            return self.value(node, depth);
        }
        if !self.profile.nested_records {
            return None;
        }
        self.held_record(node, (depth, budget))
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
