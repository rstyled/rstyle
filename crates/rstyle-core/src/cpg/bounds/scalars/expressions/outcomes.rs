//! How each built-in integer operation ends, conditional on evaluating it, and whether
//! every run of the body evaluates it. A result the operation can't give is told apart
//! from operands that aren't known. A language without a contract has no entries.
use super::{Evaluator, Facts, Kind, Node, NodeKind, Scalar, narrow};
use crate::cpg::comments::CommentSyntax;
use crate::cpg::model::{CfgEdge, Function};
use crate::runtime_bounds::Integer;
use crate::runtime_bounds::contracts::{Cause, IntegerOutcomes};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod arithmetic;
mod order;

const DEPTH: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub operation: String,
    pub operands: Vec<Operand>,
    /// The type the operation's result has.
    pub bits: u8,
    pub signed: bool,
    pub reach: Reach,
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<Cause>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<Policy>,
    /// What the operation gives when it completes or wraps, where the operands settle it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operand {
    pub node: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// The result is in range.
    Completes,
    /// The result is out of range and the unit reduces it to the type's width.
    Wraps,
    /// The operation has no result and control leaves it exceptionally.
    Raises,
    Unknown,
}

/// What decides how an operation with a cause ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    Always,
    UnitMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reach {
    /// Every run of the body evaluates it.
    Always,
    /// An operation every run evaluates first raises.
    Never,
    /// A branch, or something that might not complete, comes first.
    Unknown,
}

/// What a unit does with a result that is out of range. A mode that leaves it undefined,
/// or that this doesn't know, settles nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Checked,
    Wrapping,
    Unknown,
}

fn mode(overflow: &str) -> Mode {
    match overflow {
        "checked" => Mode::Checked,
        "wrapping" => Mode::Wrapping,
        _ => Mode::Unknown,
    }
}

/// What the document says of a body beyond its facts.
#[derive(Clone, Copy)]
pub struct Setting<'s> {
    pub overflow: &'s str,
    /// The body is all there, its children in the order they're evaluated. Otherwise something
    /// unseen could come first, so nothing is known to be reached.
    pub whole: bool,
    pub comments: &'s CommentSyntax,
}

/// Keyed by operation.
pub fn outcomes(facts: &Facts<'_, '_>, setting: Setting<'_>) -> BTreeMap<String, Outcome> {
    let Some(profile) = facts.tables.pure_expressions() else {
        return BTreeMap::new();
    };
    let Some(contract) = &profile.integer_outcomes else {
        return BTreeMap::new();
    };
    let eval = Evaluator {
        facts,
        profile,
        locals: Default::default(),
        parameters: Default::default(),
    };
    Survey::new(eval, contract, setting).collect()
}

/// The operations every run evaluates, in order, with the locals they leave bound.
struct Survey<'b, 'f, 'a> {
    eval: Evaluator<'b, 'f, 'a>,
    contract: &'b IntegerOutcomes,
    mode: Mode,
    /// Nodes that run elsewhere, such as while compiling, or later than their turn.
    apart: BTreeSet<&'a str>,
    /// What the tree and the text say is evaluated first, in order.
    line: Vec<&'a str>,
    /// The nodes from the entry on, while each has one successor and completes, and the flow
    /// agrees with the line.
    forced: BTreeSet<&'a str>,
    /// The nodes the flow puts after a forced node that raises.
    cut: BTreeSet<&'a str>,
}

impl<'b, 'f, 'a> Survey<'b, 'f, 'a> {
    fn new(
        eval: Evaluator<'b, 'f, 'a>,
        contract: &'b IntegerOutcomes,
        setting: Setting<'_>,
    ) -> Self {
        let apart = apart(eval.facts, contract);
        let line = if setting.whole {
            order::line(eval.facts, contract, setting.comments)
        } else {
            Vec::new()
        };
        Self {
            eval,
            contract,
            mode: mode(setting.overflow),
            apart,
            line,
            forced: BTreeSet::new(),
            cut: BTreeSet::new(),
        }
    }

    fn collect(mut self) -> BTreeMap<String, Outcome> {
        self.follow();
        let nodes = self.eval.facts.body.function.nodes.iter();
        nodes
            .filter_map(|node| Some((node.id.clone(), self.outcome(node)?)))
            .collect()
    }

    /// Finds what every run evaluates: the steps from the entry on that the line and the flow
    /// both have, each with one way in. Anything after such a step that raises never runs.
    fn follow(&mut self) {
        let flow = Flow::of(self.eval.facts.body.function);
        let path = self.walk(&flow);
        let line = self.line.iter().copied().enumerate();
        let agreed: Vec<_> = line
            .take_while(|(at, id)| path.get(id) == Some(at) && flow.has_one_way_in(id))
            .map(|(_, id)| id)
            .collect();
        if let Some(last) = agreed.last().filter(|_| agreed.len() == path.len())
            && self.raises(last)
        {
            self.cut = flow.after(last);
        }
        self.forced = agreed.into_iter().collect();
    }

    /// The nodes from the entry on, with their places, while the flow has one ordinary way on
    /// and each completes, and the first that doesn't. Binds each local on the way: a binding
    /// holds wherever its local is read.
    fn walk(&mut self, flow: &Flow<'a>) -> BTreeMap<&'a str, usize> {
        let mut path = BTreeMap::new();
        let mut at = self.eval.facts.body.function.cfg.entry.as_str();
        while let Some(id) = flow.only_way(at) {
            let Ok(node) = self.eval.facts.body.node(id) else {
                break;
            };
            if self.apart.contains(id) || path.contains_key(id) || !in_turn(node, &path) {
                break;
            }
            path.insert(id, path.len());
            // Only a single, ordinary way on lets the next node depend on this one alone.
            if !matches!(self.completion(node), Status::Completes | Status::Wraps) {
                break;
            }
            at = id;
        }
        path
    }

    fn raises(&self, id: &str) -> bool {
        let node = self.eval.facts.body.node(id).ok();
        node.and_then(|node| self.outcome(node))
            .is_some_and(|outcome| outcome.status == Status::Raises)
    }

    /// Whether a node on the way ends. Values here are primitive, so leaving a scope runs
    /// nothing.
    fn completion(&mut self, node: &'a Node) -> Status {
        if let Some(outcome) = self.outcome(node) {
            return outcome.status;
        }
        let primitive = self.eval.kind(node).is_some();
        let ends = match node.kind {
            NodeKind::Literal
            | NodeKind::Identifier
            | NodeKind::PatternBinding
            | NodeKind::PatternWildcard => primitive,
            NodeKind::Cast => primitive && self.primitive_operands(node),
            NodeKind::Operator => {
                primitive
                    && self
                        .eval
                        .operator(node)
                        .is_some_and(|op| !arithmetic::has(op))
                    && self.primitive_operands(node)
            }
            NodeKind::LocalDeclaration => primitive && self.bind(node),
            NodeKind::Block => node.label.is_none() && !node.synthetic,
            NodeKind::ExpressionStatement => !node.synthetic,
            _ => false,
        };
        if ends {
            Status::Completes
        } else {
            Status::Unknown
        }
    }

    fn primitive_operands(&self, node: &Node) -> bool {
        let body = self.eval.facts.body;
        node.children
            .iter()
            .all(|id| body.node(id).is_ok_and(|n| self.eval.kind(n).is_some()))
    }

    /// A declaration whose initializer isn't known still completes: its reads stay unknown.
    fn bind(&mut self, node: &Node) -> bool {
        let mut scope = self.eval.clone();
        if scope.declare(node, DEPTH).is_some() {
            self.eval = scope;
        }
        node.children.len() == 2
    }

    fn reach(&self, node: &Node) -> Reach {
        if self.forced.contains(node.id.as_str()) {
            Reach::Always
        } else if self.cut.contains(node.id.as_str()) {
            Reach::Never
        } else {
            Reach::Unknown
        }
    }

    fn outcome(&self, node: &Node) -> Option<Outcome> {
        if node.kind != NodeKind::Operator || self.apart.contains(node.id.as_str()) {
            return None;
        }
        let op = self.eval.operator(node).filter(|op| arithmetic::has(op))?;
        let Kind::Int(ty) = self.eval.kind(node)? else {
            return None;
        };
        let mut operands = self.operands(node, op, ty)?;
        let exact = if let Some(n) = self.negated_literal(node, op) {
            operands[0].1 = arithmetic::negated(n, ty);
            arithmetic::Exact::Completes(Some(n))
        } else {
            let values: Vec<_> = operands.iter().map(|(_, value)| *value).collect();
            arithmetic::exact(op, &values, ty)
        };
        let (status, cause, policy, result) = self.settle(exact);
        Some(Outcome {
            operation: op.into(),
            operands: operands
                .into_iter()
                .map(|(node, value)| Operand {
                    node: node.id.clone(),
                    value: value.map(|n| n.to_string()),
                })
                .collect(),
            bits: ty.bits,
            signed: ty.signed,
            reach: self.reach(node),
            status,
            cause,
            policy,
            result,
        })
    }

    /// The operands in order. Only a shift's distance can have another integer type.
    fn operands(
        &self,
        node: &Node,
        op: &str,
        ty: Integer,
    ) -> Option<Vec<(&'a Node, Option<arithmetic::Word>)>> {
        let body = self.eval.facts.body;
        let count = if op == "neg" { 1 } else { 2 };
        if node.children.len() != count {
            return None;
        }
        let nodes = node.children.iter().enumerate();
        nodes
            .map(|(at, id)| {
                let operand = body.node(id).ok()?;
                let Kind::Int(own) = self.eval.kind(operand)? else {
                    return None;
                };
                let distance = at == 1 && arithmetic::shifts(op);
                if own != ty && !distance {
                    return None;
                }
                let value = self.eval.value(operand, DEPTH);
                let value = value.and_then(Scalar::into_integer);
                let value = value.map(arithmetic::Word::from);
                Some((operand, value.or_else(|| large_literal(operand, own))))
            })
            .collect()
    }

    /// The sign belongs to the literal: a minimum is written as one more than the maximum,
    /// which is no value of the type.
    fn negated_literal(&self, node: &Node, op: &str) -> Option<arithmetic::Word> {
        let operand = self.eval.facts.body.node(node.children.first()?).ok()?;
        if op != "neg" || operand.kind != NodeKind::Literal {
            return None;
        }
        let value = self.eval.value(node, DEPTH)?.into_integer()?;
        Some(arithmetic::Word::from(value))
    }

    fn settle(
        &self,
        exact: arithmetic::Exact,
    ) -> (Status, Option<Cause>, Option<Policy>, Option<String>) {
        let (cause, wrapped) = match exact {
            arithmetic::Exact::Unknown => return (Status::Unknown, None, None, None),
            arithmetic::Exact::Completes(n) => {
                return (Status::Completes, None, None, n.map(|n| n.to_string()));
            }
            arithmetic::Exact::Fails(cause, wrapped) => (cause, wrapped),
        };
        if self.contract.always.contains(&cause) {
            return (Status::Raises, Some(cause), Some(Policy::Always), None);
        }
        if !self.contract.by_mode.contains(&cause) {
            return (Status::Unknown, Some(cause), None, None);
        }
        let defined = match cause {
            Cause::ResultOutOfRange => true,
            Cause::DistanceOutOfRange => self.contract.masked_distance,
            Cause::ZeroDivisor | Cause::QuotientOutOfRange => false,
        };
        let policy = Some(Policy::UnitMode);
        match self.mode {
            Mode::Checked => (Status::Raises, Some(cause), policy, None),
            Mode::Wrapping if defined => {
                let result = wrapped.map(|n| n.to_string());
                (Status::Wraps, Some(cause), policy, result)
            }
            Mode::Wrapping | Mode::Unknown => (Status::Unknown, Some(cause), policy, None),
        }
    }
}

/// Whether the flow has already evaluated what the tree says a node needs. If it hasn't,
/// the flow is missing something that comes first.
fn in_turn(node: &Node, seen: &BTreeMap<&str, usize>) -> bool {
    let needed = match node.kind {
        // The initializer comes last, and the pattern is bound after it.
        NodeKind::LocalDeclaration => node.children.get(1..).unwrap_or_default(),
        _ => &node.children,
    };
    needed.iter().all(|id| seen.contains_key(id.as_str()))
}

/// A literal the evaluator's signed values can't hold.
fn large_literal(node: &Node, ty: Integer) -> Option<arithmetic::Word> {
    if node.kind != NodeKind::Literal || ty != Integer::unsigned(128) {
        return None;
    }
    Some(node.value.as_ref()?.integer_magnitude()?.into())
}

/// The control flow of a body, by the nodes its edges join.
struct Flow<'a> {
    out: BTreeMap<&'a str, Vec<&'a CfgEdge>>,
    ways_in: BTreeMap<&'a str, usize>,
}

impl<'a> Flow<'a> {
    fn of(function: &'a Function) -> Self {
        let mut out: BTreeMap<_, Vec<_>> = BTreeMap::new();
        let mut ways_in = BTreeMap::new();
        for edge in &function.cfg.edges {
            out.entry(edge.source.as_str()).or_default().push(edge);
            *ways_in.entry(edge.target.as_str()).or_default() += 1;
        }
        Self { out, ways_in }
    }

    fn only_way(&self, from: &str) -> Option<&'a str> {
        match self.out.get(from)?.as_slice() {
            [edge] if edge.kind == "normal" => Some(&edge.target),
            _ => None,
        }
    }

    fn has_one_way_in(&self, id: &str) -> bool {
        self.ways_in.get(id) == Some(&1)
    }

    /// The nodes this leads to from one that raises. A flow that comes back to it says it can
    /// run twice, so then nothing is known to be cut off.
    fn after(&self, from: &str) -> BTreeSet<&'a str> {
        let mut found = BTreeSet::new();
        let mut waiting = vec![from];
        while let Some(at) = waiting.pop() {
            for edge in self.out.get(at).into_iter().flatten() {
                if found.insert(edge.target.as_str()) {
                    waiting.push(&edge.target);
                }
            }
        }
        if found.contains(from) {
            found.clear();
        }
        found
    }
}

/// What a block with an unlisted modifier holds.
fn apart<'a>(facts: &Facts<'_, 'a>, contract: &IntegerOutcomes) -> BTreeSet<&'a str> {
    let mut found = BTreeSet::new();
    let mut waiting: Vec<&'a Node> = facts
        .body
        .function
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::Block | NodeKind::Closure))
        .filter(|node| {
            let known = &contract.transparent_modifiers;
            node.modifiers.iter().any(|name| !known.contains(name))
        })
        .collect();
    while let Some(node) = waiting.pop() {
        if found.insert(node.id.as_str()) {
            let children = node.children.iter();
            waiting.extend(children.filter_map(|id| facts.body.node(id).ok()));
        }
    }
    found
}

#[cfg(test)]
mod tests;
