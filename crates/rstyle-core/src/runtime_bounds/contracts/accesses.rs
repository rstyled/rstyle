//! How a language reads one element of a sequence, and what it does with a constant it evaluates
//! while compiling.
use super::IntegerOutcomes;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElementAccesses {
    /// An index that is negative or not less than the length raises in every unit. Otherwise
    /// how it ends is unknown.
    pub checked_index: bool,
    /// The key of the integer type a single element is read by.
    pub index: String,
    /// The key of a sequence whose type doesn't give its length.
    pub view: String,
    /// The token a shared borrow is written with.
    pub borrow: String,
    /// Library methods that give the element when there is one and an empty value otherwise.
    #[serde(default)]
    pub lookups: BTreeMap<String, Lookup>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lookup {
    /// The name a call to it is written with.
    pub written: String,
    /// The key of the type it gives, whose only argument is a shared borrow of the element.
    pub result: String,
}

/// Blocks evaluated while compiling, where an operation that would raise is an error.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequiredConstants {
    /// The modifiers such a block has.
    pub modifiers: BTreeSet<String>,
    /// What happens in one to a result that is out of range, whatever the unit does.
    pub overflow: Overflow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Overflow {
    Checked,
    Wrapping,
}

impl ElementAccesses {
    pub(super) fn validate(&self, namespace: &str) -> Result<(), String> {
        let results = self.lookups.values().map(|lookup| &lookup.result);
        let keys = [&self.index, &self.view].into_iter();
        let mut keys = keys.chain(self.lookups.keys()).chain(results);
        if let Some(key) = keys.find(|key| !super::argument_reads::qualified(namespace, key)) {
            return Err(format!("element access key {key:?} isn't in {namespace}"));
        }
        if !super::outcomes::token(&self.borrow) {
            let borrow = &self.borrow;
            return Err(format!(
                "a borrow is written as {borrow:?}, which is no token"
            ));
        }
        let mut names = self.lookups.values().map(|lookup| &lookup.written);
        match names.find(|name| !word(name)) {
            Some(name) => Err(format!("a lookup is written as {name:?}, which is no word")),
            None => Ok(()),
        }
    }
}

impl RequiredConstants {
    /// A block either runs in turn or is evaluated while compiling.
    pub(super) fn validate(&self, outcomes: &IntegerOutcomes) -> Result<(), String> {
        let runs = &outcomes.transparent_modifiers;
        match self.modifiers.intersection(runs).next() {
            Some(name) => Err(format!(
                "a {name:?} block is both a constant and run in turn"
            )),
            None => Ok(()),
        }
    }
}

fn word(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::super::Contracts;

    const HEADER: &str = r#"
schema = "rstyle.library-contracts/1"
namespace = "example"
[pure_expressions]
producer = { name = "frontend", versions = ["1"] }
types = []
operators = []
casts = []
"#;

    const OUTCOMES: &str = r#"
[pure_expressions.integer_outcomes]
always = []
by_mode = []
transparent_modifiers = ["plain"]
"#;

    const ACCESSES: &str = r#"
[pure_expressions.element_accesses]
checked_index = true
index = "example:count"
view = "example:view"
borrow = "&"
[pure_expressions.element_accesses.lookups]
"example:view.find" = { written = "find", result = "example:maybe" }
"#;

    const CONSTANTS: &str = r#"
[pure_expressions.required_constants]
modifiers = ["early"]
overflow = "checked"
"#;

    fn parse(parts: &[&str]) -> Result<Contracts, String> {
        Contracts::parse_all(&[&format!("{HEADER}{}", parts.concat())])
    }

    #[test]
    fn both_sections_need_the_outcomes_they_extend() {
        assert!(parse(&[OUTCOMES, ACCESSES, CONSTANTS]).is_ok());
        assert!(parse(&[OUTCOMES, ACCESSES]).is_ok());
        assert!(parse(&[OUTCOMES, CONSTANTS]).is_ok());
        assert!(parse(&[ACCESSES]).is_err());
        assert!(parse(&[CONSTANTS]).is_err());
    }

    #[test]
    fn a_role_that_cannot_be_matched_is_refused() {
        for (from, to) in [
            (r#""example:count""#, r#""other:count""#),
            (r#""example:count""#, r#""count""#),
            (r#""example:view""#, r#""example:""#),
            (r#""example:view.find""#, r#""other:view.find""#),
            (r#""example:maybe""#, r#""maybe""#),
            (r#"borrow = "&""#, r#"borrow = """#),
            (r#"borrow = "&""#, r#"borrow = "ref""#),
            (r#"written = "find""#, r#"written = "find(""#),
            (r#"written = "find""#, r#"written = """#),
            ("checked_index = true", ""),
        ] {
            let changed = ACCESSES.replacen(from, to, 1);
            assert_ne!(changed, ACCESSES);
            assert!(parse(&[OUTCOMES, &changed]).is_err(), "{from} to {to}");
        }
    }

    #[test]
    fn a_constant_does_not_run_in_turn() {
        for (from, to) in [("early", "plain"), ("checked", "sometimes")] {
            let changed = CONSTANTS.replacen(from, to, 1);
            assert!(parse(&[OUTCOMES, &changed]).is_err(), "{from} to {to}");
        }
    }
}
