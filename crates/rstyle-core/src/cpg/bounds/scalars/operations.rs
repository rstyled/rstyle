use super::Scalar;
use crate::runtime_bounds::Integer;
use crate::runtime_bounds::contracts::ScalarProfile;
use std::cmp::Ordering;

/// Reduce modulo 2^bits and sign-extend when the target integer is signed. The
/// frontend must have specified one of the modeled widths (8, 16, 32, or 64).
pub(super) fn narrow(n: i128, ty: Integer) -> i128 {
    let modulus = 1i128 << ty.bits;
    let raw = n & (modulus - 1);
    if ty.signed && raw >= modulus / 2 {
        raw - modulus
    } else {
        raw
    }
}

fn compare(order: Ordering, op: &str) -> Option<Scalar> {
    Some(Scalar::Bool(match op {
        "eq" => order.is_eq(),
        "ne" => order.is_ne(),
        "lt" => order.is_lt(),
        "le" => order.is_le(),
        "gt" => order.is_gt(),
        "ge" => order.is_ge(),
        _ => return None,
    }))
}

fn nil_comparison(val: &Scalar, op: &str) -> Option<Scalar> {
    if op != "eq" && op != "ne" {
        return None;
    }
    let nil = match val {
        Scalar::Nil | Scalar::NilFunction => true,
        Scalar::Pointer(v) | Scalar::RawPointer(v, _) => v.is_none(),
        Scalar::Map(v) | Scalar::Channel(v) => v.is_none(),
        Scalar::Slice(view) => *view == super::storage::View::nil(),
        Scalar::Callable(_) | Scalar::BoundMethod(_, _) | Scalar::ClosureValue(_) => false,
        _ => return None,
    };
    Some(Scalar::Bool(nil == (op == "eq")))
}

pub(super) fn apply(
    profile: &ScalarProfile,
    op: &str,
    (a, b): (Scalar, Option<Scalar>),
    (width, runtime): (Option<Integer>, bool),
) -> Option<Scalar> {
    use Scalar::*;
    match (a, b) {
        (Pointer(a), Some(Pointer(b)))
            if (op == "eq" || op == "ne") && (a == b || a.is_none() || b.is_none()) =>
        {
            Some(Bool((a == b) == (op == "eq")))
        }
        (Channel(a), Some(Channel(b))) if op == "eq" || op == "ne" => {
            Some(Bool((a == b) == (op == "eq")))
        }
        (v, Some(Nil)) | (Nil, Some(v)) => nil_comparison(&v, op),
        (Int(a), None) => Some(Int(match op {
            "neg" => a.checked_neg()?,
            "bit_not" if width.is_some_and(|t| !t.signed) => narrow(!a, width?),
            "bit_not" => !a,
            op if op == profile.unary_plus => a,
            _ => return None,
        })),
        (Bool(a), None) if op == "not" => Some(Bool(!a)),
        (Bool(a), Some(Bool(b))) => Some(Bool(match op {
            "eq" => a == b,
            "ne" => a != b,
            "and" => a && b,
            "or" => a || b,
            _ => return None,
        })),
        (Text(mut a), Some(Text(b))) if op == "add" && a.len() + b.len() <= 4096 => {
            a.extend(b);
            Some(Text(a))
        }
        (Text(a), Some(Text(b))) => compare(a.cmp(&b), op),
        (Int(a), Some(Int(b))) => integers(op, (a, b), width, runtime),
        _ => None,
    }
}

fn integers(
    op: &str,
    (a, b): (i128, i128),
    width: Option<Integer>,
    runtime: bool,
) -> Option<Scalar> {
    use Scalar::Int;

    if let Some(value) = compare(a.cmp(&b), op) {
        return Some(value);
    }
    let bits = width.map_or(128, |ty| i128::from(ty.bits));
    Some(Int(match op {
        "add" => a.checked_add(b)?,
        "sub" => a.checked_sub(b)?,
        "mul" if runtime => a.wrapping_mul(b),
        "mul" => a.checked_mul(b)?,
        "div" => a.checked_div(b)?,
        "rem" => a.checked_rem(b)?,
        "bit_and" => a & b,
        "bit_or" => a | b,
        "bit_xor" => a ^ b,
        "bit_clear" => a & !b,
        "shl" if b >= 0 && !runtime && a != 0 => a.checked_mul((b < 127).then(|| 1i128 << b)?)?,
        "shl" if b >= 0 && !runtime => 0,
        "shr" if (!runtime && b >= 127) || (runtime && b >= bits) => a >> 127,
        "shl" if b >= bits => 0,
        "shl" if b >= 0 => a << b,
        "shr" if b >= 0 => a >> b,
        _ => return None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime_bounds::contracts::Contracts;
    use Scalar::Int;

    fn op(key: &str, (left, right): (i128, i128), ty: Integer, runtime: bool) -> Option<Scalar> {
        apply(
            Contracts::embedded().scalar("go").unwrap(),
            key,
            (Int(left), Some(Int(right))),
            (Some(ty), runtime),
        )
    }

    #[test]
    fn negative_quotients_truncate_and_remainders_retain_the_dividend_sign() {
        let ty = Integer {
            bits: 8,
            signed: true,
        };
        assert_eq!(Some(Int(-2)), op("div", (-7, 3), ty, true));
        assert_eq!(Some(Int(-1)), op("rem", (-7, 3), ty, true));
        assert_eq!(None, op("div", (-7, 0), ty, true));
        assert_eq!(-128, narrow(128, ty));
    }

    #[test]
    fn operand_width_never_masks_shift_distance() {
        let ty = Integer::unsigned(8);
        assert_eq!(Some(Int(0)), op("shl", (1, 8), ty, true));
        assert_eq!(Some(Int(256)), op("shl", (1, 8), ty, false));
        assert_eq!(
            Some(Int(-1)),
            op(
                "shr",
                (-10, 1000),
                Integer {
                    bits: 8,
                    signed: true
                },
                true
            )
        );
        assert_eq!(None, op("shl", (1, -1), ty, true));
    }

    #[test]
    fn unsupported_constant_magnitude_stays_unknown_before_a_later_narrowing() {
        let ty = Integer::unsigned(64);
        assert_eq!(Some(Int(1i128 << 66)), op("shl", (1, 66), ty, false));
        assert_eq!(None, op("shl", (1, 130), ty, false));
        assert_eq!(None, op("mul", (i128::MAX, 2), ty, false));
        let top = i128::from(u64::MAX);
        let product = top.wrapping_mul(top);
        assert_eq!(op("mul", (top, top), ty, true), Some(Int(product)));
        assert_eq!(1, narrow(product, ty));
    }

    fn eval(key: &str, a: Scalar, b: Option<Scalar>) -> Option<Scalar> {
        apply(
            Contracts::embedded().scalar("go").unwrap(),
            key,
            (a, b),
            (None, true),
        )
    }

    #[test]
    fn comparisons_and_logical_operators_require_compatible_operands() {
        use Scalar::Bool;
        for (key, expected) in [
            ("eq", false),
            ("ne", true),
            ("lt", true),
            ("le", true),
            ("gt", false),
            ("ge", false),
        ] {
            assert_eq!(eval(key, Int(-3), Some(Int(2))), Some(Bool(expected)));
        }
        for (key, expected) in [("eq", false), ("ne", true), ("and", false), ("or", true)] {
            assert_eq!(
                eval(key, Bool(false), Some(Bool(true))),
                Some(Bool(expected))
            );
        }
        assert_eq!(eval("not", Bool(true), None), Some(Bool(false)));
        assert_eq!(eval("lt", Bool(true), Some(Bool(false))), None);
        assert_eq!(eval("eq", Int(1), Some(Bool(true))), None);
    }

    #[test]
    fn channel_and_pointer_identity_are_distinct_from_nil() {
        use super::super::pointers::Address;
        use Scalar::{Bool, Callable, Channel, Map, Nil, Pointer};
        let ptr = Pointer(Some(Address::Heap(0)));
        assert_eq!(eval("eq", ptr.clone(), Some(ptr.clone())), Some(Bool(true)));
        assert_eq!(eval("ne", Pointer(None), Some(ptr)), Some(Bool(true)));
        assert_eq!(
            eval("eq", Channel(Some(0)), Some(Channel(Some(1)))),
            Some(Bool(false))
        );
        assert_eq!(eval("eq", Pointer(None), Some(Nil)), Some(Bool(true)));
        assert_eq!(eval("eq", Nil, Some(Map(None))), Some(Bool(true)));
        assert_eq!(
            eval("ne", Callable("f".into()), Some(Nil)),
            Some(Bool(true))
        );
        assert_eq!(eval("lt", Nil, Some(Nil)), None);
        assert_eq!(eval("eq", Int(0), Some(Nil)), None);
    }

    #[test]
    fn strings_compare_as_bytes_and_respect_the_allocation_limit() {
        use Scalar::{Bool, Text};
        let byte = Text(vec![255]);
        assert_eq!(
            eval("gt", byte.clone(), Some(Text(vec![127]))),
            Some(Bool(true))
        );
        assert_eq!(
            eval("add", Text(vec![0]), Some(byte.clone())),
            Some(Text(vec![0, 255]))
        );
        assert_eq!(eval("add", Text(vec![0; 4096]), Some(byte)), None);
    }

    #[test]
    fn runtime_integer_operations_respect_width_and_sign() {
        let profile = Contracts::embedded().scalar("go").unwrap();
        let byte = Integer::unsigned(8);
        assert_eq!(
            apply(profile, "bit_not", (Int(3), None), (Some(byte), true)),
            Some(Int(252))
        );
        assert_eq!(eval("bit_not", Int(3), None), Some(Int(-4)));
        assert_eq!(eval("neg", Int(9), None), Some(Int(-9)));
        assert_eq!(eval(&profile.unary_plus, Int(-5), None), Some(Int(-5)));
        assert_eq!(eval("not", Int(4), None), None);
        assert_eq!(op("sub", (6, 2), byte, true), Some(Int(4)));
        assert_eq!(op("shr", (6, 1), byte, true), Some(Int(3)));
        assert_eq!(op("shl", (0, 128), byte, false), Some(Int(0)));
    }
}
