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
        evaluate(doc, &contract, expected);
    }

    fn evaluate(doc: Value, contract: &super::super::PureExpressions, expected: Option<i32>) {
        let parsed: Document = serde_json::from_value(doc).unwrap();
        with_facts(&parsed, "top", |facts| {
            let want =
                expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
            assert_eq!(result(facts, contract), want);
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
    fn a_use_site_value_neither_supplies_nor_duplicates_a_declaration() {
        let mut doc = reference();
        let fact = &mut doc["unit"]["values"][0];
        let declared = fact.clone();
        fact["definition"] = Value::Null;
        fact["node"] = json!("x");
        check(doc.clone(), true, None);
        doc["unit"]["values"].as_array_mut().unwrap().push(declared);
        check(doc, true, Some(7));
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

    fn real_constant(bits: u32, value: Value) -> Value {
        let mut doc = reference();
        let unit = &mut doc["unit"];
        unit["types"].as_array_mut().unwrap().push(json!({
            "id":"real","kind":"float","bits":bits,"key":"example:real","spelling":"real"
        }));
        unit["values"][0]["type"] = json!("real");
        unit["values"][0]["value"] = value;
        let nodes = unit["functions"][1]["nodes"].as_array_mut().unwrap();
        nodes.truncate(3);
        nodes[1] = json!({"id":"sum","kind":"cast","type":"type:u32","children":["x"],
                         "original_kind":"cast","provenance":{"origin":"source"}});
        nodes[2]["type"] = json!("real");
        doc
    }

    #[test]
    fn a_named_float_uses_the_declared_width_and_an_unambiguous_bit_pattern() {
        let mut roles = profile();
        roles.named_constants = true;
        roles.casts.insert("float_to_saturating_integer".into());
        roles.types.insert("example:real".into());
        let single = json!({"kind":"float","value":"0x40700000"});
        let double = json!({"kind":"float","value":"0xc00e000000000000"});
        // Respectively 3.75 and -3.75. Conversion truncates toward zero.
        evaluate(real_constant(32, single.clone()), &roles, Some(3));
        evaluate(real_constant(64, double.clone()), &roles, Some(-3));
        for bad in [
            double,
            json!({"kind":"float","value":"3.75"}),
            json!({"kind":"integer","value":"0x40700000"}),
            json!({"kind":"float","value":"0x40700000","items":[]}),
            json!({"kind":"float","value":"0x40700000","fields":[]}),
            json!({"kind":"float","value":"0x40700000","variant":"other"}),
        ] {
            evaluate(real_constant(32, bad), &roles, None);
        }
        roles.named_constants = false;
        evaluate(real_constant(32, single), &roles, None);
    }

    fn named_pattern(subject: i32) -> Value {
        let mut doc = reference();
        let f = &mut doc["unit"]["functions"][1];
        let node = |id: &str, kind: &str, children: &[&str]| {
            json!({"id":id,"kind":kind,"original_kind":kind,"children":children,
                  "type":"type:u32","provenance":{"origin":"source"}})
        };
        let literal = |id: &str, value: i32| {
            let mut n = node(id, "literal", &[]);
            n["value"] = json!({"kind":"integer","value":value.to_string()});
            n
        };
        f["nodes"] = json!([
            node("top.block", "block", &["choice"]),
            node("choice", "match", &["subject", "first", "last"]),
            literal("subject", subject),
            node("first", "match_arm", &["x", "hit"]),
            node("x", "pattern_literal", &[]),
            literal("hit", 7),
            node("last", "match_arm", &["any", "miss"]),
            node("any", "pattern_wildcard", &[]),
            literal("miss", 9)
        ]);
        doc
    }

    #[test]
    fn a_named_pattern_cannot_also_carry_a_literal_observation() {
        let roles = super::super::PureExpressions {
            ordered_patterns: true,
            named_constants: true,
            node_observations: Some(super::super::observations::roles()),
            ..profile()
        };
        evaluate(named_pattern(3), &roles, Some(7));
        evaluate(named_pattern(4), &roles, Some(9));
        for observed in ["3", "4"] {
            let mut doc = named_pattern(3);
            doc["unit"]["functions"][1]["extensions"] =
                json!({"example:node-data":{"x":{"value":{"kind":"integer","value":observed}}}});
            evaluate(doc, &roles, None);
        }
    }
}
