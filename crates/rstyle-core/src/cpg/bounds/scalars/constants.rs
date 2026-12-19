use super::{DefinitionKind, Literal, Node, NodeKind, RefStatus, Scalar, Walk};

/// Exact binary payloads use two hexadecimal digits per byte. Bound allocations
/// before decoding and reject sign characters accepted by integer parsers.
pub(super) fn exact_bytes(entry: &serde_json::Value) -> Option<Vec<u8>> {
    if entry.get("kind")?.as_str()? != "string" {
        return None;
    }
    let hex = entry.get("bytes")?.as_str()?;
    if hex.len() > 8192
        || !hex.len().is_multiple_of(2)
        || !hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect()
}

impl Walk<'_, '_, '_> {
    pub(super) fn literal(&self, node: &Node, value: &Literal) -> Option<Scalar> {
        match value.kind.as_str() {
            "integer" => Some(Scalar::Int(value.value.as_deref()?.parse().ok()?)),
            "float" => self.floating_literal(node, value.value.as_deref()?),
            "bool" => Some(Scalar::Bool(value.value.as_deref()?.parse().ok()?)),
            "char" => {
                let mut chars = value.value.as_deref()?.chars();
                let rune = chars.next()?;
                chars
                    .next()
                    .is_none()
                    .then_some(Scalar::Int(i128::from(u32::from(rune))))
            }
            "string" => Some(Scalar::Text(self.bytes(node, value)?)),
            _ => None,
        }
    }

    fn bytes(&self, node: &Node, value: &Literal) -> Option<Vec<u8>> {
        // A lossy frontend may already have substituted a replacement character.
        // Only a lossless payload permits a byte comparison or an index.
        if let Some(text) = &value.value
            && !text.contains('\u{fffd}')
            && text.len() <= 4096
        {
            return Some(text.as_bytes().to_vec());
        }
        let entries = self.facts.tables.extension(&self.profile.byte_constants)?;
        exact_bytes(entries.get(&node.id)?)
    }

    /// A known numeric value does not by itself establish that evaluating its operands
    /// cannot modify local storage. Restrict this shortcut to primitive constant trees.
    pub(super) fn constant_tree(&mut self, node: &Node, depth: usize) -> bool {
        if self.enter(node, depth).is_none() {
            return false;
        }
        match node.kind {
            NodeKind::Identifier => {
                self.facts
                    .reference(node)
                    .is_some_and(|r| r.status == RefStatus::Resolved)
                    && self
                        .facts
                        .resolved(node)
                        .is_some_and(|(_, def)| def.kind == DefinitionKind::Constant)
            }
            NodeKind::Literal => node.children.is_empty(),
            NodeKind::Operator | NodeKind::Cast if self.facts.reference(node).is_none() => {
                node.children.iter().all(|id| {
                    self.facts
                        .body
                        .node(id)
                        .is_ok_and(|n| self.constant_tree(n, depth + 1))
                })
            }
            NodeKind::Call if self.constant_builtin(node) => node.children[1..].iter().all(|id| {
                self.facts
                    .body
                    .node(id)
                    .is_ok_and(|n| self.constant_tree(n, depth + 1))
            }),
            _ => false,
        }
    }

    fn constant_builtin(&self, node: &Node) -> bool {
        let Some(callee) = self.child(node, 0) else {
            return false;
        };
        let Some(reference) = self.facts.reference(node) else {
            return false;
        };
        let Some((_, def)) = self.facts.resolved(node) else {
            return false;
        };
        let Some(op) = def.operation.as_deref() else {
            return false;
        };
        let arity = if op == self.profile.complex_value {
            2
        } else if op == self.profile.real_component || op == self.profile.imaginary_component {
            1
        } else {
            return false;
        };
        reference.status == RefStatus::Resolved
            && reference.dispatch == Some(crate::cpg::model::Dispatch::Builtin)
            && def.standard
            && def.kind == DefinitionKind::Function
            && node.children.len() == 1 + arity
            && callee.kind == NodeKind::Identifier
            && callee.children.is_empty()
            && self
                .facts
                .resolved(callee)
                .is_some_and(|(_, target)| target.id == def.id)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{node, with_capture, with_walk};
    use super::*;

    const SCALARS: &str = crate::cpg::test_captures::SCALARS;

    #[test]
    fn a_literal_requires_a_known_kind_and_a_remaining_walk_budget() {
        with_walk(SCALARS, "twice", |walk| {
            let n = node(walk, NodeKind::Literal, 0);
            let mut literal = n.value.clone().unwrap();
            assert_eq!(walk.literal(n, &literal), Some(Scalar::Int(2)));
            literal.kind = "unsupported".into();
            assert_eq!(walk.literal(n, &literal), None);
            walk.remaining = 1;
            assert!(walk.constant_tree(n, 0));
            assert!(!walk.constant_tree(n, 0));
        });
    }

    #[test]
    fn a_folded_complex_call_needs_a_resolved_builtin_and_constant_arguments() {
        let capture = crate::cpg::test_captures::VALUES;
        with_capture(capture, "explicitComplex", |walk| {
            let call = node(walk, NodeKind::Call, 0);
            assert!(walk.constant_tree(call, 0));
            let real = node(walk, NodeKind::Call, 1);
            assert!(walk.constant_builtin(real));
            assert!(!walk.constant_tree(real, 0));

            let mut truncated = call.clone();
            truncated.children.clear();
            assert!(!walk.constant_tree(&truncated, 0));

            let mut unbound = call.clone();
            unbound.id = "missing-reference".into();
            assert!(!walk.constant_tree(&unbound, 0));
        });
    }

    #[test]
    fn indirect_calls_user_functions_and_copy_are_not_constant_builtins() {
        for name in ["receiver", "mapAlias", "bytesCopied"] {
            with_walk(SCALARS, name, |walk| {
                let call = node(walk, NodeKind::Call, 0);
                assert!(!walk.constant_tree(call, 0), "{name}");
            });
        }
    }
}
