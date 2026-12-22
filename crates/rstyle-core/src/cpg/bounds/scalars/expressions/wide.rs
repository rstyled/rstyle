//! Preserve the upper half of the unsigned range until a floating conversion.
//! The ordinary signed scalar representation cannot hold these intermediates.

use super::magnitudes::magnitude;
use super::{Evaluator, Integer, Kind, Node, NodeKind, Scalar};

impl Evaluator<'_, '_, '_> {
    pub(super) fn wide_float(&self, source: &Node, to: Kind, depth: usize) -> Option<Scalar> {
        let Kind::Real(width) = to else { return None };
        if !self.profile.casts.contains("integer_to_float") {
            return None;
        }
        let n = self.unsigned_value(source, depth)?;
        // A double round through binary64 can put a near-midpoint on the wrong side.
        rounded(n, width).map(Scalar::Real)
    }

    fn unsigned_value(&self, node: &Node, depth: usize) -> Option<u128> {
        let depth = depth.checked_sub(1)?;
        if self.kind(node)? != Kind::Int(Integer::unsigned(128)) || !node.modifiers.is_empty() {
            return None;
        }
        match (node.kind, node.children.as_slice()) {
            (NodeKind::Literal, []) => magnitude(node.value.as_ref()?),
            (NodeKind::Identifier, []) => magnitude(self.constant_literal(node)?),
            (NodeKind::Block, [only]) => {
                let tail = self.facts.body.node(only).ok()?;
                if tail.ty != node.ty {
                    return None;
                }
                self.unsigned_value(tail, depth)
            }
            (NodeKind::Operator, [left, right]) => {
                let op = self.operator(node)?;
                let left = self.facts.body.node(left).ok()?;
                let right = self.facts.body.node(right).ok()?;
                if node.ty != left.ty {
                    return None;
                }
                let lhs = self.unsigned_value(left, depth)?;
                if matches!(op, "shl" | "shr") {
                    let count = self.shift_count(right, depth)?;
                    return if op == "shl" {
                        lhs.checked_shl(count)
                    } else {
                        lhs.checked_shr(count)
                    };
                }
                if right.ty != node.ty {
                    return None;
                }
                checked(op, lhs, self.unsigned_value(right, depth)?)
            }
            _ => None,
        }
    }

    fn shift_count(&self, right: &Node, depth: usize) -> Option<u32> {
        let Kind::Int(_) = self.kind(right)? else {
            return None;
        };
        let Scalar::Int(n) = self.value(right, depth)? else {
            return None;
        };
        n.try_into().ok()
    }
}

fn rounded(n: u128, width: u32) -> Option<f64> {
    match width {
        32 => Some(f64::from(n as f32)),
        64 => Some(n as f64),
        _ => None,
    }
}

fn checked(op: &str, a: u128, b: u128) -> Option<u128> {
    match op {
        "add" => a.checked_add(b),
        "sub" => a.checked_sub(b),
        "mul" => a.checked_mul(b),
        "div" => a.checked_div(b),
        "rem" => a.checked_rem(b),
        "bit_and" => Some(a & b),
        "bit_or" => Some(a | b),
        "bit_xor" => Some(a ^ b),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{expression, profile};
    use super::super::{ExactValue, result};
    use super::checked;
    use crate::cpg::bounds::scalars::test_support::with_facts;
    use crate::cpg::model::Document;
    use serde_json::{Value, json};

    fn boundary(distance: u128) -> Value {
        let mut doc = expression("sub", 0, 0);
        let unit = &mut doc["unit"];
        unit["types"].as_array_mut().unwrap().extend([
            json!({"id":"wide","spelling":"wide","kind":"integer","bits":128,"signed":false,"key":"example:wide"}),
            json!({"id":"real","spelling":"real","kind":"float","bits":32,"key":"example:real"}),
        ]);
        let nodes = &mut unit["functions"][1]["nodes"];
        for i in 1..=3 {
            nodes[i]["type"] = json!("wide");
        }
        nodes[2]["value"]["value"] = json!(u128::MAX.to_string());
        nodes[3]["value"]["value"] = json!(distance.to_string());
        nodes[0]["children"] = json!(["small"]);
        nodes.as_array_mut().unwrap().extend([
            json!({"id":"converted","kind":"cast","type":"real","children":["sum"],
                   "original_kind":"cast","provenance":{"origin":"source"}}),
            json!({"id":"small","kind":"cast","type":"type:u32","children":["converted"],
                   "original_kind":"cast","provenance":{"origin":"source"}}),
        ]);
        doc
    }

    fn wide_profile(enabled: bool) -> super::super::PureExpressions {
        let mut profile = profile();
        profile.operators.insert("sub".into());
        profile
            .types
            .extend(["example:wide".into(), "example:real".into()]);
        profile.casts.insert("float_to_saturating_integer".into());
        if enabled {
            profile.casts.insert("integer_to_float".into());
        }
        profile
    }

    fn check(doc: Value, enabled: bool, expected: Option<i32>) {
        let parsed: Document = serde_json::from_value(doc).unwrap();
        let profile = wide_profile(enabled);
        with_facts(&parsed, "top", |facts| {
            let want = expected.map(|n| ("top.block".into(), ExactValue::Integer(n.to_string())));
            assert_eq!(result(facts, &profile), want);
        });
    }

    #[test]
    fn unsigned_differences_are_evaluated_before_casting() {
        check(boundary(u128::MAX - 13), true, Some(13));
        check(boundary(u128::MAX - 13), false, None);
        let mut wrong = boundary(u128::MAX - 13);
        wrong["unit"]["functions"][1]["nodes"][3]["type"] = json!("type:u32");
        check(wrong, true, None);
        check(boundary(0), true, Some(127));
    }

    #[test]
    fn shifts_require_a_valid_count_and_a_contracted_operator() {
        let mut doc = boundary(127);
        let nodes = &mut doc["unit"]["functions"][1]["nodes"];
        nodes[1]["operator"] = json!("shr");
        nodes[3]["type"] = json!("type:u32");
        check(doc.clone(), true, Some(1));
        doc["unit"]["functions"][1]["nodes"][3]["value"]["value"] = json!("-1");
        check(doc.clone(), true, None);
        doc["unit"]["functions"][1]["nodes"][3]["value"]["value"] = json!("1");
        doc["unit"]["functions"][1]["nodes"][3]["type"] = json!("wide");
        doc["unit"]["functions"][1]["nodes"][1]["operator"] = json!("bit_and");
        check(doc, true, None);
    }

    #[test]
    fn wide_shifts_preserve_direction_and_never_mask_the_count() {
        for (op, count, expected) in [
            ("shl", 127, Some(127)),
            ("shr", 127, Some(1)),
            ("shl", 128, None),
            ("shr", 128, None),
            ("shl", 1_u128 << 32, None),
            ("shr", 1_u128 << 32, None),
        ] {
            let mut doc = boundary(count);
            doc["unit"]["functions"][1]["nodes"][1]["operator"] = json!(op);
            check(doc, true, expected);
        }
    }

    #[test]
    fn the_two_sides_of_the_overflow_boundary_round_differently() {
        let last = u128::MAX - (1u128 << 103);
        assert_eq!(super::rounded(last, 32), Some(f64::from(f32::MAX)));
        assert_eq!(super::rounded(last + 1, 32), Some(f64::INFINITY));
        assert_eq!(super::rounded(last, 64), Some(last as f64));
        assert_eq!(super::rounded(last, 16), None);
    }

    #[test]
    fn overflow_and_traps_stay_unknown() {
        assert_eq!(checked("add", u128::MAX, 1), None);
        assert_eq!(checked("sub", 0, 1), None);
        assert_eq!(checked("mul", u128::MAX, 2), None);
        assert_eq!(checked("div", 1, 0), None);
        assert_eq!(checked("rem", 1, 0), None);
    }

    #[test]
    fn named_unsigned_magnitudes_keep_their_upper_bit_through_a_typed_block() {
        let mut doc = boundary(u128::MAX - 7);
        let unit = &mut doc["unit"];
        unit["values"][0] = json!({"definition":"def:LIMIT","type":"wide",
          "value":{"kind":"integer","value":u128::MAX.to_string()}});
        let f = &mut unit["functions"][1];
        f["refs"] = json!([{"node":"x","status":"resolved","target":{"kind":"definition","id":"def:LIMIT"}}]);
        let nodes = f["nodes"].as_array_mut().unwrap();
        nodes[2]["kind"] = json!("identifier");
        nodes[2].as_object_mut().unwrap().remove("value");
        nodes[1]["children"][0] = json!("block");
        nodes.push(
            json!({"id":"block","kind":"block","type":"wide","children":["x"],
          "original_kind":"block","provenance":{"origin":"source"}}),
        );

        let mut roles = wide_profile(true);
        let evaluate = |doc: Value, roles: &super::super::PureExpressions, want: Option<&str>| {
            let parsed: Document = serde_json::from_value(doc).unwrap();
            with_facts(&parsed, "top", |facts| {
                let expected = want.map(|n| ("top.block".into(), ExactValue::Integer(n.into())));
                assert_eq!(result(facts, roles), expected);
            });
        };
        evaluate(doc.clone(), &roles, None);
        roles.named_constants = true;
        evaluate(doc.clone(), &roles, Some("7"));
        for (path, bad) in [
            ("/values/0/type", json!("type:u32")),
            ("/functions/1/refs/0/status", json!("unresolved")),
            ("/functions/1/nodes/2/type", json!("type:u32")),
        ] {
            let mut stale = doc.clone();
            *stale["unit"].pointer_mut(path).unwrap() = bad;
            evaluate(stale, &roles, None);
        }
    }

    #[test]
    fn the_wide_fallback_cannot_reinterpret_a_malformed_operator_or_shift_count() {
        let mut adjusted = boundary(1);
        adjusted["unit"]["functions"][1]["nodes"][1]["modifiers"] = json!(["unchecked"]);
        check(adjusted, true, None);
        let mut wrong = boundary(1);
        wrong["unit"]["functions"][1]["nodes"][2]["type"] = json!("type:u32");
        check(wrong, true, None);
        let mut unary = boundary(1);
        unary["unit"]["functions"][1]["nodes"][1]["children"] = json!(["x"]);
        check(unary, true, None);
        let mut real = boundary(2);
        let nodes = &mut real["unit"]["functions"][1]["nodes"];
        nodes[1]["operator"] = json!("shr");
        nodes[3]["type"] = json!("real");
        nodes[3]["value"]["kind"] = json!("float");
        check(real, true, None);
    }

    #[test]
    fn wide_bitwise_operators_preserve_the_significant_high_bit() {
        let high = 1u128 << 127;
        let low = 7;
        assert_eq!(checked("bit_and", high | low, high | 1), Some(high | 1));
        assert_eq!(checked("bit_or", high, low), Some(high | low));
        assert_eq!(checked("bit_xor", high | low, low), Some(high));
        assert_eq!(checked("rotate", high, 1), None);
    }
}
