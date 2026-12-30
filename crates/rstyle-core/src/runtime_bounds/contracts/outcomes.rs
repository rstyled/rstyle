//! How a language ends a built-in integer operation that has no ordinary result.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Why an integer operation has no ordinary result in its own type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    ZeroDivisor,
    /// The quotient of a division, or of the division a remainder comes from.
    QuotientOutOfRange,
    /// The result of an addition, a subtraction, a multiplication or a negation.
    ResultOutOfRange,
    /// A shift distance that is negative or not less than the shifted type's width.
    DistanceOutOfRange,
}

/// A cause in neither list has no stated outcome, so its operations stay unknown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntegerOutcomes {
    /// Causes that raise in every unit.
    pub always: BTreeSet<Cause>,
    /// Causes that raise in a unit that checks overflow and wrap in one that doesn't.
    pub by_mode: BTreeSet<Cause>,
    /// A wrapped shift keeps the low bits of its distance.
    #[serde(default)]
    pub masked_distance: bool,
    /// Block modifiers under which an operation still runs in turn, in the unit's mode.
    #[serde(default)]
    pub transparent_modifiers: BTreeSet<String>,
    /// Operators that evaluate each operand once, left to right, before they act, with the
    /// token each is written as. Whether anything after another operator runs is unknown.
    #[serde(default)]
    pub in_order: BTreeMap<String, String>,
}

impl IntegerOutcomes {
    pub(super) fn validate(&self) -> Result<(), String> {
        if let Some(cause) = self.always.intersection(&self.by_mode).next() {
            return Err(format!(
                "{cause:?} both follows and ignores the unit's mode"
            ));
        }
        if let Some((name, token)) = self.in_order.iter().find(|(_, text)| !token(text)) {
            return Err(format!("{name} is written as {token:?}, which is no token"));
        }
        Ok(())
    }
}

/// Whether `text` can be a token between operands.
pub(super) fn token(text: &str) -> bool {
    let blank = |c: char| c.is_alphanumeric() || c.is_whitespace();
    !text.is_empty() && !text.contains(blank)
}

#[cfg(test)]
mod tests {
    use super::super::Contracts;

    fn parse(always: &str, by_mode: &str) -> Result<Contracts, String> {
        Contracts::parse_all(&[&text(always, by_mode)])
    }

    fn text(always: &str, by_mode: &str) -> String {
        format!(
            r#"
schema = "rstyle.library-contracts/1"
namespace = "example"
[pure_expressions]
producer = {{ name = "frontend", versions = ["1"] }}
types = []
operators = []
casts = []
[pure_expressions.integer_outcomes]
always = [{always}]
by_mode = [{by_mode}]
"#
        )
    }

    #[test]
    fn a_cause_has_one_policy() {
        assert!(parse(r#""zero_divisor""#, r#""result_out_of_range""#).is_ok());
        let reason = parse(r#""zero_divisor""#, r#""zero_divisor""#).unwrap_err();
        assert!(reason.contains("ZeroDivisor"), "{reason}");
        assert!(parse(r#""sometimes""#, "").is_err());
    }

    #[test]
    fn an_operator_in_order_is_written_as_a_token() {
        let with = |token: &str| {
            let table = format!("[pure_expressions.integer_outcomes.in_order]\nadd = {token:?}");
            super::super::Contracts::parse_all(&[&format!("{}{table}\n", text("", ""))])
        };
        assert!(with("+").is_ok());
        for token in ["", " ", "+ ", "plus"] {
            assert!(with(token).is_err(), "{token:?}");
        }
    }
}
