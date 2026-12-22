//! Binary floating-point intermediates for profiles that round at each operation.
//! A binary32 result is widened for storage only after rounding to its own width.

use super::super::floats;
use super::{Integer, Kind, PureExpressions, Scalar, compare};

pub(super) fn literal(content: &str, bits: u32) -> Option<Scalar> {
    if content.contains('/') {
        return None;
    }
    floats::component(content, bits).map(Scalar::Real)
}

/// Resolved constants carry fixed-width IEEE bits, unlike decimal literals.
/// A widened NaN retains its classification but may lose payload bits.
pub(super) fn constant(content: &str, bits: u32) -> Option<Scalar> {
    let hex = content.strip_prefix("0x")?;
    if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let value = match (bits, hex.len()) {
        (32, 8) => f64::from(f32::from_bits(u32::from_str_radix(hex, 16).ok()?)),
        (64, 16) => f64::from_bits(u64::from_str_radix(hex, 16).ok()?),
        _ => return None,
    };
    Some(Scalar::Real(value))
}

pub(super) fn fits(value: f64, bits: u32) -> bool {
    match bits {
        32 => value.is_nan() || f64::from(value as f32).to_bits() == value.to_bits(),
        64 => true,
        _ => false,
    }
}

pub(super) fn binary(op: &str, (a, b): (f64, f64), input: Kind, result: Kind) -> Option<Scalar> {
    let Kind::Real(bits) = input else {
        return None;
    };
    if !fits(a, bits) || !fits(b, bits) {
        return None;
    }
    if result == Kind::Bool {
        return compare(a.partial_cmp(&b)?, op);
    }
    if result != input || !a.is_finite() || !b.is_finite() {
        return None;
    }
    let value = match (op, bits) {
        ("rem", _) if b == 0.0 => return None,
        ("rem", 32) => f64::from(a as f32 % b as f32),
        ("rem", 64) => a % b,
        _ => floats::binary(op, (a, b), bits, true)?,
    };
    Some(Scalar::Real(value))
}

pub(super) fn convert(
    profile: &PureExpressions,
    value: Scalar,
    from: Kind,
    to: Kind,
) -> Option<Scalar> {
    let casts = &profile.casts;
    match (value, from, to) {
        (Scalar::Int(n), Kind::Int(_), Kind::Real(bits)) if casts.contains("integer_to_float") => {
            floats::converted_integer(n, bits).map(Scalar::Real)
        }
        (Scalar::Real(x), Kind::Real(bits), Kind::Real(width))
            if fits(x, bits) && casts.contains("float_to_float") =>
        {
            Some(Scalar::Real(match width {
                32 => f64::from(x as f32),
                64 => x,
                _ => return None,
            }))
        }
        (Scalar::Real(x), Kind::Real(bits), Kind::Int(ty))
            if fits(x, bits) && casts.contains("float_to_saturating_integer") =>
        {
            saturate(x, ty).map(Scalar::Int)
        }
        _ => None,
    }
}

fn saturate(x: f64, ty: Integer) -> Option<i128> {
    // The wide cast truncates toward zero, maps NaN to zero and clamps infinities.
    // Clamp smaller destinations in integer space to avoid rounding their limits.
    match ty.bits {
        8 | 16 | 32 | 64 => {
            let edge = 1i128 << (ty.bits - u8::from(ty.signed));
            let min = if ty.signed { -edge } else { 0 };
            Some((x as i128).clamp(min, edge - 1))
        }
        128 if ty.signed => Some(x as i128),
        128 => i128::try_from(x as u128).ok(),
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

    const SINGLE: Kind = Kind::Real(32);
    const DOUBLE: Kind = Kind::Real(64);

    #[test]
    fn values_just_above_a_midpoint_round_directly_to_the_target_width() {
        let above = "1.0000000596046447753906250000001";
        let expected = f64::from(f32::from_bits(0x3f800001));
        assert_eq!(literal(above, 32), Some(Scalar::Real(expected)));
        assert_eq!(literal("1.5e2", 64), Some(Scalar::Real(150.0)));
        assert_eq!(literal("1/2", 32), None);
        assert_eq!(literal("1.0", 16), None);

        let n = (1i128 << 60) + (1i128 << 36) + 1;
        let source = Kind::Int(Integer::unsigned(64));
        let mut contract = profile();
        assert_eq!(convert(&contract, Scalar::Int(n), source, SINGLE), None);
        contract.casts.insert("integer_to_float".into());
        let rounded = (1i128 << 60) + (1i128 << 37);
        assert_eq!(
            convert(&contract, Scalar::Int(n), source, SINGLE),
            Some(Scalar::Real(rounded as f64))
        );
    }

    #[test]
    fn scalar_casts_truncate_then_saturate_in_integer_space() {
        let signed = Integer {
            bits: 8,
            signed: true,
        };
        let unsigned = Integer::unsigned(64);
        assert_eq!(saturate(-2.9, signed), Some(-2));
        assert_eq!(saturate(999.0, signed), Some(127));
        assert_eq!(saturate(-999.0, signed), Some(-128));
        assert_eq!(saturate(-0.5, unsigned), Some(0));
        assert_eq!(
            saturate(2f64.powi(64), unsigned),
            Some(i128::from(u64::MAX))
        );
        assert_eq!(saturate(2f64.powi(127), Integer::unsigned(128)), None);
    }

    #[test]
    fn nonfinite_constants_require_exact_bits_and_an_explicit_cast_role() {
        let mut contract = profile();
        let target = Kind::Int(Integer {
            bits: 8,
            signed: true,
        });
        for (hex, bits, n) in [
            ("0x7fc00000", 32, 0),
            ("0x7ff0000000000000", 64, 127),
            ("0xfff0000000000000", 64, -128),
        ] {
            let x = constant(hex, bits).unwrap();
            let from = Kind::Real(bits);
            assert_eq!(convert(&profile(), x.clone(), from, target), None);
            contract.casts.insert("float_to_saturating_integer".into());
            assert_eq!(convert(&contract, x, from, target), Some(Scalar::Int(n)));
        }
        assert_eq!(constant("0x7fc00000", 64), None);
        assert_eq!(constant("0x+0000000", 32), None);
        assert_eq!(constant("7fc00000", 32), None);
    }

    #[test]
    fn narrowing_preserves_signed_zero_and_can_overflow_to_infinity() {
        let mut contract = profile();
        contract.casts.insert("float_to_float".into());
        let narrow = |x| convert(&contract, Scalar::Real(x), DOUBLE, SINGLE);
        let Some(Scalar::Real(zero)) = narrow(-0.0) else {
            panic!()
        };
        assert_eq!(zero.to_bits(), (-0.0f64).to_bits());
        assert_eq!(narrow(f64::MAX), Some(Scalar::Real(f64::INFINITY)));
        assert_eq!(narrow(16777217.0), Some(Scalar::Real(16777216.0)));
        assert_eq!(narrow(16777219.0), Some(Scalar::Real(16777220.0)));
        let x = literal("0.1", 32).unwrap();
        let widened = convert(&contract, x, SINGLE, DOUBLE);
        assert_eq!(widened, Some(Scalar::Real(f64::from(0.1f32))));
        assert_ne!(widened, literal("0.1", 64));
    }

    #[test]
    fn arithmetic_respects_width_and_rejects_unsupported_operations() {
        let op = |name, a, b| binary(name, (a, b), SINGLE, SINGLE);
        assert_eq!(op("add", 16777216.0, 1.0), Some(Scalar::Real(16777216.0)));
        assert_eq!(op("rem", -7.0, 3.0), Some(Scalar::Real(-1.0)));
        assert_eq!(op("div", 1.0, 0.0), None);
        assert_eq!(op("rem", 1.0, -0.0), None);
        assert_eq!(op("bit_or", 1.0, 2.0), None);
        assert_eq!(op("add", 0.1, 0.0), None);
        assert_eq!(
            binary("eq", (0.0, -0.0), SINGLE, Kind::Bool),
            Some(Scalar::Bool(true))
        );
        assert_eq!(binary("eq", (f64::NAN, 0.0), DOUBLE, Kind::Bool), None);
    }

    fn division() -> Document {
        let mut doc = expression("div", 7, 3);
        let unit = &mut doc["unit"];
        unit["types"].as_array_mut().unwrap().push(json!({
            "id":"real","kind":"float","bits":32,"key":"example:real","spelling":"real"
        }));
        let nodes = unit["functions"][1]["nodes"].as_array_mut().unwrap();
        nodes[0]["children"] = json!(["convert"]);
        nodes[1]["type"] = json!("real");
        for n in &mut nodes[2..] {
            n["type"] = json!("real");
            n["value"]["kind"] = json!("float");
        }
        nodes.push(json!({
            "id":"convert","kind":"cast","children":["sum"],"type":"type:u32",
            "original_kind":"cast","provenance":{"origin":"source"}
        }));
        serde_json::from_value(doc).unwrap()
    }

    #[test]
    fn only_authorized_float_intermediates_can_prove_an_integer_root() {
        let mut contract = profile();
        with_facts(&division(), "top", |facts| {
            assert_eq!(result(facts, &contract), None);
            contract.types.insert("example:real".into());
            assert_eq!(result(facts, &contract), None);
            contract.casts.insert("float_to_saturating_integer".into());
            assert_eq!(
                result(facts, &contract),
                Some(("top.block".into(), ExactValue::Integer("2".into())))
            );
        });
    }

    #[test]
    fn remainder_preserves_binary64_precision_and_rejects_nonfinite_operands() {
        let x = 16_777_217.0;
        assert_eq!(
            binary("rem", (x, 2.0), DOUBLE, DOUBLE),
            Some(Scalar::Real(1.0))
        );
        assert_eq!(binary("rem", (x, 2.0), SINGLE, SINGLE), None);
        assert_eq!(binary("rem", (f64::INFINITY, 2.0), DOUBLE, DOUBLE), None);
        assert_eq!(binary("add", (1.0, 2.0), DOUBLE, SINGLE), None);
        assert_eq!(binary("add", (1.0, 2.0), Kind::Bool, DOUBLE), None);
    }

    #[test]
    fn unsupported_representation_widths_never_inherit_a_host_conversion() {
        let mut roles = profile();
        roles.casts.insert("float_to_float".into());
        assert!(!fits(1.0, 16));
        assert_eq!(
            convert(&roles, Scalar::Real(1.0), DOUBLE, Kind::Real(16)),
            None
        );
        assert_eq!(saturate(1.5, Integer::unsigned(12)), None);
    }
}
