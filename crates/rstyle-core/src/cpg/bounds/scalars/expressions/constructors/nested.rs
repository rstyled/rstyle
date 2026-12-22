//! Closed library sums with either an empty constructor or one tuple argument.
//! A mismatch requires two distinct, certified declarations.

use super::{Evaluator, Node, NodeKind, Scalar, TargetKind, Type, TypeKind};

#[derive(PartialEq, Eq)]
struct Tag<'a> {
    constructor: &'a str,
    variant: &'a str,
}

pub(in super::super) struct Nested<'a> {
    tag: Tag<'a>,
    data: Option<(&'a Node, Vec<Scalar>)>,
}

impl<'a> Evaluator<'_, '_, 'a> {
    pub(in super::super) fn standard_tuple(&self, node: &Node) -> bool {
        let Some([argument]) = self
            .library_sum(node)
            .and_then(|sum| sum.arguments.as_deref())
        else {
            return false;
        };
        self.profile.tuple_patterns
            && self.profile.tuple_payloads.is_some()
            && self
                .facts
                .type_of(argument)
                .is_some_and(|ty| ty.kind == TypeKind::Tuple)
    }

    // Constructor paths and full tuple patterns have no competing literal
    // or field observation. A row here would require another interpretation.
    fn unobserved_pattern(&self, node: &Node) -> bool {
        self.profile
            .node_observations
            .as_ref()
            .and_then(|roles| {
                self.facts
                    .body
                    .function
                    .extensions
                    .as_ref()?
                    .get(&roles.extension)
            })
            .is_none_or(|table| table.is_object() && table.get(&node.id).is_none())
    }

    fn nested_tag(&self, node: &Node, sum: &Type, occupied: bool) -> Option<Tag<'a>> {
        let roles = self.profile.constructors.as_ref()?;
        let kinds = self.profile.tuple_payloads.as_ref()?;
        let ctor = self.resolved_target(node, TargetKind::Constructor, None)?;
        let identity = ctor.extensions.get(&roles.identity)?;
        let expected = if occupied {
            &kinds.occupied
        } else {
            &kinds.empty
        };
        if kinds.empty == kinds.occupied || identity.get(&kinds.kind)?.as_str()? != expected {
            return None;
        }
        Some(Tag {
            constructor: &ctor.id,
            variant: self.variant_identity(node, sum, TargetKind::Constructor)?,
        })
    }

    pub(in super::super) fn nested_subject(
        &self,
        subject: &Node,
        depth: usize,
    ) -> Option<Nested<'a>> {
        let sum = self.library_sum(subject)?;
        match (subject.kind, subject.children.as_slice()) {
            (NodeKind::Identifier, []) => Some(Nested {
                tag: self.nested_tag(subject, sum, false)?,
                data: None,
            }),
            (NodeKind::Call, [name, _]) => {
                let reference = self.facts.reference(subject)?;
                if reference.arguments.is_some()
                    || reference.signature.is_some()
                    || reference.drives.is_some()
                    || reference.calls_back.as_ref()?.runs.is_some()
                {
                    return None;
                }
                let name = self.facts.body.node(name).ok()?;
                let tag = self.nested_tag(name, sum, true)?;
                let (_, input) = self.payload_argument(subject, sum)?;
                let Scalar::Tuple(values) = self.scrutinee(input, depth.checked_sub(1)?)? else {
                    return None;
                };
                Some(Nested {
                    tag,
                    data: Some((input, values)),
                })
            }
            _ => None,
        }
    }

    pub(in super::super) fn match_nested(
        &mut self,
        pattern: &Node,
        subject: &Node,
        actual: &Nested<'_>,
    ) -> Option<bool> {
        if pattern.ty != subject.ty
            || pattern.members.is_some()
            || !self.unobserved_pattern(pattern)
        {
            return None;
        }
        let sum = self.facts.ty(subject)?;
        let tuple = match (pattern.kind, pattern.children.as_slice()) {
            (NodeKind::PatternWildcard, []) if self.plain(pattern) => return Some(true),
            (NodeKind::PatternLiteral, []) => None,
            (NodeKind::PatternConstructor, [id]) => {
                let inner = self.facts.body.node(id).ok()?;
                if inner.kind != NodeKind::PatternTuple
                    || !self.plain(inner)
                    || !self.unobserved_pattern(inner)
                    || sum.arguments.as_deref()? != std::slice::from_ref(inner.ty.as_ref()?)
                    || self.facts.ty(inner)?.items.as_ref()?.len() != inner.children.len()
                {
                    return None;
                }
                Some(inner)
            }
            _ => return None,
        };
        let expected = self.nested_tag(pattern, sum, tuple.is_some())?;
        if tuple.is_some() != actual.data.is_some() {
            return (expected.constructor != actual.tag.constructor
                && expected.variant != actual.tag.variant)
                .then_some(false);
        }
        if expected != actual.tag {
            return None;
        }
        match (&actual.data, tuple) {
            (None, None) => Some(true),
            (Some((input, values)), Some(tuple)) => self.nested_fields(tuple, input, values),
            _ => None,
        }
    }

    fn nested_fields(&mut self, tuple: &Node, input: &Node, values: &[Scalar]) -> Option<bool> {
        if tuple.ty != input.ty
            || tuple.children.len() != values.len()
            || input.children.len() != values.len()
        {
            return None;
        }
        let mut matched = true;
        for ((id, arg), value) in tuple.children.iter().zip(&input.children).zip(values) {
            let part = self.facts.body.node(id).ok()?;
            let field = self.facts.body.node(arg).ok()?;
            if part.ty != field.ty {
                return None;
            }
            if part.kind == NodeKind::PatternBinding {
                if !part.children.is_empty() || !self.plain(part) {
                    return None;
                }
                self.bind(part, value.clone())?;
            } else {
                matched &= self.slot(part, field, value)?;
            }
        }
        Some(matched)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::with_pair;
    use super::Scalar;

    #[test]
    fn an_incomplete_payload_cannot_publish_even_its_first_binding() {
        with_pair(|eval| {
            let pattern = eval.facts.body.node("pair.pattern").unwrap();
            let input = eval.facts.body.node("payload").unwrap();
            let values = [Scalar::Int(1), Scalar::Int(4)];
            assert_eq!(eval.nested_fields(pattern, input, &values[..1]), None);
            assert!(eval.locals.is_empty());
            assert_eq!(eval.nested_fields(pattern, input, &values), Some(true));
            assert!(matches!(eval.locals.get("a"), Some(Scalar::Int(1))));
            assert!(matches!(eval.locals.get("b"), Some(Scalar::Int(4))));
        });
    }
}
