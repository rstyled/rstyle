//! How each built-in integer operation ends, conditional on evaluating it, and whether
//! every run of the body evaluates it. A result the operation can't give is told apart
//! from operands that aren't known. A language without a contract has no entries.
use super::{Evaluator, Facts, Kind, Node, NodeKind, Scalar, narrow};
use crate::cpg::comments::CommentSyntax;
use crate::cpg::model::{CfgEdge, Function};
use crate::runtime_bounds::Integer;
use crate::runtime_bounds::contracts::{Cause, ElementAccesses, IntegerOutcomes};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod accesses;
mod arithmetic;
mod constants;
mod order;
mod sequences;

pub use accesses::Access;
pub use constants::{Constant, elements};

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
    let Some((eval, contract)) = rules(facts) else {
        return BTreeMap::new();
    };
    let mut survey = Survey::new(eval, contract, Part::body(setting), setting);
    survey.follow();
    survey.by_node(Survey::outcome)
}

/// An evaluator with no locals bound, and the language's contract if it has one.
fn rules<'b, 'f, 'a>(
    facts: &'b Facts<'f, 'a>,
) -> Option<(Evaluator<'b, 'f, 'a>, &'b IntegerOutcomes)> {
    let profile = facts.tables.pure_expressions()?;
    let contract = profile.integer_outcomes.as_ref()?;
    let eval = Evaluator {
        facts,
        profile,
        locals: Default::default(),
        parameters: Default::default(),
    };
    Some((eval, contract))
}

/// What a survey is of.
#[derive(Clone, Copy)]
struct Part<'b, 'a> {
    /// The rules for accesses to elements, in a survey that follows those too.
    elements: Option<&'b ElementAccesses>,
    /// A block evaluated while compiling. Otherwise the survey is of the body, outside those.
    constant: Option<&'a Node>,
    mode: Mode,
    /// What decides the mode.
    policy: Policy,
}

impl Part<'_, '_> {
    fn body(setting: Setting<'_>) -> Self {
        Self {
            elements: None,
            constant: None,
            mode: mode(setting.overflow),
            policy: Policy::UnitMode,
        }
    }
}

/// The operations every run evaluates, in order, with the locals they leave bound.
struct Survey<'b, 'f, 'a> {
    eval: Evaluator<'b, 'f, 'a>,
    contract: &'b IntegerOutcomes,
    part: Part<'b, 'a>,
    /// The lengths of the views that locals hold, by the pattern that binds each.
    views: BTreeMap<&'a str, u64>,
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
        part: Part<'b, 'a>,
        setting: Setting<'_>,
    ) -> Self {
        let apart = apart(eval.facts, contract, part.constant);
        let line = if setting.whole {
            order::line(eval.facts, contract, setting.comments, part)
        } else {
            Vec::new()
        };
        Self {
            eval,
            contract,
            part,
            views: BTreeMap::new(),
            apart,
            line,
            forced: BTreeSet::new(),
            cut: BTreeSet::new(),
        }
    }

    /// What `answer` gives for each node, keyed by node. A node without an answer has no entry.
    fn by_node<T>(&self, answer: impl Fn(&Self, &Node) -> Option<T>) -> BTreeMap<String, T> {
        let nodes = self.eval.facts.body.function.nodes.iter();
        nodes
            .filter_map(|node| Some((node.id.clone(), answer(self, node)?)))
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
        let entry = &self.eval.facts.body.function.cfg.entry;
        let mut next = match self.part.constant {
            // A constant doesn't wait for what the body does before it.
            Some(_) => self.line.first().copied(),
            None => flow.only_way(entry),
        };
        while let Some(id) = next {
            let Ok(node) = self.eval.facts.body.node(id) else {
                break;
            };
            if self.apart.contains(id) || path.contains_key(id) || !self.in_turn(node, &path) {
                break;
            }
            path.insert(id, path.len());
            // Only a single, ordinary way on lets the next node depend on this one alone.
            if !matches!(self.completion(node), Status::Completes | Status::Wraps) {
                break;
            }
            next = flow.only_way(id);
        }
        path
    }

    /// Whether the flow has already evaluated what the tree says a node needs. If it hasn't,
    /// the flow is missing something that comes first.
    fn in_turn(&self, node: &Node, seen: &BTreeMap<&str, usize>) -> bool {
        let needed = match node.kind {
            // The initializer comes last, and the pattern is bound after it.
            NodeKind::LocalDeclaration => node.children.get(1..).unwrap_or_default(),
            _ => &node.children,
        };
        let body = self.eval.facts.body;
        let written = |id: &str| body.node(id).is_ok_and(sequences::written_type);
        needed.iter().all(|id| {
            seen.contains_key(id.as_str()) || (self.part.elements.is_some() && written(id))
        })
    }

    fn raises(&self, id: &str) -> bool {
        let node = self.eval.facts.body.node(id).ok();
        node.and_then(|node| self.ending(node)) == Some(Status::Raises)
    }

    /// How a node that might raise ends if it's evaluated.
    fn ending(&self, node: &Node) -> Option<Status> {
        let integer = self.outcome(node).map(|outcome| outcome.status);
        integer.or_else(|| Some(self.access(node)?.status))
    }

    /// Whether a node on the way ends. Values here are primitive, so leaving a scope runs
    /// nothing.
    fn completion(&mut self, node: &'a Node) -> Status {
        if let Some(status) = self.ending(node) {
            return status;
        }
        if self.holds(node) {
            return Status::Completes;
        }
        let primitive = self.eval.kind(node).is_some();
        let ends = match node.kind {
            NodeKind::Literal | NodeKind::PatternBinding | NodeKind::PatternWildcard => primitive,
            NodeKind::Identifier => primitive && self.settled(node),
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

    /// Reading a named constant evaluates it, so a constant that reads one whose value isn't
    /// known might not complete. A body reads it only once compiling has given it a value.
    fn settled(&self, node: &Node) -> bool {
        self.part.constant.is_none()
            || self.eval.facts.local(node).is_some()
            || self.eval.value(node, DEPTH).is_some()
    }

    fn primitive_operands(&self, node: &Node) -> bool {
        let body = self.eval.facts.body;
        node.children
            .iter()
            .all(|id| body.node(id).is_ok_and(|n| self.eval.kind(n).is_some()))
    }

    /// A declaration whose initializer isn't known still completes: its reads stay unknown.
    fn bind(&mut self, node: &Node) -> bool {
        let [pattern, _] = node.children.as_slice() else {
            return false;
        };
        let mut scope = self.eval.clone();
        if self.keeps(pattern) && scope.declare(node, DEPTH).is_some() {
            self.eval = scope;
        }
        true
    }

    /// Whether a local's only write is its declaration. In a body the accesses say so. They
    /// might leave out what a constant writes, so there the local must be one that can't change.
    fn keeps(&self, pattern: &str) -> bool {
        let fixed = |pattern| {
            let symbol = self.eval.binding_symbol(&[pattern]);
            symbol.is_some_and(|symbol| !symbol.mutable)
        };
        self.part.constant.is_none() || self.eval.facts.body.node(pattern).is_ok_and(fixed)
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
        let policy = Some(self.part.policy);
        match self.part.mode {
            Mode::Checked => (Status::Raises, Some(cause), policy, None),
            Mode::Wrapping if defined => {
                let result = wrapped.map(|n| n.to_string());
                (Status::Wraps, Some(cause), policy, result)
            }
            Mode::Wrapping | Mode::Unknown => (Status::Unknown, Some(cause), policy, None),
        }
    }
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

/// What a block with an unlisted modifier holds. For a constant, also what is around it, and what
/// a closure in it holds: that runs when the closure is called, in the unit's mode.
fn apart<'a>(
    facts: &Facts<'_, 'a>,
    contract: &IntegerOutcomes,
    constant: Option<&'a Node>,
) -> BTreeSet<&'a str> {
    let nodes = &facts.body.function.nodes;
    let part = constant.map(|block| below(facts, vec![block]));
    let blocks = nodes
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::Block | NodeKind::Closure))
        .filter(|node| {
            let known = &contract.transparent_modifiers;
            let later = constant.is_some() && node.kind == NodeKind::Closure;
            later || node.modifiers.iter().any(|name| !known.contains(name))
        })
        .filter(|node| constant.is_none_or(|block| block.id != node.id))
        .filter(|node| {
            part.as_ref()
                .is_none_or(|part| part.contains(node.id.as_str()))
        });
    let mut found = below(facts, blocks.collect());
    if let Some(part) = part {
        let ids = nodes.iter().map(|node| node.id.as_str());
        found.extend(ids.filter(|id| !part.contains(id)));
    }
    found
}

/// These nodes and everything they hold.
fn below<'a>(facts: &Facts<'_, 'a>, mut waiting: Vec<&'a Node>) -> BTreeSet<&'a str> {
    let mut found = BTreeSet::new();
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
