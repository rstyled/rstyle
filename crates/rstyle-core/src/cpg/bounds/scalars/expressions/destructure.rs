//! Local destructuring evaluates the whole initializer before installing
//! scalar bindings. Positional gaps have explicit compiler evidence.

mod products;
mod records;

pub(super) use products::Payload;

use super::{Evaluator, Node, NodeKind, Scalar, TypeKind};

const MAX_FIELDS: usize = 32;

impl Evaluator<'_, '_, '_> {
    pub(super) fn destructure(&mut self, pattern: &Node, init: &Node, depth: usize) -> Option<()> {
        self.profile.field_patterns.as_ref()?;
        if !self.profile.ordered_patterns || pattern.children.len() > MAX_FIELDS {
            return None;
        }
        if pattern.kind == NodeKind::PatternConstructor && init.kind == NodeKind::Call {
            let payload = self.closed_product(init, depth)?;
            return self.match_product(pattern, init, &payload)?.then_some(());
        }
        self.aggregate_bindings(pattern, init, depth)
    }

    fn aggregate_bindings(&mut self, pattern: &Node, init: &Node, depth: usize) -> Option<()> {
        if pattern.kind == NodeKind::PatternTuple && self.plain(pattern) {
            return self.tuple_bindings(pattern, init, depth);
        }
        if !self.plain(init) {
            return None;
        }
        match (pattern.kind, init.kind) {
            (NodeKind::PatternConstructor, NodeKind::RecordConstruction) => {
                let Scalar::Record(items) = self.record_subject(init, depth)? else {
                    return None;
                };
                self.match_record(pattern, init, &items)?.then_some(())
            }
            (NodeKind::PatternSequence, NodeKind::Array) if self.plain(pattern) => {
                self.sequence_bindings(pattern, init, depth)
            }
            _ => None,
        }
    }

    fn tuple_bindings(&mut self, pattern: &Node, init: &Node, depth: usize) -> Option<()> {
        let items = match init.kind {
            NodeKind::Tuple => {
                let Scalar::Tuple(items) = self.scrutinee(init, depth)? else {
                    return None;
                };
                items
            }
            NodeKind::Identifier => self.tuple_local(init)?,
            _ => return None,
        };
        let gap = match self.optional_fields(pattern)? {
            Some(fields) if fields.len() == 1 => {
                usize::try_from(fields.get("rest_index")?.as_u64()?).ok()?
            }
            None if init.kind == NodeKind::Identifier && pattern.children.len() == items.len() => {
                items.len()
            }
            _ => return None,
        };
        let parts = self.facts.body.children(pattern).ok()?;
        let types = self.facts.ty(init)?.items.as_deref()?;
        let fields: Vec<_> = types.iter().zip(items).collect();
        self.positional(&parts, gap, &fields)
    }

    fn sequence_bindings(&mut self, pattern: &Node, init: &Node, depth: usize) -> Option<()> {
        let role = &self.profile.field_patterns.as_ref()?.sequence_rest;
        let ty = self.facts.ty(init)?;
        let element = ty.element.as_ref()?;
        let width = init.children.len();
        if ty.kind != TypeKind::Sequence
            || ty.fixed != Some(true)
            || ty.length? != u64::try_from(width).ok()?
            || width > MAX_FIELDS
        {
            return None;
        }

        let mut parts = self.facts.body.children(pattern).ok()?;
        let gap = parts
            .iter()
            .position(|node| matches!(node.modifiers.as_slice(), [tag] if tag == role))?;
        let rest = parts.remove(gap);
        let remainder = self.facts.ty(rest)?;
        if rest.kind != NodeKind::PatternWildcard
            || !rest.children.is_empty()
            || rest.synthetic
            || self.facts.adjusted_of(rest)
            || self.facts.reference(rest).is_some()
            || rest.value.is_some()
            || rest.definition.is_some()
            || remainder.kind != TypeKind::Sequence
            || remainder.fixed != Some(true)
            || remainder.element.as_ref()? != element
            || remainder.length? != u64::try_from(width.checked_sub(parts.len())?).ok()?
        {
            return None;
        }

        let mut items = Vec::new();
        for id in &init.children {
            let field = self.facts.body.node(id).ok()?;
            if field.ty.as_ref()? != element {
                return None;
            }
            items.push((element, self.value(field, depth.checked_sub(1)?)?));
        }
        self.positional(&parts, gap, &items)
    }

    fn positional(
        &mut self,
        parts: &[&Node],
        gap: usize,
        items: &[(&String, Scalar)],
    ) -> Option<()> {
        let skipped = items.len().checked_sub(parts.len())?;
        if gap > parts.len() {
            return None;
        }
        for (index, part) in parts.iter().enumerate() {
            let offset = if index < gap { index } else { index + skipped };
            let (ty, value) = items.get(offset)?;
            if part.ty.as_ref()? != *ty {
                return None;
            }
            self.bind_part(part, value)?;
        }
        Some(())
    }

    fn match_field(&mut self, part: &Node, field: &Node, value: &Scalar) -> Option<bool> {
        if part.ty != field.ty {
            return None;
        }
        if matches!(part.kind, NodeKind::PatternLiteral | NodeKind::PatternRange) {
            return self.accepts(part, field, value);
        }
        self.bind_part(part, value)?;
        Some(true)
    }

    fn bind_part(&mut self, part: &Node, value: &Scalar) -> Option<()> {
        if !part.children.is_empty() || !self.plain(part) {
            return None;
        }
        self.kind(part)?;
        match part.kind {
            NodeKind::PatternBinding => self.bind(part, value.clone()),
            NodeKind::PatternWildcard => Some(()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
