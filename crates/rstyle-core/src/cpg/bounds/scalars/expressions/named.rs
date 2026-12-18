//! Resolve constant reads by declaration identity, including bounds of patterns.

use super::{Evaluator, Kind, Node, Scalar, decode};
use crate::cpg::model::{Literal, RefStatus, TargetKind};

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn constant_literal(&self, node: &Node) -> Option<&'a Literal> {
        let reference = self.facts.reference(node)?;
        let target = reference.target.as_ref()?;
        if !self.profile.named_constants
            || node.value.is_some()
            || !node.modifiers.is_empty()
            || reference.status != RefStatus::Resolved
            || target.kind != TargetKind::Definition
            || reference.selected.is_some()
            || reference.dispatch.is_some()
            || reference.via.is_some()
            || reference.instance.is_some()
        {
            return None;
        }
        self.facts
            .tables
            .constant(target.id.as_deref()?, node.ty.as_deref()?)
    }

    pub(super) fn named(&self, node: &Node, kind: Kind) -> Option<Scalar> {
        let constant = self.constant_literal(node)?;
        if let Kind::Real(bits) = kind {
            if constant.kind != "float"
                || constant.items.is_some()
                || constant.fields.is_some()
                || constant.variant.is_some()
            {
                return None;
            }
            return super::reals::constant(constant.value.as_deref()?, bits);
        }
        decode(constant, kind)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{expression, profile};
    use super::super::{ExactValue, result};
    use crate::cpg::bounds::scalars::test_support::with_facts;
    use crate::cpg::model::Document;
    use serde_json::{Value, json};

    fn reference() -> Value {
        let mut doc = expression("add", 0, 4);
        let f = &mut doc["unit"]["functions"][1];
        f["nodes"][2]["kind"] = json!("identifier");
        f["nodes"][2]["value"] = Value::Null;
        f["refs"] = json!([{"node":"x","status":"resolved","target":{"kind":"definition","id":"def:LIMIT"}}]);
        doc
    }

    fn check(doc: Value, enabled: bool, expected: Option<i32>) {
        let mut contract = profile();
        contract.named_constants = enabled;
        let parsed: Document = serde_json::from_value(doc).unwrap();
        with_facts(&parsed, "top", |facts| {
            let want =
                expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
            assert_eq!(result(facts, &contract), want);
        });
    }

    #[test]
    fn only_exact_typed_constant_definitions_authorize_a_read() {
        check(reference(), true, Some(7));
        check(reference(), false, None);
        for (key, value) in [
            ("/values/0/type", json!("other")),
            ("/values/0/node", json!("x")),
            ("/values/0/value/value", json!("300")),
            ("/functions/1/refs/0/status", json!("dependent")),
            ("/functions/1/refs/0/target/kind", json!("symbol")),
            (
                "/functions/1/nodes/2/value",
                json!({"kind":"integer","value":"9"}),
            ),
        ] {
            let mut doc = reference();
            let unit = &mut doc["unit"];
            if key == "/values/0/node" {
                unit["values"][0]["node"] = value;
            } else {
                *unit.pointer_mut(key).unwrap() = value;
            }
            check(doc, true, None);
        }
    }

    #[test]
    fn duplicates_and_nonconstant_declarations_stay_unknown() {
        let mut doc = reference();
        let values = doc["unit"]["values"].as_array_mut().unwrap();
        values.push(values[0].clone());
        check(doc, true, None);
        let mut doc = reference();
        let defs = doc["unit"]["definitions"].as_array_mut().unwrap();
        defs.iter_mut().find(|d| d["id"] == "def:LIMIT").unwrap()["kind"] = json!("static");
        check(doc, true, None);
    }
}
