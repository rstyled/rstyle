//! Declared field order and initializer order can differ. Match both by name,
//! then evaluate every initializer in source order, even the discarded ones.

use super::{Evaluator, Node, Scalar, TypeKind};
use crate::cpg::model::{DefinitionKind, TypeField};
use std::collections::BTreeMap;

impl Evaluator<'_, '_, '_> {
    pub(super) fn record_field(&self, read: &Node, base: &Node, depth: usize) -> Option<Scalar> {
        let ty = self.facts.ty(base)?;
        let definition = self
            .facts
            .tables
            .definition(ty.definition.as_deref()?)
            .ok()?;
        if ty.kind != TypeKind::Record
            || !ty.modifiers.is_empty()
            || definition.kind != DefinitionKind::Type
            || definition.destructor
            || base.value.is_some()
        {
            return None;
        }

        let fields = ty.fields.as_deref()?;
        let names = base.members.as_deref()?;
        let index = usize::try_from(read.member_index?).ok()?;
        let field = fields.get(index)?;
        if names.len() != base.children.len()
            || read.member.as_ref()? != &field.name
            || read.ty.as_ref()? != &field.ty
        {
            return None;
        }
        let types = initializer_types(fields, names)?;
        let position = names.iter().position(|name| name == &field.name)?;
        self.selected(base.children.iter().zip(types), position, depth)
    }
}

pub(in crate::cpg::bounds::scalars::expressions) fn initializer_types<'a>(
    fields: &'a [TypeField],
    names: &[String],
) -> Option<Vec<&'a String>> {
    if fields.len() != names.len() || fields.iter().any(|f| f.embedded || f.name.is_empty()) {
        return None;
    }
    let mut unused: BTreeMap<_, _> = fields.iter().map(|f| (&f.name, &f.ty)).collect();
    // Each declared field must be initialized exactly once. A duplicate name
    // in either list leaves too few distinct entries for all removals.
    names.iter().map(|name| unused.remove(name)).collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{aggregate, check};
    use serde_json::{Value, json};

    fn record() -> Value {
        let mut doc = aggregate("record_construction", &["x", "y"]);
        let unit = &mut doc["unit"];
        let number = unit["types"][1]["id"].clone();
        unit["definitions"].as_array_mut().unwrap().push(json!({
            "id":"point", "name":"Point", "kind":"type", "scope":"unit", "stable_identity":"point"
        }));
        unit["types"].as_array_mut().unwrap().push(json!({
            "id":"pair", "spelling":"Point", "kind":"record", "definition":"point",
            "fields":[{"name":"a","type":number},{"name":"b","type":number}]
        }));
        let nodes = &mut unit["functions"][1]["nodes"];
        nodes[1] = json!({
            "id":"sum", "kind":"field_access", "children":["base"], "type":number,
            "original_kind":"read", "member_index":0, "member":"a", "provenance":{"origin":"source"}
        });
        nodes[4]["members"] = json!(["b", "a"]);
        doc
    }

    #[test]
    fn member_identity_takes_precedence_over_initializer_position() {
        check(record(), &["record_field"], Some(7));
        check(record(), &[], None);
        let mut doc = record();
        doc["unit"]["functions"][1]["nodes"][1]["member_index"] = json!(1);
        check(doc, &["record_field"], None);
    }

    #[test]
    fn fields_must_form_a_total_unambiguous_mapping() {
        for names in [json!(["a"]), json!(["z", "a"]), json!(["a", "a"])] {
            let mut doc = record();
            doc["unit"]["functions"][1]["nodes"][4]["members"] = names;
            check(doc, &["record_field"], None);
        }
    }

    #[test]
    fn duplicate_declarations_and_inconsistent_field_types_are_unknown() {
        for (key, value) in [("name", json!("a")), ("type", json!("pair"))] {
            let mut doc = record();
            let ty = doc["unit"]["types"]
                .as_array_mut()
                .unwrap()
                .last_mut()
                .unwrap();
            ty["fields"][1][key] = value;
            check(doc, &["record_field"], None);
        }
        let mut doc = record();
        doc["unit"]["functions"][1]["nodes"][1]["member"] = json!("b");
        check(doc, &["record_field"], None);
    }

    #[test]
    fn discarded_work_must_be_known_and_free_of_destructors() {
        let mut doc = record();
        doc["unit"]["definitions"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap()["destructor"] = json!(true);
        check(doc, &["record_field"], None);
        let mut doc = record();
        doc["unit"]["functions"][1]["nodes"][2]["value"]["value"] = json!("128");
        check(doc, &["record_field"], None);
    }

    #[test]
    fn even_an_unread_field_needs_a_declared_unambiguous_owner_and_layout() {
        for (path, bad) in [
            ("/definition", json!("missing")),
            ("/fields/1/name", json!("")),
        ] {
            let mut doc = record();
            let ty = doc["unit"]["types"]
                .as_array_mut()
                .unwrap()
                .last_mut()
                .unwrap();
            *ty.pointer_mut(path).unwrap() = bad;
            check(doc, &["record_field"], None);
        }
    }
}
