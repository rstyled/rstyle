//! The facts beyond an ordinary integer operation: accesses to elements, and how each block
//! evaluated while compiling ends if it's evaluated at all.
use super::accesses::Access;
use super::{
    Evaluator, Facts, Mode, Node, NodeKind, Outcome, Part, Policy, Setting, Status, Survey, rules,
};
use crate::runtime_bounds::contracts::{IntegerOutcomes, Overflow, RequiredConstants};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How a block evaluated while compiling ends, and what is in it. Its reaches are of the block's
/// own evaluation: whether a program needs the block is not said here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Constant {
    /// It raises when an operation every evaluation reaches does.
    pub status: Status,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub integer_outcomes: BTreeMap<String, Outcome>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub element_accesses: BTreeMap<String, Access>,
}

#[derive(Debug, Default)]
pub struct Elements {
    /// Keyed by access, outside the blocks below.
    pub accesses: BTreeMap<String, Access>,
    /// Keyed by block.
    pub constants: BTreeMap<String, Constant>,
}

pub fn elements(facts: &Facts<'_, '_>, setting: Setting<'_>) -> Elements {
    let rules = rules(facts);
    rules.map_or_else(Elements::default, |rules| surveyed(rules, setting))
}

fn surveyed(
    (eval, contract): (Evaluator<'_, '_, '_>, &IntegerOutcomes),
    setting: Setting<'_>,
) -> Elements {
    let body = Part {
        elements: eval.profile.element_accesses.as_ref(),
        ..Part::body(setting)
    };
    let mut found = Elements::default();
    let nodes = &eval.facts.body.function.nodes;
    if body.elements.is_some() && nodes.iter().any(might_access) {
        let mut survey = Survey::new(eval.clone(), contract, body, setting);
        survey.follow();
        found.accesses = survey.accesses();
    }
    let Some(required) = &eval.profile.required_constants else {
        return found;
    };
    for block in nodes.iter().filter(|node| is_constant(node, required)) {
        let part = Part {
            constant: Some(block),
            mode: match required.overflow {
                Overflow::Checked => Mode::Checked,
                Overflow::Wrapping => Mode::Wrapping,
            },
            policy: Policy::Always,
            ..body
        };
        let survey = Survey::new(eval.clone(), contract, part, setting);
        found.constants.insert(block.id.clone(), survey.constant());
    }
    found
}

fn might_access(node: &Node) -> bool {
    matches!(node.kind, NodeKind::IndexAccess | NodeKind::Call)
}

fn is_constant(node: &Node, required: &RequiredConstants) -> bool {
    let mut modifiers = node.modifiers.iter();
    node.kind == NodeKind::Block && modifiers.any(|name| required.modifiers.contains(name))
}

impl Survey<'_, '_, '_> {
    fn accesses(&self) -> BTreeMap<String, Access> {
        let nodes = self.eval.facts.body.function.nodes.iter();
        nodes
            .filter_map(|node| Some((node.id.clone(), self.access(node)?)))
            .collect()
    }

    fn constant(mut self) -> Constant {
        self.follow();
        let whole = self.part.constant.map(|block| block.id.as_str());
        let status = if whole.is_some_and(|id| self.forced.contains(id)) {
            Status::Completes
        } else if self.forced.iter().any(|id| self.raises(id)) {
            Status::Raises
        } else {
            Status::Unknown
        };
        Constant {
            status,
            integer_outcomes: self.outcomes(),
            element_accesses: self.accesses(),
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
