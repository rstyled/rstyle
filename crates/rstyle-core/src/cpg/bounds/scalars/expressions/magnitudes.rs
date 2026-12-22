//! Decode a source integer magnitude under an explicit modulo conversion contract.
//! A signed minimum can require one more positive bit than fits in the result.

use super::{Integer, Kind, Node, Scalar, narrow};

pub(super) fn integer_literal(node: &Node, kind: Kind, negative: bool) -> Option<Scalar> {
    let Kind::Int(ty) = kind else { return None };
    integer_value(magnitude(node.value.as_ref()?)?, ty, negative).map(Scalar::Int)
}

pub(super) fn magnitude(value: &crate::cpg::model::Literal) -> Option<u128> {
    if value.kind != "integer"
        || value.items.is_some()
        || value.fields.is_some()
        || value.variant.is_some()
    {
        return None;
    }
    let text = value.value.as_deref()?;
    if !text.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn integer_value(magnitude: u128, ty: Integer, negative: bool) -> Option<i128> {
    if negative && !ty.signed {
        return None;
    }
    let bits = if negative {
        magnitude.wrapping_neg()
    } else {
        magnitude
    };
    match ty.bits {
        8 | 16 | 32 | 64 => Some(narrow(bits as i128, ty)),
        128 if ty.signed => Some(bits as i128),
        128 => bits.try_into().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{expression, profile};
    use super::super::{ExactValue, result};
    use super::*;
    use crate::cpg::bounds::scalars::test_support::with_facts;
    use crate::cpg::model::Document;
    use serde_json::json;

    #[test]
    fn truncation_applies_only_to_source_literals_and_requires_an_explicit_contract() {
        let mut doc = expression("add", 257, 1);
        doc["unit"]["types"][1]["signed"] = json!(false);
        let doc: Document = serde_json::from_value(doc).unwrap();
        let mut profile = profile();
        with_facts(&doc, "top", |facts| {
            assert_eq!(result(facts, &profile), None);
            profile.modular_literals = true;
            assert_eq!(
                result(facts, &profile),
                Some(("top.block".into(), ExactValue::Integer("2".into())))
            );
        });
    }

    #[test]
    fn signed_minima_do_not_require_a_representable_positive_magnitude() {
        for width in [8, 16, 32, 64, 128] {
            let signed = Integer {
                bits: width,
                signed: true,
            };
            let magnitude = 1u128 << (width - 1);
            assert_eq!(
                integer_value(magnitude, signed, true),
                Some(magnitude.wrapping_neg() as i128)
            );
        }
        assert_eq!(integer_value(257, Integer::unsigned(8), false), Some(1));
        assert_eq!(integer_value(257, Integer::unsigned(8), true), None);
        assert_eq!(
            integer_value(u128::MAX, Integer::unsigned(128), false),
            None
        );
    }

    #[test]
    fn a_magnitude_requires_one_plain_integer_and_a_supported_width() {
        let doc = expression("add", 1, 0);
        for (key, bad) in [
            ("kind", json!("float")),
            ("items", json!([])),
            ("fields", json!([])),
            ("variant", json!("candidate")),
        ] {
            let mut value = doc["unit"]["functions"][1]["nodes"][2]["value"].clone();
            value[key] = bad;
            assert_eq!(magnitude(&serde_json::from_value(value).unwrap()), None);
        }
        assert_eq!(integer_value(255, Integer::unsigned(12), false), None);
    }
}
