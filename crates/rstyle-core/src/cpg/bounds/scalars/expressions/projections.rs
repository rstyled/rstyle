//! Direct projections of closed aggregates. Every element must be safe to evaluate,
//! including those discarded by the projection.

mod records;

pub(super) use records::initializer_types;

use super::{Evaluator, Kind, Node, NodeKind, Scalar, TypeKind};

impl Evaluator<'_, '_, '_> {
    pub(super) fn projection(&self, node: &Node, depth: usize) -> Option<Scalar> {
        let base = self.facts.body.node(node.children.first()?).ok()?;
        if base.kind == NodeKind::Identifier && node.kind == NodeKind::FieldAccess {
            return self.local_field(node, base);
        }
        if self.facts.adjusted_of(base)
            || self.facts.reference(base).is_some()
            || base.synthetic
            || base.label.is_some()
            || base.definition.is_some()
            || !base.modifiers.is_empty()
            || !node.modifiers.is_empty()
        {
            return None;
        }

        let roles = &self.profile.projections;
        match (node.kind, base.kind, node.children.as_slice()) {
            (NodeKind::FieldAccess, NodeKind::RecordConstruction, [_])
                if roles.contains("record_field") =>
            {
                self.record_field(node, base, depth)
            }
            (NodeKind::FieldAccess, NodeKind::Tuple, [_]) if roles.contains("tuple_field") => {
                let ty = self.facts.ty(base)?;
                let items = ty.items.as_deref()?;
                let field = usize::try_from(node.member_index?).ok()?;
                if ty.kind != TypeKind::Tuple
                    || items.len() != base.children.len()
                    || items.get(field)? != node.ty.as_ref()?
                {
                    return None;
                }
                self.selected(base, items.iter(), field, depth)
            }
            (NodeKind::IndexAccess, NodeKind::Array, [_, index])
                if roles.contains("array_index") =>
            {
                let index = self.facts.body.node(index).ok()?;
                self.array_element(node, base, index, depth)
            }
            _ => None,
        }
    }

    fn local_field(&self, node: &Node, base: &Node) -> Option<Scalar> {
        if node.children.len() != 1 || !self.plain(node) {
            return None;
        }
        let index = usize::try_from(node.member_index?).ok()?;
        let ty = self.facts.ty(base)?;
        let roles = &self.profile.projections;
        match ty.kind {
            TypeKind::Tuple if roles.contains("tuple_field") => {
                if node.member.as_ref()? != &index.to_string()
                    || ty.items.as_ref()?.get(index)? != node.ty.as_ref()?
                {
                    return None;
                }
                self.tuple_local(base)?.get(index).cloned()
            }
            TypeKind::Record if self.profile.record_locals && roles.contains("record_field") => {
                let field = ty.fields.as_ref()?.get(index)?;
                if node.member.as_ref()? != &field.name || node.ty.as_ref()? != &field.ty {
                    return None;
                }
                let Scalar::Record(values) = self.aggregate_local(base)? else {
                    return None;
                };
                values.get(&field.name).cloned()
            }
            _ => None,
        }
    }

    fn array_element(
        &self,
        node: &Node,
        base: &Node,
        index: &Node,
        depth: usize,
    ) -> Option<Scalar> {
        let ty = self.facts.ty(base)?;
        let element = ty.element.as_ref()?;
        let length = ty.length?;
        if ty.kind != TypeKind::Sequence
            || ty.fixed != Some(true)
            || element != node.ty.as_ref()?
            || !matches!(self.kind(index)?, Kind::Int(_))
        {
            return None;
        }
        let Scalar::Int(offset) = self.value(index, depth)? else {
            return None;
        };
        let offset = u64::try_from(offset).ok()?;
        if offset >= length {
            return None;
        }

        // The repeat form stores a single initializer regardless of the logical length.
        let position = if u64::try_from(base.children.len()).ok()? == length {
            usize::try_from(offset).ok()?
        } else if base.children.len() == 1 && self.profile.projections.contains("array_repeat") {
            0
        } else {
            return None;
        };
        self.selected(base, std::iter::repeat(element), position, depth)
    }

    fn selected<'a>(
        &self,
        base: &Node,
        types: impl Iterator<Item = &'a String>,
        position: usize,
        depth: usize,
    ) -> Option<Scalar> {
        let depth = depth.checked_sub(1)?;
        let mut selected = None;
        for (i, (id, expected)) in base.children.iter().zip(types).enumerate() {
            let child = self.facts.body.node(id).ok()?;
            if child.ty.as_ref()? != expected {
                return None;
            }
            let value = self.value(child, depth)?;
            if i == position {
                selected = Some(value);
            }
        }
        selected
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{expression, profile};
    use super::super::{ExactValue, result};
    use crate::cpg::bounds::scalars::test_support::with_facts;
    use crate::cpg::model::Document;
    use serde_json::{Value, json};

    pub(super) fn aggregate(kind: &str, children: &[&str]) -> Value {
        let mut doc = expression("add", 4, 7);
        let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
        nodes.retain(|node| node["id"] != "y" || children.contains(&"y"));
        nodes.push(json!({
            "id":"base", "kind":kind, "children":children, "type":"pair",
            "original_kind":"aggregate", "provenance":{"origin":"source"}
        }));
        doc
    }

    fn tuple(field: u32) -> Value {
        let mut doc = aggregate("tuple", &["x", "y"]);
        let unit = &mut doc["unit"];
        let number = unit["types"][1]["id"].clone();
        unit["types"].as_array_mut().unwrap().push(json!({
            "id":"pair", "spelling":"pair", "kind":"tuple", "items":[number, number]
        }));
        unit["functions"][1]["nodes"][1] = json!({
            "id":"sum", "kind":"field_access", "children":["base"], "type":number,
            "original_kind":"read", "member_index":field, "provenance":{"origin":"source"}
        });
        doc
    }

    fn array(index: i32, length: u64, children: &[&str]) -> Value {
        let mut doc = aggregate("array", children);
        let unit = &mut doc["unit"];
        let number = unit["types"][1]["id"].clone();
        unit["types"].as_array_mut().unwrap().push(json!({
            "id":"pair", "spelling":"array", "kind":"sequence", "element":number,
            "length":length, "fixed":true
        }));
        let nodes = unit["functions"][1]["nodes"].as_array_mut().unwrap();
        nodes[1] = json!({
            "id":"sum", "kind":"index_access", "children":["base","index"], "type":number,
            "original_kind":"read", "provenance":{"origin":"source"}
        });
        nodes.push(json!({
            "id":"index", "kind":"literal", "children":[], "type":number,
            "value":{"kind":"integer","value":index.to_string()},
            "original_kind":"value", "provenance":{"origin":"source"}
        }));
        doc
    }

    pub(super) fn check(doc: Value, roles: &[&str], expected: Option<i32>) {
        let parsed: Document = serde_json::from_value(doc).unwrap();
        let mut contract = profile();
        contract.projections = roles.iter().map(|role| (*role).to_owned()).collect();
        with_facts(&parsed, "top", |facts| {
            let want =
                expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
            assert_eq!(result(facts, &contract), want);
        });
    }

    #[test]
    fn tuple_fields_require_a_typed_position_and_a_closed_initializer() {
        let roles = &["tuple_field"];
        check(tuple(1), roles, Some(7));
        check(tuple(1), &[], None);
        check(tuple(2), roles, None);
        let mut invalid = tuple(0);
        invalid["unit"]["functions"][1]["nodes"][3]["value"]["value"] = json!("128");
        check(invalid, roles, None);
    }

    #[test]
    fn implicit_adjustments_and_inconsistent_element_types_are_unknown() {
        let mut adjusted = tuple(0);
        adjusted["unit"]["functions"][1]["nodes"][4]["adjustments"] = json!([{"kind":"deref"}]);
        check(adjusted, &["tuple_field"], None);
        let mut wrong_type = array(1, 2, &["x", "y"]);
        wrong_type["unit"]["functions"][1]["nodes"][2]["type"] = json!("pair");
        check(wrong_type, &["array_index"], None);
    }

    #[test]
    fn array_reads_require_dense_elements_and_an_in_bounds_index() {
        let roles = &["array_index"];
        let elements = &["x", "y"];
        check(array(0, 2, elements), roles, Some(4));
        check(array(1, 2, elements), roles, Some(7));
        check(array(-1, 2, elements), roles, None);
        check(array(2, 2, elements), roles, None);
        check(array(0, 3, elements), roles, None);
        check(array(0, 2, elements), &[], None);
    }

    #[test]
    fn repeated_elements_require_an_explicit_contract_and_respect_length() {
        let roles = &["array_index", "array_repeat"];
        check(array(2, 3, &["x"]), roles, Some(4));
        check(array(2, 3, &["x"]), &["array_index"], None);
        check(array(2, 3, &["x"]), &["array_repeat"], None);
        check(array(3, 3, &["x"]), roles, None);
        check(array(0, 0, &["x"]), roles, None);
    }
}
