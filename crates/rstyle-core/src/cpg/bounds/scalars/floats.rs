//! Evaluate explicitly rounded floating values and operations whose mathematical result
//! is exactly representable. Inexact intermediate products or sums can participate in
//! fused operations, so their values stay unknown without an explicit rounding boundary.
use super::{Node, Scalar, TypeKind, Walk};
use crate::cpg::model::Type;
use crate::runtime_bounds::Integer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Binary {
    significand: i128,
    exponent: i32,
}

impl Binary {
    fn new(n: i128, e: i32) -> Self {
        if n == 0 {
            return Self {
                significand: 0,
                exponent: 0,
            };
        }
        let shift = n.trailing_zeros();
        Self {
            significand: n >> shift,
            exponent: e + shift as i32,
        }
    }
    fn of(v: f64) -> Option<Self> {
        if !v.is_finite() {
            return None;
        }
        let bits = v.to_bits();
        let e = ((bits >> 52) & 2047) as i32;
        let mut n = i128::from(bits & ((1u64 << 52) - 1));
        if e != 0 {
            n += 1i128 << 52;
        }
        if v.is_sign_negative() {
            n = -n;
        }
        Some(Self::new(n, e.max(1) - 1023 - 52))
    }
    fn mul(self, b: Self) -> Option<Self> {
        Some(Self::new(
            self.significand.checked_mul(b.significand)?,
            self.exponent + b.exponent,
        ))
    }
    fn add(self, b: Self) -> Option<Self> {
        if self.significand == 0 {
            return Some(b);
        }
        if b.significand == 0 {
            return Some(self);
        }
        let e = self.exponent.min(b.exponent);
        let scale = |a: Self| {
            let shift = u32::try_from(a.exponent - e).ok()?;
            if shift >= 127 {
                return None;
            }
            a.significand.checked_mul(1i128 << shift)
        };
        Some(Self::new(scale(self)?.checked_add(scale(b)?)?, e))
    }
}

fn round(x: f64, bits: u32) -> Option<f64> {
    let y = match bits {
        32 => f64::from(x as f32),
        64 => x,
        _ => return None,
    };
    (y.is_finite() || !x.is_finite()).then_some(y)
}

// Keep the selected operation alongside the rounded value, so exactness is
// checked for the same four operations accepted by the arithmetic dispatch.
enum Operation {
    Add,
    Subtract,
    Multiply,
    Divide,
}

fn binary(op: &str, (a, b): (f64, f64), bits: u32, rounded: bool) -> Option<f64> {
    let (out, operation) = match (bits, op) {
        (32, "add") => (f64::from(a as f32 + b as f32), Operation::Add),
        (32, "sub") => (f64::from(a as f32 - b as f32), Operation::Subtract),
        (32, "mul") => (f64::from(a as f32 * b as f32), Operation::Multiply),
        (32, "div") if b != 0. => (f64::from(a as f32 / b as f32), Operation::Divide),
        (64, "add") => (a + b, Operation::Add),
        (64, "sub") => (a - b, Operation::Subtract),
        (64, "mul") => (a * b, Operation::Multiply),
        (64, "div") if b != 0. => (a / b, Operation::Divide),
        _ => return None,
    };
    if !out.is_finite() {
        return None;
    }
    if rounded {
        return Some(out);
    }
    // The exactness proof below normalizes the sign of zero. For a negative
    // zero operand, keep its potential contribution to the sign of an
    // unfenced zero result unknown.
    if out == 0. && [a, b].iter().any(|x| x.to_bits() == (-0.0f64).to_bits()) {
        return None;
    }
    let result = Binary::of(out)?;
    let left = Binary::of(a)?;
    let right = Binary::of(b)?;
    let exact = match operation {
        Operation::Add => left.add(right)? == result,
        Operation::Subtract => left.add(Binary::of(-b)?)? == result,
        Operation::Multiply => left.mul(right)? == result,
        Operation::Divide => result.mul(right)? == left,
    };
    exact.then_some(out)
}

/// Smith's division used by Go's runtime. An exactness check on *each*
/// intermediate also covers a narrower complex type evaluated at wider precision.
fn complex_quotient((a, b): (f64, f64), (c, d): (f64, f64), bits: u32) -> Option<Scalar> {
    let part = |op, x, y| binary(op, (x, y), bits, false);
    let (n, m, den) = if c.abs() >= d.abs() {
        let r = part("div", d, c)?;
        (
            part("add", a, part("mul", b, r)?)?,
            part("sub", b, part("mul", a, r)?)?,
            part("add", c, part("mul", r, d)?)?,
        )
    } else {
        let r = part("div", c, d)?;
        (
            part("add", part("mul", a, r)?, b)?,
            part("sub", part("mul", b, r)?, a)?,
            part("add", d, part("mul", r, c)?)?,
        )
    };
    Some(Scalar::Complex(part("div", n, den)?, part("div", m, den)?))
}

fn integer(v: f64, ty: Integer) -> Option<i128> {
    let v = v.trunc();
    let edge = 2f64.powi(i32::from(ty.bits) - i32::from(ty.signed));
    (v.is_finite() && v < edge && (if ty.signed { v >= -edge } else { v >= 0. }))
        .then_some(v as i128)
}

fn converted_integer(n: i128, bits: u32) -> Option<f64> {
    match bits {
        32 => Some(f64::from(n as f32)),
        64 => Some(n as f64),
        _ => None,
    }
}

fn component(s: &str, bits: u32) -> Option<f64> {
    if s.len() > 4096 {
        return None;
    }
    if let Some((n, d)) = s.split_once('/') {
        let n = n.parse::<i64>().ok()?;
        let d = d.parse::<u64>().ok()?;
        if n.unsigned_abs() > 1 << 53 || d > 1 << 53 || !d.is_power_of_two() {
            return None;
        }
        return round(n as f64 / d as f64, bits);
    }
    let v = match bits {
        32 => f64::from(s.parse::<f32>().ok()?),
        64 => s.parse::<f64>().ok()?,
        _ => return None,
    };
    v.is_finite().then_some(v)
}

impl Walk<'_, '_, '_> {
    pub(super) fn complex_width(&self, ty: &Type) -> Option<u32> {
        let key = ty.key.as_deref()?;
        if key == self.profile.complex64 {
            return Some(32);
        }
        (key == self.profile.complex128).then_some(64)
    }

    pub(super) fn floating_literal(&self, node: &Node, s: &str) -> Option<Scalar> {
        let ty = self.facts.ty(node)?;
        let bits = if ty.kind == TypeKind::Float {
            ty.bits?
        } else {
            if ty.key.as_deref() != Some(&self.profile.untyped_float) {
                return None;
            }
            let n = s.parse::<i64>().ok()?;
            if n.unsigned_abs() > 1 << 53 {
                return None;
            }
            return Some(Scalar::Real(n as f64));
        };
        Some(Scalar::Real(component(s, bits)?))
    }

    pub(super) fn complex_constant(&self, node: &Node) -> Option<Scalar> {
        let fact = self
            .facts
            .tables
            .extension(&self.profile.byte_constants)?
            .get(&node.id)?;
        if fact.get("kind")?.as_str()? != "complex" {
            return None;
        }
        let bits = self.complex_width(self.facts.ty(node)?)?;
        Some(Scalar::Complex(
            component(fact.get("real")?.as_str()?, bits)?,
            component(fact.get("imag")?.as_str()?, bits)?,
        ))
    }

    pub(super) fn convert_numeric(&self, v: &Scalar, to: &Type) -> Option<Scalar> {
        match (v, to.kind) {
            (Scalar::Int(n), TypeKind::Float) => {
                Some(Scalar::Real(converted_integer(*n, to.bits?)?))
            }
            (Scalar::Real(x), TypeKind::Float) => Some(Scalar::Real(round(*x, to.bits?)?)),
            (Scalar::Real(x), TypeKind::Integer) => {
                Some(Scalar::Int(integer(*x, self.facts.integer(Some(to))?)?))
            }
            (Scalar::Int(n), TypeKind::Opaque) => Some(Scalar::Complex(
                converted_integer(*n, self.complex_width(to)?)?,
                0.,
            )),
            (Scalar::Real(x), TypeKind::Opaque) => {
                Some(Scalar::Complex(round(*x, self.complex_width(to)?)?, 0.))
            }
            (Scalar::Complex(x, y), TypeKind::Opaque) => {
                let bits = self.complex_width(to)?;
                Some(Scalar::Complex(round(*x, bits)?, round(*y, bits)?))
            }
            _ => None,
        }
    }

    pub(super) fn floating_op(
        &self,
        node: &Node,
        op: &str,
        values: (Scalar, Option<Scalar>),
    ) -> Option<Scalar> {
        use Scalar::{Bool, Complex, Real};
        let ty = self.facts.ty(node)?;
        let rounded = self.round_at == Some(&node.id);
        match values {
            (Real(x), None) if op == "neg" => Some(Real(-x)),
            (v @ (Real(_) | Complex(_, _)), None) if op == self.profile.unary_plus => Some(v),
            (Complex(a, b), None) if op == "neg" => Some(Complex(-a, -b)),
            (Real(a), Some(Real(b))) if ty.kind == TypeKind::Bool => Some(Bool(match op {
                "eq" => a == b,
                "ne" => a != b,
                "lt" => a < b,
                "le" => a <= b,
                "gt" => a > b,
                "ge" => a >= b,
                _ => return None,
            })),
            (Complex(a, b), Some(Complex(c, d))) if op == "eq" || op == "ne" => {
                Some(Bool((a == c && b == d) == (op == "eq")))
            }
            (Real(a), Some(Real(b))) => Some(Real(binary(op, (a, b), ty.bits?, rounded)?)),
            (Complex(a, b), Some(Complex(c, d))) => {
                let bits = self.complex_width(ty)?;
                let part = |op, x, y| binary(op, (x, y), bits, false);
                Some(match op {
                    "add" | "sub" => Complex(
                        binary(op, (a, c), bits, rounded)?,
                        binary(op, (b, d), bits, rounded)?,
                    ),
                    "mul" => Complex(
                        part("sub", part("mul", a, c)?, part("mul", b, d)?)?,
                        part("add", part("mul", a, d)?, part("mul", b, c)?)?,
                    ),
                    "div" => complex_quotient((a, b), (c, d), bits)?,
                    _ => return None,
                })
            }
            _ => None,
        }
    }
}

impl<'a> Walk<'_, '_, 'a> {
    pub(super) fn math_call(&mut self, node: &'a Node, op: &str, depth: usize) -> Option<Scalar> {
        if op == self.profile.not_a_number && node.children.len() == 1 {
            return Some(Scalar::Real(f64::NAN));
        }
        if op == self.profile.infinity && node.children.len() == 2 {
            let Scalar::Int(sign) = self.value(self.child(node, 1)?, depth)? else {
                return None;
            };
            return Some(Scalar::Real(if sign < 0 {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            }));
        }
        if op == self.profile.sign_bit && node.children.len() == 2 {
            let Scalar::Real(x) = self.value(self.child(node, 1)?, depth)? else {
                return None;
            };
            return (!x.is_nan()).then_some(Scalar::Bool(x.is_sign_negative()));
        }
        if op == self.profile.copy_sign && node.children.len() == 3 {
            return self.copy_sign(node, depth);
        }
        None
    }

    fn copy_sign(&mut self, node: &'a Node, depth: usize) -> Option<Scalar> {
        let Scalar::Real(x) = self.value(self.child(node, 1)?, depth)? else {
            return None;
        };
        let Scalar::Real(y) = self.value(self.child(node, 2)?, depth)? else {
            return None;
        };
        (!y.is_nan()).then_some(Scalar::Real(x.copysign(y)))
    }

    pub(super) fn complex_builtin(
        &mut self,
        node: &'a Node,
        op: &str,
        depth: usize,
    ) -> Option<Scalar> {
        if op == self.profile.complex_value && node.children.len() == 3 {
            let bits = self.complex_width(self.facts.ty(node)?)?;
            let mut parts = [0.; 2];
            for (i, out) in parts.iter_mut().enumerate() {
                *out = match self.value(self.child(node, i + 1)?, depth)? {
                    Scalar::Int(n) => converted_integer(n, bits)?,
                    Scalar::Real(x) => round(x, bits)?,
                    _ => return None,
                };
            }
            return Some(Scalar::Complex(parts[0], parts[1]));
        }
        if node.children.len() != 2 {
            return None;
        }
        let Scalar::Complex(x, y) = self.value(self.child(node, 1)?, depth)? else {
            return None;
        };
        if op == self.profile.real_component {
            return Some(Scalar::Real(x));
        }
        (op == self.profile.imaginary_component).then_some(Scalar::Real(y))
    }
}

#[cfg(test)]
mod tests {
    use super::super::NodeKind;
    use super::super::test_support::{node, with_capture, with_walk};
    use super::*;
    use Scalar::{Bool, Complex, Real};
    const CAPTURE: &[u8] = include_bytes!("../../../../tests/testdata/go-values.cpg.json.zst");

    #[test]
    fn inexact_intermediates_require_an_explicit_rounding_boundary() {
        assert_eq!(binary("add", (16777216., 1.), 32, false), None);
        assert_eq!(binary("add", (16777216., 1.), 32, true), Some(16777216.));
        assert_eq!(binary("div", (4., 3.), 64, false), None);
        assert_eq!(binary("mul", (0.5, 0.25), 32, false), Some(0.125));
    }
    #[test]
    fn zero_signs_and_underflow_require_a_proven_rounding_boundary() {
        assert_eq!(binary("mul", (-0., 2.), 64, false), None);
        assert_eq!(
            binary("mul", (-0., 2.), 64, true).unwrap().to_bits(),
            (-0.0f64).to_bits()
        );
        assert_eq!(binary("div", (f64::from_bits(1), 2.), 64, false), None);
        assert_eq!(binary("sub", (1., 1.), 64, false).unwrap().to_bits(), 0);
    }
    #[test]
    fn out_of_range_float_to_integer_stays_unknown() {
        assert_eq!(integer(256., Integer::unsigned(8)), None);
        assert_eq!(integer(-0.9, Integer::unsigned(8)), Some(0));
    }

    #[test]
    fn only_finite_operands_with_supported_precision_have_exact_representations() {
        for x in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(Binary::of(x), None);
        }
        assert_eq!(Binary::of(f64::from_bits(1)), Some(Binary::new(1, -1074)));
        assert_eq!(round(1., 16), None);
        assert_eq!(converted_integer(2, 16), None);
        assert_eq!(component("1.5", 16), None);
        assert_eq!(binary("rem", (4., 2.), 64, false), None);
    }

    #[test]
    fn complex_conversions_round_each_component_and_reject_other_operators() {
        with_capture(CAPTURE, "complexProduct", |walk| {
            let cast = node(walk, NodeKind::Cast, 0);
            let ty = walk.facts.ty(cast).unwrap();
            assert_eq!(
                walk.convert_numeric(&Real(16_777_217.), ty),
                Some(Complex(16_777_216., 0.))
            );
            let values = (Complex(3., 4.), Some(Complex(2., 0.)));
            assert_eq!(
                walk.floating_op(cast, "mul", values.clone()),
                Some(Complex(6., 8.))
            );
            assert_eq!(walk.floating_op(cast, "rem", values), None);
            assert_eq!(
                walk.floating_op(cast, "add", (Real(1.), Some(Complex(3., 4.)))),
                None
            );
        });
        with_capture(CAPTURE, "positiveInfinity", |walk| {
            let cmp = node(walk, NodeKind::Operator, 0);
            let values = (Real(1.), Some(Real(2.)));
            assert_eq!(
                walk.floating_op(cmp, "lt", values.clone()),
                Some(Bool(true))
            );
            assert_eq!(walk.floating_op(cmp, "add", values), None);
        });
    }

    #[test]
    fn intrinsic_sign_and_component_queries_require_the_expected_inputs() {
        with_capture(CAPTURE, "positiveInfinity", |walk| {
            let call = node(walk, NodeKind::Call, 0);
            let profile = walk.profile;
            assert_eq!(
                walk.math_call(call, &profile.infinity, 0),
                Some(Real(f64::INFINITY))
            );
            assert_eq!(walk.math_call(call, &profile.sign_bit, 0), None);
            assert_eq!(walk.complex_builtin(call, &profile.real_component, 0), None);
        });
        with_capture(CAPTURE, "loopWithCall", |walk| {
            let string_call = node(walk, NodeKind::Call, 0);
            assert_eq!(walk.math_call(string_call, &walk.profile.infinity, 0), None);
        });
        with_capture(CAPTURE, "explicitComplex", |walk| {
            let call = node(walk, NodeKind::Call, 0);
            let profile = walk.profile;
            assert_eq!(
                walk.complex_builtin(call, &profile.complex_value, 0),
                Some(Complex(2., 3.))
            );
            assert_eq!(walk.complex_builtin(call, &profile.real_component, 0), None);
            assert_eq!(walk.math_call(call, &profile.copy_sign, 0), None);
        });
    }

    #[test]
    fn a_non_numeric_second_operand_invalidates_the_entire_result() {
        let source = zstd::decode_all(CAPTURE).unwrap();
        let mut doc: serde_json::Value = serde_json::from_slice(&source).unwrap();
        let unit = &mut doc["unit"];
        let string = unit["types"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["kind"] == "string")
            .unwrap()["id"]
            .clone();
        let function = unit["functions"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|f| f["name"] == "untypedParts")
            .unwrap();
        let n = function["nodes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|n| n["literal"] == "3.0")
            .unwrap();
        n["type"] = string;
        n["value"] = serde_json::json!({"kind":"string","value":"3.0"});
        with_walk(&doc.to_string(), "untypedParts", |walk| {
            let call = node(walk, NodeKind::Call, 0);
            let profile = walk.profile;
            assert_eq!(walk.value(walk.child(call, 1).unwrap(), 0), Some(Real(2.)));
            assert_eq!(
                walk.value(walk.child(call, 2).unwrap(), 0),
                Some(Scalar::Text(b"3.0".to_vec()))
            );
            assert_eq!(walk.math_call(call, &profile.copy_sign, 0), None);
            assert_eq!(walk.complex_builtin(call, &profile.complex_value, 0), None);
        });
    }
}
