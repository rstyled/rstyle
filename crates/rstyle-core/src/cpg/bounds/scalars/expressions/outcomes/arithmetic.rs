//! The exact result of an integer operation, or why its type can't hold one. Operands
//! already fit their types. No operand is needed that the answer doesn't depend on.
use super::{Cause, Integer, narrow};
use std::fmt;

/// An integer of any modeled width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
    Small(i128),
    /// Only what doesn't fit above: the upper half of an unsigned 128-bit range.
    Large(u128),
}

impl Word {
    fn signed(self) -> Option<i128> {
        match self {
            Self::Small(n) => Some(n),
            Self::Large(_) => None,
        }
    }

    fn unsigned(self) -> Option<u128> {
        match self {
            Self::Small(n) => n.try_into().ok(),
            Self::Large(n) => Some(n),
        }
    }

    /// The bits an `i128` or a `u128` of this value holds.
    fn pattern(self) -> u128 {
        match self {
            Self::Small(n) => n as u128,
            Self::Large(n) => n,
        }
    }
}

impl From<i128> for Word {
    fn from(n: i128) -> Self {
        Self::Small(n)
    }
}

impl From<u128> for Word {
    fn from(n: u128) -> Self {
        n.try_into().map_or(Self::Large(n), Self::Small)
    }
}

impl fmt::Display for Word {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Small(n) => n.fmt(f),
            Self::Large(n) => n.fmt(f),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exact {
    Unknown,
    /// In range, with the result where both operands are known.
    Completes(Option<Word>),
    /// Out of range, with what the type's low bits hold where both operands are known.
    Fails(Cause, Option<Word>),
}

pub fn has(op: &str) -> bool {
    shifts(op) || matches!(op, "add" | "sub" | "mul" | "div" | "rem" | "neg")
}

pub fn shifts(op: &str) -> bool {
    matches!(op, "shl" | "shr")
}

pub fn exact(op: &str, operands: &[Option<Word>], ty: Integer) -> Exact {
    let known = match (op, operands) {
        ("neg", [Some(n)]) => sum("sub", (Word::Small(0), *n), ty),
        ("add" | "sub" | "mul", [Some(a), Some(b)]) => sum(op, (*a, *b), ty),
        ("div" | "rem", [a, Some(b)]) => quotient(op, (*a, *b), ty),
        ("shl" | "shr", [a, Some(distance)]) => Some(shift(op, (*a, *distance), ty)),
        _ => None,
    };
    known.unwrap_or(Exact::Unknown)
}

/// The value this one is the negation of, if the type has it.
pub fn negated(n: Word, ty: Integer) -> Option<Word> {
    match exact("neg", &[Some(n)], ty) {
        Exact::Completes(operand) => operand,
        Exact::Unknown | Exact::Fails(..) => None,
    }
}

fn sum(op: &str, (a, b): (Word, Word), ty: Integer) -> Option<Exact> {
    let (fits, low): (bool, Word) = if ty.bits == 128 && !ty.signed {
        let (a, b) = (a.unsigned()?, b.unsigned()?);
        let (total, low) = match op {
            "add" => (a.checked_add(b), a.wrapping_add(b)),
            "sub" => (a.checked_sub(b), a.wrapping_sub(b)),
            _ => (a.checked_mul(b), a.wrapping_mul(b)),
        };
        (total.is_some(), low.into())
    } else {
        let (a, b) = (a.signed()?, b.signed()?);
        let (total, low) = match op {
            "add" => (a.checked_add(b), a.wrapping_add(b)),
            "sub" => (a.checked_sub(b), a.wrapping_sub(b)),
            _ => (a.checked_mul(b), a.wrapping_mul(b)),
        };
        let low = reduce(low, ty);
        // A total that overflows here is outside every narrower type as well.
        (total == Some(low), low.into())
    };
    Some(if fits {
        Exact::Completes(Some(low))
    } else {
        Exact::Fails(Cause::ResultOutOfRange, Some(low))
    })
}

/// A divisor of zero settles the outcome for any dividend, as does any divisor but -1.
fn quotient(op: &str, (a, b): (Option<Word>, Word), ty: Integer) -> Option<Exact> {
    if b == Word::Small(0) {
        return Some(Exact::Fails(Cause::ZeroDivisor, None));
    }
    let least = i128::MIN >> (128 - u32::from(ty.bits));
    if b == Word::Small(-1) && ty.signed && a? == Word::Small(least) {
        return Some(Exact::Fails(Cause::QuotientOutOfRange, None));
    }
    Some(Exact::Completes(a.and_then(|a| {
        if ty.signed {
            let (a, b) = (a.signed()?, b.signed()?);
            let result = match op {
                "div" => a.checked_div(b),
                _ => a.checked_rem(b),
            };
            return result.map(Word::from);
        }
        let (a, b) = (a.unsigned()?, b.unsigned()?);
        let result = match op {
            "div" => a.checked_div(b),
            _ => a.checked_rem(b),
        };
        result.map(Word::from)
    })))
}

fn shift(op: &str, (a, distance): (Option<Word>, Word), ty: Integer) -> Exact {
    let bits = u128::from(ty.bits);
    let moved = |by: u128| {
        let a = a?;
        Some(match op {
            "shr" if ty.signed => Word::from(a.signed()? >> by),
            "shr" => Word::from(a.unsigned()? >> by),
            _ if ty.bits == 128 && !ty.signed => Word::from(a.unsigned()? << by),
            _ => reduce(a.signed()? << by, ty).into(),
        })
    };
    match distance.unsigned() {
        Some(by) if by < bits => Exact::Completes(moved(by)),
        // Every modeled width is a power of two, so the low bits of the distance are its mask.
        _ => Exact::Fails(
            Cause::DistanceOutOfRange,
            moved(distance.pattern() & (bits - 1)),
        ),
    }
}

fn reduce(n: i128, ty: Integer) -> i128 {
    if ty.bits < 128 { narrow(n, ty) } else { n }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTHS: [u8; 5] = [8, 16, 32, 64, 128];

    fn run(op: &str, a: i128, b: i128, ty: Integer) -> Exact {
        exact(op, &[Some(a.into()), Some(b.into())], ty)
    }

    fn byte(signed: bool) -> Integer {
        Integer { bits: 8, signed }
    }

    /// Compare every pair of bytes with the standard library's checked and wrapping forms.
    #[test]
    fn every_byte_pair_agrees_with_the_standard_library() {
        macro_rules! compare {
            ($ty:ty, $signed:expr) => {
                for a in <$ty>::MIN..=<$ty>::MAX {
                    for b in <$ty>::MIN..=<$ty>::MAX {
                        let actual = |op| run(op, a.into(), b.into(), byte($signed));
                        for (op, checked, low) in [
                            ("add", a.checked_add(b), a.wrapping_add(b)),
                            ("sub", a.checked_sub(b), a.wrapping_sub(b)),
                            ("mul", a.checked_mul(b), a.wrapping_mul(b)),
                        ] {
                            let low = Some(i128::from(low).into());
                            let want = match checked {
                                Some(_) => Exact::Completes(low),
                                None => Exact::Fails(Cause::ResultOutOfRange, low),
                            };
                            assert_eq!(actual(op), want, "{a} {op} {b}");
                        }
                        for (op, checked) in [("div", a.checked_div(b)), ("rem", a.checked_rem(b))]
                        {
                            let want = match checked {
                                Some(n) => Exact::Completes(Some(i128::from(n).into())),
                                None if b == 0 => Exact::Fails(Cause::ZeroDivisor, None),
                                None => Exact::Fails(Cause::QuotientOutOfRange, None),
                            };
                            assert_eq!(actual(op), want, "{a} {op} {b}");
                        }
                        let by = b as u32;
                        for (op, checked, low) in [
                            ("shl", a.checked_shl(by), a.wrapping_shl(by)),
                            ("shr", a.checked_shr(by), a.wrapping_shr(by)),
                        ] {
                            let low = Some(i128::from(low).into());
                            let want = match checked {
                                Some(_) => Exact::Completes(low),
                                None => Exact::Fails(Cause::DistanceOutOfRange, low),
                            };
                            assert_eq!(actual(op), want, "{a} {op} {b}");
                        }
                    }
                }
            };
        }
        compare!(i8, true);
        compare!(u8, false);
    }

    #[test]
    fn both_limits_of_every_width_are_exact() {
        for bits in WIDTHS {
            let ty = Integer { bits, signed: true };
            let least = i128::MIN >> (128 - u32::from(bits));
            let most = -(least + 1);
            for (op, a, b, low) in [
                ("add", most, 1, least),
                ("sub", least, 1, most),
                ("mul", least, -1, least),
                ("mul", most, 2, -2),
            ] {
                let failed = Exact::Fails(Cause::ResultOutOfRange, Some(low.into()));
                assert_eq!(run(op, a, b, ty), failed, "{bits} {op}");
            }
            assert_eq!(run("add", most, 0, ty), Exact::Completes(Some(most.into())));
            assert_eq!(
                run("mul", most, -1, ty),
                Exact::Completes(Some((-most).into()))
            );
            for op in ["div", "rem"] {
                assert_eq!(
                    run(op, least, -1, ty),
                    Exact::Fails(Cause::QuotientOutOfRange, None)
                );
                assert!(matches!(
                    run(op, least + 1, -1, ty),
                    Exact::Completes(Some(_))
                ));
            }
            let negated = |n| exact("neg", &[Some(Word::Small(n))], ty);
            assert_eq!(
                negated(least),
                Exact::Fails(Cause::ResultOutOfRange, Some(least.into()))
            );
            assert_eq!(negated(most), Exact::Completes(Some((-most).into())));
        }
    }

    #[test]
    fn an_unsigned_result_past_the_signed_range_is_still_exact() {
        let ty = Integer::unsigned(128);
        let half = i128::MAX;
        let doubled = u128::MAX - 1;
        assert_eq!(
            run("mul", half, 2, ty),
            Exact::Completes(Some(Word::Large(doubled)))
        );
        assert_eq!(
            run("shl", half, 1, ty),
            Exact::Completes(Some(Word::Large(doubled)))
        );
        let low = Some(Word::from((half as u128).wrapping_mul(3)));
        assert_eq!(
            run("mul", half, 3, ty),
            Exact::Fails(Cause::ResultOutOfRange, low)
        );
        let below = Some(Word::Large(u128::MAX));
        assert_eq!(
            run("sub", 0, 1, ty),
            Exact::Fails(Cause::ResultOutOfRange, below)
        );
        let one = Some(Word::Small(1));
        assert_eq!(
            run("shr", 1, 128, ty),
            Exact::Fails(Cause::DistanceOutOfRange, one)
        );
    }

    #[test]
    fn operands_past_the_signed_range_are_exact() {
        let ty = Integer::unsigned(128);
        let all = Word::Large(u128::MAX);
        let run = |op, a: Word, b: i128| exact(op, &[Some(a), Some(b.into())], ty);
        let low = Some(Word::Small(0));
        let over = Exact::Fails(Cause::ResultOutOfRange, low);
        assert_eq!(run("add", all, 1), over);
        let near = Word::from(u128::MAX - 1);
        assert_eq!(run("add", near, 1), Exact::Completes(Some(all)));
        assert_eq!(run("div", all, 1), Exact::Completes(Some(all)));
        assert_eq!(run("rem", all, 0), Exact::Fails(Cause::ZeroDivisor, None));
        assert_eq!(run("shr", all, 1), Exact::Completes(Some(i128::MAX.into())));
        assert_eq!(Word::from(7u128), Word::Small(7));

        // A distance has a type of its own, and only its low bits are its mask.
        let byte = exact("shl", &[Some(Word::Small(3)), Some(all)], byte(false));
        let low = Some(Word::Small(128));
        assert_eq!(byte, Exact::Fails(Cause::DistanceOutOfRange, low));
    }

    #[test]
    fn an_answer_needs_only_the_operands_it_depends_on() {
        let ty = byte(true);
        let some = |op, b| exact(op, &[None, Some(Word::Small(b))], ty);
        assert_eq!(some("div", 0), Exact::Fails(Cause::ZeroDivisor, None));
        assert_eq!(some("rem", 3), Exact::Completes(None));
        assert_eq!(some("div", -1), Exact::Unknown);
        assert_eq!(
            some("shl", 8),
            Exact::Fails(Cause::DistanceOutOfRange, None)
        );
        assert_eq!(some("shr", 7), Exact::Completes(None));
        assert_eq!(some("add", 0), Exact::Unknown);
        assert_eq!(
            exact("div", &[Some(Word::Small(1)), None], ty),
            Exact::Unknown
        );
        assert_eq!(
            exact("shl", &[Some(Word::Small(0)), None], ty),
            Exact::Unknown
        );
        assert_eq!(
            exact("bit_and", &[Some(Word::Small(1)); 2], ty),
            Exact::Unknown
        );
    }
}
