//! A repeat expression evaluates a constant operand once for each element it makes.
use serde::Deserialize;
use std::collections::BTreeSet;

/// The repeat form of a fixed sequence, `repeat`, evaluates an operand that is a constant once
/// for each element of the sequence's length, so not at all when the length is 0. A constant is
/// a block with one of `blocks`' modifiers, or a path resolved to a declaration the `identity`
/// fact's `declaration_kind` names one of `items`. Any other operand is evaluated once whatever
/// the length, and nothing is said of it here.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepeatDemand {
    /// The original kind of the repeat form.
    pub repeat: String,
    /// The modifiers of a block evaluated as a constant.
    pub blocks: BTreeSet<String>,
    /// The declaration fact, and the key in it, that name what a definition declares.
    pub identity: String,
    pub declaration_kind: String,
    /// The declaration kinds that are constant items, not constant parameters.
    pub items: BTreeSet<String>,
}

impl RepeatDemand {
    /// Every role names something, and a block evaluated as a constant isn't one run in turn.
    pub(super) fn validate(&self, profile: &super::PureExpressions) -> Result<(), String> {
        let named = [&self.repeat, &self.identity, &self.declaration_kind];
        let sets = [&self.blocks, &self.items];
        if named.iter().any(|role| role.trim().is_empty())
            || sets.iter().all(|set| set.is_empty())
            || sets
                .iter()
                .flat_map(|set| set.iter())
                .any(|role| role.trim().is_empty())
        {
            return Err("A repeat demand needs its form, identity and constants named".into());
        }
        let outcomes = profile.integer_outcomes.as_ref();
        let runs = outcomes.map(|outcomes| &outcomes.transparent_modifiers);
        match runs.and_then(|runs| self.blocks.intersection(runs).next()) {
            Some(name) => Err(format!(
                "a {name:?} block is both a constant and run in turn"
            )),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Contracts;

    const DECLARATIONS: &str = r#"
schema = "rstyle.library-contracts/1"
namespace = "example"
[pure_expressions]
producer = { name = "frontend", versions = ["1"] }
types = []
operators = []
casts = []
[pure_expressions.integer_outcomes]
always = []
by_mode = []
transparent_modifiers = ["plain"]
[pure_expressions.repeat_demand]
repeat = "repeated"
blocks = ["early"]
identity = "example:identity"
declaration_kind = "declares"
items = ["Fixed"]
"#;

    #[test]
    fn a_repeat_demand_needs_every_role_named() {
        assert!(Contracts::parse_all(&[DECLARATIONS]).is_ok());
        for (from, to) in [
            ("repeat = \"repeated\"", "repeat = \" \""),
            ("identity = \"example:identity\"", "identity = \"\""),
            ("declaration_kind = \"declares\"", "declaration_kind = \"\""),
            ("blocks = [\"early\"]", "blocks = [\"\"]"),
        ] {
            let text = DECLARATIONS.replace(from, to);
            assert!(Contracts::parse_all(&[&text]).is_err(), "{to}");
        }
        let neither = DECLARATIONS
            .replace("blocks = [\"early\"]", "blocks = []")
            .replace("items = [\"Fixed\"]", "items = []");
        assert!(Contracts::parse_all(&[&neither]).is_err());
        let blocks_only = DECLARATIONS.replace("items = [\"Fixed\"]", "items = []");
        assert!(Contracts::parse_all(&[&blocks_only]).is_ok());
    }

    #[test]
    fn a_block_run_in_turn_is_not_a_constant() {
        let text = DECLARATIONS.replace("blocks = [\"early\"]", "blocks = [\"plain\"]");
        let error = Contracts::parse_all(&[&text]).unwrap_err();
        assert!(error.contains("run in turn"), "{error}");
        let unknown = DECLARATIONS.replace("items = [\"Fixed\"]", "items = [\"Fixed\"]\nother = 1");
        assert!(Contracts::parse_all(&[&unknown]).is_err());
    }
}
