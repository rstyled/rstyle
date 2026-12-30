//! The branches whose condition is written as `true` or `false`, so that one arm never runs.

use super::flow::whole;
use super::model::{Coverage, Function, Node, NodeKind};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// An `if` that takes the same arm whenever it runs, in a program built with the configuration of
/// the unit: another one can expand to another literal. An arm it doesn't have is left out.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SettledBranch {
    pub branch: String,
    pub condition: String,
    /// The condition, as the producer records its value.
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
}

/// The branches both the tree and the control flow settle. The literal has to be the
/// condition, and nothing but the edge it rules out may lead into the arm it rules out.
pub fn inspect(coverage: &Coverage, function: &Function) -> Vec<SettledBranch> {
    if !whole(coverage, function) {
        return Vec::new();
    }
    let nodes: HashMap<_, _> = function
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let written = function
        .nodes
        .iter()
        .filter_map(|node| literal(node, &nodes));
    written
        .filter(|branch| follows(function, branch, &nodes) == Some(true))
        .collect()
}

/// A branch on a literal, with the arm its tree gives to each value.
fn literal(branch: &Node, nodes: &HashMap<&str, &Node>) -> Option<SettledBranch> {
    let [condition, then, rest @ ..] = &branch.children[..] else {
        return None;
    };
    let literal = nodes.get(condition.as_str())?;
    let value = literal.value.as_ref()?;
    if (branch.kind, literal.kind) != (NodeKind::If, NodeKind::Literal)
        || value.kind != "bool"
        || rest.len() > 1
    {
        return None;
    }
    let (then, other) = (Some(then.clone()), rest.first().cloned());
    let settled = value.scalar_text()?;
    let (taken, skipped) = match settled {
        "true" => (then, other),
        "false" => (other, then),
        _ => return None,
    };
    Some(SettledBranch {
        branch: branch.id.clone(),
        condition: condition.clone(),
        value: settled.to_owned(),
        taken,
        skipped,
    })
}

/// Whether the control flow agrees: each edge out of the condition enters its own arm, and
/// without the one ruled out no node of that arm is reached.
fn follows(
    function: &Function,
    branch: &SettledBranch,
    nodes: &HashMap<&str, &Node>,
) -> Option<bool> {
    let out = |kind: &str| {
        let mut edges = function
            .cfg
            .edges
            .iter()
            .filter(|edge| edge.source == branch.condition && edge.kind == kind);
        edges.next().filter(|_| edges.next().is_none())
    };
    let (when_true, when_false) = (out("true")?, out("false")?);
    let (kept, ruled_out) = match branch.value.as_str() {
        "true" => (when_true, when_false),
        _ => (when_false, when_true),
    };
    let [taken, skipped] =
        [&branch.taken, &branch.skipped].map(|arm| Some(subtree(arm.as_deref()?, nodes)));
    let enters = |arm: &Option<HashSet<&str>>, node: &str| {
        arm.as_ref().is_none_or(|nodes| nodes.contains(node))
    };
    let reached = reached(function, &ruled_out.id);
    let runs = |arm: &HashSet<&str>| arm.iter().any(|node| reached.contains(node));
    Some(
        enters(&taken, &kept.target)
            && enters(&skipped, &ruled_out.target)
            && !skipped.is_some_and(|arm| runs(&arm)),
    )
}

fn subtree<'a>(root: &'a str, nodes: &HashMap<&'a str, &'a Node>) -> HashSet<&'a str> {
    closed([root], |id| {
        let node = nodes.get(id).copied();
        node.into_iter()
            .flat_map(|node| node.children.iter().map(String::as_str))
            .collect()
    })
}

/// What the entry leads to without one edge.
fn reached<'a>(function: &'a Function, without: &str) -> HashSet<&'a str> {
    let mut next: HashMap<&str, Vec<&str>> = HashMap::new();
    for edge in &function.cfg.edges {
        if edge.id != without {
            next.entry(&edge.source).or_default().push(&edge.target);
        }
    }
    closed([function.cfg.entry.as_str()], |id| {
        next.get(id).cloned().unwrap_or_default()
    })
}

/// `start` and everything `next` leads to from there.
fn closed<'a>(start: [&'a str; 1], next: impl Fn(&'a str) -> Vec<&'a str>) -> HashSet<&'a str> {
    let mut found = HashSet::from(start);
    let mut open = Vec::from(start);
    while let Some(id) = open.pop() {
        open.extend(next(id).into_iter().filter(|id| found.insert(id)));
    }
    found
}

#[cfg(test)]
mod tests;
