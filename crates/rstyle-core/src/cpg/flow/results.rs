//! Explicit return operands that reach a normal exit in this flow.

use super::super::model::{Function, Literal, Node, NodeKind, Value};
use super::super::tree::{Body, Tables, scope_end};
use super::{Flow, Tree};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::collections::HashMap;

mod completion;

/// The expression is evaluated before this return, which transfers to the exit.
/// A value on a return describes that path only. A qualified value additionally
/// depends on the named invocation context.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResultEdge {
    pub source: String,
    pub target: String,
    pub exit: String,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub ty: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Json>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

struct Delivery<'a, 'f> {
    flow: &'a Flow<'f>,
    dom: &'a Tree,
    post: &'a Tree,
    exit: usize,
    /// The exceptional exits, where an exception leaves the function.
    raises: Vec<usize>,
    /// The unit's types, where its producer's contract says what blocks and loops complete with.
    completions: Option<&'a Tables<'a>>,
}

impl Delivery<'_, '_> {
    fn successor(&self, at: usize) -> Option<(usize, &str)> {
        let [(next, kind, _)] = self.flow.edges[at].as_slice() else {
            return None;
        };
        (self.post.parent(at) == Some(*next)).then_some((*next, *kind))
    }

    /// The next step through a finally suite: the one normal transfer from `at`. Besides it,
    /// `at` can only raise, and an exception leaves the suite without the return.
    fn step(&self, at: usize) -> Option<usize> {
        let edges = &self.flow.edges[at];
        let raising = edges.iter().filter(|edge| raise(edge)).count();
        let mut rest = edges.iter().filter(|edge| !raise(edge));
        match (rest.next(), rest.next(), raising) {
            (Some(&(next, "normal", _)), None, 0) => {
                (self.post.parent(at) == Some(next)).then_some(next)
            }
            (Some(&(next, "normal", None)), None, _) => Some(next),
            _ => None,
        }
    }

    /// The finally suite from `entry` runs straight to its dispatch, which resumes the return.
    fn cleanup(&self, index: &Index<'_>, entry: usize) -> Option<()> {
        let mut at = entry;
        let mut before = None;
        // The calls that pass the arguments seen so far, until each of them runs.
        let mut calls = Vec::new();
        // Nothing enters a step but from the one before it, and the return enters `entry` as
        // well, so no step repeats. What arrives at `entry` is everything the dispatch resumes.
        while let Some(next) = self.step(at) {
            let node = index.nodes.get(self.flow.id(at))?;
            if self.flow.forward.predecessors[next] != [at] {
                return None;
            }
            if !preserves_return(node) {
                calls.push(index.argument(node, before)?);
            }
            calls.retain(|call| *call != node.id);
            before = Some(node.id.as_str());
            at = next;
        }
        let end = index.nodes.get(self.flow.id(at))?;
        let catchers = self.catchers(entry, at)?;
        (end.kind == NodeKind::Block
            && end.original_kind == "Try.finally"
            && calls.is_empty()
            && self.resumes(entry, at, &catchers))
        .then_some(())
    }

    /// Where an exception from the suite or its dispatch at `end` goes: out of the function, or
    /// to one construct around the try statement. That construct is no exit and outside the
    /// suite, and nothing it leads to enters the suite again, so the return the exception
    /// abandoned stays abandoned.
    fn catchers(&self, entry: usize, end: usize) -> Option<Vec<usize>> {
        // The steps `cleanup` checked, from `entry` up to and including `end`.
        let next = |&at: &usize| self.step(at).filter(|_| at != end);
        let suite: Vec<usize> = std::iter::successors(Some(entry), next).collect();
        let edges = suite.iter().flat_map(|&at| &self.flow.edges[at]);
        let raised = edges.filter(|(_, kind, _)| *kind == "exception");
        let mut taken = raised
            .map(|&(to, ..)| to)
            .filter(|to| !self.raises.contains(to));
        let Some(taker) = taken.next() else {
            return Some(self.raises.clone());
        };
        let apart = !self.flow.exits.contains(&taker) && !suite.contains(&taker);
        let reentered = self.flow.forward.order(taker).contains(&entry);
        (apart && !reentered && taken.all(|to| to == taker))
            .then(|| self.raises.iter().copied().chain([taker]).collect())
    }

    /// A dispatch resumes each pending return as its own return to the normal exit, and a
    /// pending exception at most as a raise to one of the `catchers`. With no other transfer
    /// in or out, a return that arrived leaves as a return even where several merge.
    fn resumes(&self, entry: usize, end: usize, catchers: &[usize]) -> bool {
        let arriving = self.flow.edges.iter().flatten();
        let arriving = arriving.filter(|(target, ..)| *target == entry);
        let Some((returns, exceptions)) = pending(arriving.map(|(_, kind, _)| *kind)) else {
            return false;
        };
        let leaving = &self.flow.edges[end];
        leaving.iter().all(|edge| self.resumed(edge, catchers))
            && pending(leaving.iter().map(|(_, kind, _)| *kind))
                .is_some_and(|(returned, raised)| returned == returns && raised <= exceptions)
    }

    fn resumed(&self, &(to, kind, role): &(usize, &str, Option<&str>), catchers: &[usize]) -> bool {
        match (kind, role) {
            ("return", None) => to == self.exit,
            ("exception", None) => catchers.contains(&to),
            _ => false,
        }
    }

    fn destination(&self, expr: &Node, ret: &Node) -> Option<usize> {
        let from = self.flow.vertex(&expr.id)?;
        let to = self.flow.vertex(&ret.id)?;
        let (end, kind) = self.successor(to)?;
        let reached = self.dom.parent[from].is_some() && self.dom.contains(from, to);
        (from != to && reached && kind == "return").then_some(end)
    }

    /// A return makes its one operand before its trailing scope calls. Each
    /// call must dominate the next and the last must dominate the return.
    fn scope_sequence(&self, body: &Body<'_>, expr: &Node, ret: &Node) -> Option<()> {
        if !body.has_source(expr).ok()? {
            return None;
        }
        let mut before = self.flow.vertex(&expr.id)?;
        for id in ret.children.iter().skip(1) {
            let call = body.node(id).ok()?;
            if call.kind != NodeKind::Call || body.return_operand(call).ok()? {
                return None;
            }
            let next = self.flow.vertex(id)?;
            if next == before || !self.dom.contains(before, next) {
                return None;
            }
            before = next;
        }
        let end = self.flow.vertex(&ret.id)?;
        self.dom.contains(before, end).then_some(())
    }

    fn edge(&self, index: &Index<'_>, ret: &Node) -> Option<ResultEdge> {
        let child = ret.children.first()?;
        let expr = index.nodes.get(child.as_str())?;
        if expr.kind == NodeKind::Unsupported {
            return None;
        }
        let end = self.destination(expr, ret)?;
        let cleanup = end != self.exit;
        let trailing = ret.children.len() > 1;
        if trailing || scope_end(expr) {
            self.scope_sequence(index.scopes.as_ref()?, expr, ret)?;
        }
        // A scope call could change the object. Preserve only its origin and
        // type, never its earlier value or an overlapping finally transfer.
        let (value, context) = if trailing {
            (None, None)
        } else {
            let completed = || self.completion(index, expr);
            index
                .values((expr, ret), cleanup, completed)
                .unwrap_or_default()
        };
        if cleanup {
            context.as_ref()?;
            self.cleanup(index, end)?;
        }
        Some(ResultEdge {
            source: child.clone(),
            target: ret.id.clone(),
            exit: self.flow.id(self.exit).into(),
            ty: expr.ty.clone(),
            value,
            context,
        })
    }
}

/// How many of these transfers are returns and how many exceptions, if each is one of those.
fn pending<'k>(mut kinds: impl Iterator<Item = &'k str>) -> Option<(usize, usize)> {
    kinds.try_fold((0, 0), |(returns, exceptions), kind| match kind {
        "return" => Some((returns + 1, exceptions)),
        "exception" => Some((returns, exceptions + 1)),
        _ => None,
    })
}

/// An exception that repeats no loop.
fn raise(&(_, kind, role): &(usize, &str, Option<&str>)) -> bool {
    kind == "exception" && role.is_none()
}

fn preserves_return(node: &Node) -> bool {
    !matches!(
        node.kind,
        NodeKind::Return
            | NodeKind::Propagate
            | NodeKind::Break
            | NodeKind::Continue
            | NodeKind::Yield
            | NodeKind::Unsupported
            | NodeKind::Extension
    )
}

pub(super) fn derive(
    function: &Function,
    (flow, dom, post): (&Flow<'_>, &Tree, &Tree),
    tables: &Tables<'_>,
) -> Vec<ResultEdge> {
    if flow.closure.is_some() {
        return vec![];
    }
    let mut exits = function
        .cfg
        .exits
        .iter()
        .filter(|exit| exit.kind == "normal");
    let Some(exit) = exits.next().and_then(|e| flow.vertex(&e.id)) else {
        return vec![];
    };
    let mut returns = function
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Return)
        .peekable();
    if exits.next().is_some() || returns.peek().is_none() {
        return vec![];
    }
    let raises = function
        .cfg
        .exits
        .iter()
        .filter(|exit| exit.kind == "exceptional")
        .filter_map(|exit| flow.vertex(&exit.id))
        .collect();
    let unit_completions = tables
        .pure_expressions()
        .is_some_and(|p| p.unit_completions);
    let delivery = Delivery {
        flow,
        dom,
        post,
        exit,
        raises,
        completions: unit_completions.then_some(tables),
    };
    let index = Index::new(function);
    returns
        .filter_map(|ret| delivery.edge(&index, ret))
        .collect()
}

struct Index<'a> {
    scopes: Option<Body<'a>>,
    nodes: HashMap<&'a str, &'a Node>,
    facts: HashMap<&'a str, Option<&'a Value>>,
    initial: Option<(&'static str, &'a Json)>,
}

impl<'a> Index<'a> {
    fn new(function: &'a Function) -> Self {
        let nodes = function.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
        let mut facts = HashMap::new();
        for fact in &function.values {
            if let Some(node) = fact.node.as_deref() {
                facts
                    .entry(node)
                    .and_modify(|v| *v = None)
                    .or_insert(Some(fact));
            }
        }
        // Only scope calls need a checked syntax tree. Ordinary result edges
        // continue to use the flow's own node index.
        let scopes = if function.nodes.iter().any(scope_end) {
            Body::new(function).ok()
        } else {
            None
        };
        Self {
            scopes,
            nodes,
            facts,
            initial: initial_call(function),
        }
    }

    /// The call that passes `node`, when `node` is a Python argument that unpacks or names a
    /// value: `*iterable` (`py:star`), or `name=value` or `**mapping` (`py:keyword`). Its only
    /// operand is `before`, evaluated just before it, and a single call holds it, once, after
    /// its callee. Beyond its operand such an argument at most iterates it or reads its keys
    /// and items. Their methods run in frames of their own, as a call's callee does: they can
    /// raise, which ends cleanup without the return, or never finish, but cannot return from,
    /// branch in or suspend this one. What they change of the result, the invocation's own
    /// value already holds.
    fn argument(&self, node: &Node, before: Option<&str>) -> Option<&'a str> {
        let form = (node.extension.as_deref()?, node.original_kind.as_str());
        let [operand] = node.children.as_slice() else {
            return None;
        };
        let known = matches!(form, ("py:star", "Starred") | ("py:keyword", "keyword"));
        if node.kind != NodeKind::Extension || !known || before != Some(operand.as_str()) {
            return None;
        }
        let mut holders = self
            .nodes
            .values()
            .copied()
            .filter(|n| n.children.contains(&node.id));
        let (Some(call), None) = (holders.next(), holders.next()) else {
            return None;
        };
        let mut children = call.children.iter();
        let once =
            children.next() != Some(&node.id) && children.filter(|id| **id == node.id).count() == 1;
        (call.kind == NodeKind::Call && call.original_kind == "Call" && once)
            .then_some(call.id.as_str())
    }

    fn ordinary(&self, expr: &Node) -> Option<Option<Json>> {
        let mut known = None;
        if let Some(value) = &expr.value {
            known = Some(literal(value, 0, &mut 1024)?);
        }
        if let Some(entry) = self.facts.get(expr.id.as_str()) {
            let fact = entry.as_ref()?;
            if known.is_some() || fact.ty.is_none() || fact.ty != expr.ty {
                return None;
            }
            known = Some(literal(&fact.value, 0, &mut 1024)?);
        }
        Some(known)
    }

    /// Tuple construction fixes the order of its operands. Only immutable scalar
    /// items can be copied here without an alias or lifetime analysis.
    fn tuple(&self, expr: &Node) -> Option<Json> {
        if expr.kind != NodeKind::Tuple || expr.children.len() >= 1024 {
            return None;
        }
        let mut items = Vec::new();
        for id in &expr.children {
            let node = self.nodes.get(id.as_str())?;
            if node.adjustments.as_ref().is_some_and(|a| !a.is_empty()) {
                return None;
            }
            let scalar = self.ordinary(node)??;
            if scalar.get("items").is_some() {
                return None;
            }
            items.push(scalar);
        }
        Some(json!({"kind":"tuple", "items":items}))
    }

    // Only the invocation-specific result describes an object after cleanup, even where it
    // agrees with the operand's ordinary value: a finally suite could mutate that object.
    fn values(
        &self,
        (expr, ret): (&Node, &Node),
        cleanup: bool,
        completed: impl FnOnce() -> Option<Json>,
    ) -> Option<(Option<Json>, Option<String>)> {
        // A completion only fills in what the operand's own value leaves unknown.
        let known = self
            .ordinary(expr)?
            .or_else(|| self.tuple(expr))
            .or_else(completed);
        let Some((context, first)) = self
            .initial
            .filter(|(_, f)| f["return"] == ret.id && f["expression"] == expr.id)
        else {
            return Some((known, None));
        };
        let value = &first["value"];
        if !complete(value, 0, &mut 1024) || known.as_ref().is_some_and(|v| v != value) {
            return None;
        }
        // An independent expression value needs no invocation restriction.
        if known.is_some() && !cleanup {
            return Some((known, None));
        }
        Some((Some(value.clone()), Some(context.into())))
    }
}

/// The invocation contexts of a first call's result, each more restrictive than the one
/// before it. A function carries at most one.
const CONTEXTS: [&str; 3] = [
    "py:initial-call",
    "py:fresh-directory-call",
    "py:isolated-linux-call",
];

fn initial_call(function: &Function) -> Option<(&'static str, &Json)> {
    let sig = &function.signature;
    if !sig.parameters.is_empty() || sig.receiver.is_some() || sig.owner_type.is_some() {
        return None;
    }
    let ext = function.extensions.as_ref()?;
    // Overlapping contexts would require separate edges. Never choose a weaker condition,
    // even where a stricter one is malformed.
    let mut carried = CONTEXTS
        .into_iter()
        .filter_map(|context| Some((context, ext.get(context)?)));
    let (Some((context, fact)), None) = (carried.next(), carried.next()) else {
        return None;
    };
    (function.definition.starts_with("def:py::") && fact.as_object()?.len() == 3)
        .then_some((context, fact))
}

fn literal(value: &Literal, depth: usize, left: &mut usize) -> Option<Json> {
    if depth > 16 || value.fields.is_some() || value.variant.is_some() {
        return None;
    }
    *left = left.checked_sub(1)?;
    let kind = &value.kind;
    match (&value.value, &value.items) {
        (None, None) if kind == "unit" => Some(json!({"kind":kind})),
        (Some(text), None) if scalar(kind, text) => Some(json!({"kind":kind,"value":text})),
        (None, Some(items)) if matches!(kind.as_str(), "array" | "tuple") => {
            let parts: Option<Vec<_>> = items.iter().map(|v| literal(v, depth + 1, left)).collect();
            Some(json!({"kind":kind,"items":parts?}))
        }
        _ => None,
    }
}

fn scalar(kind: &str, text: &str) -> bool {
    match kind {
        "bool" => matches!(text, "true" | "false"),
        "integer" => {
            let digits = text.strip_prefix('-').unwrap_or(text);
            !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit())
        }
        "float" => finite_float(text),
        "string" => true,
        _ => false,
    }
}

fn finite_float(text: &str) -> bool {
    // Frontends use decimal spellings or CPython's lossless hexadecimal form.
    let Some(hex) = text.strip_prefix('-').unwrap_or(text).strip_prefix("0x") else {
        return text.parse::<f64>().is_ok_and(f64::is_finite);
    };
    let Some((mantissa, power)) = hex.split_once('p') else {
        return false;
    };
    let Some(("0" | "1", digits)) = mantissa.split_once('.') else {
        return false;
    };
    (1..=13).contains(&digits.len())
        && digits.bytes().all(|c| c.is_ascii_hexdigit())
        && power
            .parse::<i32>()
            .is_ok_and(|e| (-1022..=1023).contains(&e))
}

fn complete(value: &Json, depth: usize, left: &mut usize) -> bool {
    if depth > 16 || *left == 0 {
        return false;
    }
    *left -= 1;
    let Some(obj) = value.as_object() else {
        return false;
    };
    if value["kind"] == "unit" {
        return obj.len() == 1;
    }
    if obj.len() != 2 {
        return false;
    }
    let kind = value["kind"].as_str().unwrap_or_default();
    if let Some(items) = value["items"].as_array() {
        return collection(kind, items, depth + 1, left);
    }
    value["value"].as_str().is_some_and(|s| scalar(kind, s))
}

fn collection(kind: &str, items: &[Json], depth: usize, left: &mut usize) -> bool {
    let mut valid = |v: &Json| complete(v, depth, left);
    match kind {
        "array" | "tuple" => items.iter().all(valid),
        "dict" => items
            .iter()
            .all(|item| match item.as_array().map(Vec::as_slice) {
                Some([key, val]) => valid(key) && valid(val),
                _ => false,
            }),
        _ => false,
    }
}
