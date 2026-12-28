//! What a block, loop or pre-test loop completes with: the one value that every transfer
//! reaching its own vertex delivers, where the producer's contract says what those are.
//!
//! The flow can miss a route into the site. A coroutine body is walked where it is
//! written, so a divergence inside it ends a path that really goes on. A break is
//! attached to the innermost construct with its label's name, which hygiene can make
//! another one than the compiler's. Unsupported syntax can hide an exit entirely,
//! and a propagation caught locally can be routed to the function exit. Refuse
//! completion values when a descendant could hide a path.

use super::super::super::model::{Node, NodeKind, Type, TypeKind};
use super::super::super::tree::Tables;
use super::super::Flow;
use super::{Delivery, Index};
use serde_json::{Value as Json, json};

/// How deeply an operand that is itself a block or loop is followed.
const DEPTH: usize = 16;
/// The most nodes searched below a block or guard for where a transfer starts.
const NODES: usize = 4096;

type Transfer<'t> = (usize, &'t str, Option<&'t str>);

impl Delivery<'_, '_> {
    /// The value `site` completes with, when its contract lets every arriving transfer say.
    pub(super) fn completion(&self, index: &Index<'_>, site: &Node) -> Option<Json> {
        let tables = self.completions?;
        let flow = self.flow;
        let completion = Completion {
            flow,
            index,
            tables,
        };
        if !matches!(
            site.kind,
            NodeKind::Block | NodeKind::Loop | NodeKind::While
        ) {
            return None;
        }
        let uncertain =
            |_: &str, node: Option<&Node>| node.is_none_or(|n| completion.uncertain_route(n));
        if completion.any_below(site, uncertain) != Some(false) || completion.shadowed() {
            return None;
        }
        completion.completed(site, 0)
    }
}

/// The function's flow and nodes, and the unit's types, under a completion contract.
struct Completion<'c> {
    flow: &'c Flow<'c>,
    index: &'c Index<'c>,
    tables: &'c Tables<'c>,
}

impl Completion<'_> {
    /// Unsupported syntax, suspension and propagation can hide or redirect an exit.
    fn uncertain_route(&self, node: &Node) -> bool {
        match node.kind {
            NodeKind::Unsupported | NodeKind::Extension | NodeKind::Propagate | NodeKind::Yield => {
                true
            }
            NodeKind::Closure => node.modifiers.iter().any(|m| m == "coroutine"),
            NodeKind::Break if !node.children.is_empty() => !self.carried_break(node),
            _ => false,
        }
    }

    /// Check even the breaks missing from the predecessors of the returned site.
    /// A caught residual can look like a break carrying a generated call, with
    /// its target lost. Require a direct operand and an actual break transfer.
    fn carried_break(&self, node: &Node) -> bool {
        let [id] = node.children.as_slice() else {
            return false;
        };
        let Some(operand) = self.index.nodes.get(id.as_str()) else {
            return false;
        };
        let direct = matches!(
            operand.kind,
            NodeKind::Literal
                | NodeKind::Tuple
                | NodeKind::Identifier
                | NodeKind::Block
                | NodeKind::Loop
                | NodeKind::While
        );
        let Some(at) = self.flow.vertex(&node.id) else {
            return false;
        };
        direct
            && !node.synthetic
            && !operand.synthetic
            && matches!(self.flow.edges[at].as_slice(), [(_, "break", _)])
    }

    fn completed(&self, site: &Node, depth: usize) -> Option<Json> {
        let construct = matches!(
            site.kind,
            NodeKind::Block | NodeKind::Loop | NodeKind::While
        );
        if depth > DEPTH || !construct || site.synthetic || adjusted(site) {
            return None;
        }
        let at = self.flow.vertex(&site.id)?;
        let mut sources = self.flow.forward.predecessors[at].clone();
        sources.sort_unstable();
        sources.dedup();
        let mut agreed: Option<Json> = None;
        for from in sources {
            for &(to, kind, role) in &self.flow.edges[from] {
                if to != at {
                    continue;
                }
                let value = self.delivered(site, (from, kind, role), depth)?;
                if *agreed.get_or_insert_with(|| value.clone()) != value {
                    return None;
                }
            }
        }
        agreed
    }

    /// What one transfer into `site` delivers. Nothing else reaches a construct's vertex.
    fn delivered(
        &self,
        site: &Node,
        (from, kind, role): Transfer<'_>,
        depth: usize,
    ) -> Option<Json> {
        let source = self.index.nodes.get(self.flow.id(from)).copied();
        match (site.kind, kind, role) {
            (NodeKind::Block, "normal", None) => {
                // A block with children falls through from the last of them.
                if !site.children.is_empty() && !self.below(site, &source?.id) {
                    return None;
                }
                self.fallthrough(site, depth)
            }
            (NodeKind::Block, "break", None | Some("loop_exit"))
            | (NodeKind::Loop | NodeKind::While, "break", Some("loop_exit")) => {
                self.broken(site, (from, source?), depth)
            }
            (NodeKind::While, "false", Some("loop_exit")) => {
                let guard = self.index.nodes.get(site.children.first()?.as_str())?;
                let source = source?;
                (source.id == guard.id || self.below(guard, &source.id))
                    .then(|| self.empty(site))?
            }
            _ => None,
        }
    }

    /// A block's own completion: its tail's value, or the empty product without a tail.
    fn fallthrough(&self, site: &Node, depth: usize) -> Option<Json> {
        let mut children = Vec::with_capacity(site.children.len());
        for id in &site.children {
            let child = *self.index.nodes.get(id.as_str())?;
            if child.synthetic || matches!(child.kind, NodeKind::Unsupported | NodeKind::Extension)
            {
                return None;
            }
            children.push(child);
        }
        let (tail, statements) = match children.split_last() {
            Some((last, rest)) if !statement(last) => (Some(*last), rest),
            _ => (None, children.as_slice()),
        };
        if !statements.iter().all(|child| statement(child)) {
            return None;
        }
        match tail {
            Some(tail) => self.operand((site, tail), depth),
            None => self.empty(site),
        }
    }

    /// A break delivers its operand, or the empty product without one, to its target only.
    fn broken(&self, site: &Node, (from, node): (usize, &Node), depth: usize) -> Option<Json> {
        let labeled = match (site.kind, &node.label) {
            (NodeKind::Block, label) => label.is_some() && *label == site.label,
            (_, label) => label.is_none() || *label == site.label,
        };
        let only = self.flow.edges[from].len() == 1;
        if node.kind != NodeKind::Break
            || node.synthetic
            || !labeled
            || !only
            || !self.below(site, &node.id)
        {
            return None;
        }
        match node.children.as_slice() {
            [] => self.empty(site),
            [operand] => {
                let operand = self.index.nodes.get(operand.as_str())?;
                self.operand((site, operand), depth)
            }
            _ => None,
        }
    }

    /// The value an operand gives `site`: unchanged, so of the same type and unadjusted.
    fn operand(&self, (site, operand): (&Node, &Node), depth: usize) -> Option<Json> {
        if operand.synthetic || adjusted(operand) || operand.ty.is_none() || operand.ty != site.ty {
            return None;
        }
        let value = self
            .index
            .ordinary(operand)?
            .or_else(|| self.index.tuple(operand))
            .or_else(|| self.completed(operand, depth + 1))?;
        self.holds(&value, operand.ty.as_deref()?, 0)
            .then_some(value)
    }

    /// Whether a value is one of its type's own. A literal's value is its source
    /// magnitude or spelling, which may change on conversion. Refuse an out-of-range
    /// integer and any float, since even a finite float may round at the target width.
    /// Check tuple elements recursively.
    fn holds(&self, value: &Json, ty: &str, depth: usize) -> bool {
        let Ok(ty) = self.tables.ty(ty) else {
            return false;
        };
        let text = value["value"].as_str();
        match (value["kind"].as_str(), ty.kind) {
            (Some("bool"), TypeKind::Bool) => true,
            (Some("integer"), TypeKind::Integer) => text.is_some_and(|t| in_range(t, ty)),
            (Some("tuple"), TypeKind::Unit) => value["items"].as_array().is_some_and(Vec::is_empty),
            (Some("tuple"), TypeKind::Tuple) if depth < DEPTH => {
                let (Some(items), Some(types)) = (value["items"].as_array(), &ty.items) else {
                    return false;
                };
                items.len() == types.len()
                    && items
                        .iter()
                        .zip(types)
                        .all(|(item, ty)| self.holds(item, ty, depth + 1))
            }
            _ => false,
        }
    }

    /// Whether `id` is a node strictly below `root`, within the search limit.
    fn below(&self, root: &Node, id: &str) -> bool {
        self.any_below(root, |at, _| at == id) == Some(true)
    }

    /// Whether some node strictly below `root` passes `test`, given its ID and the node
    /// where the function has one. `None` once the search limit is reached.
    fn any_below(&self, root: &Node, test: impl Fn(&str, Option<&Node>) -> bool) -> Option<bool> {
        let mut pending: Vec<&str> = root.children.iter().map(String::as_str).collect();
        let mut seen = 0;
        while let Some(at) = pending.pop() {
            seen += 1;
            if seen > NODES {
                return None;
            }
            let node = self.index.nodes.get(at).copied();
            if test(at, node) {
                return Some(true);
            }
            if let Some(node) = node {
                pending.extend(node.children.iter().map(String::as_str));
            }
        }
        Some(false)
    }

    /// Whether the function nests two constructs whose labels have one name. The
    /// producer names a label only, so a macro's hygienic label can hide the one a break
    /// written by its caller resolves to.
    fn shadowed(&self) -> bool {
        let mut labeled: Vec<&Node> = self
            .index
            .nodes
            .values()
            .copied()
            .filter(|node| node.label.is_some())
            .filter(|node| !matches!(node.kind, NodeKind::Break | NodeKind::Continue))
            .collect();
        labeled.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        labeled.iter().enumerate().any(|(i, outer)| {
            labeled[i + 1..].iter().any(|inner| {
                outer.label == inner.label
                    && (self.any_below(outer, |at, _| at == inner.id) != Some(false)
                        || self.any_below(inner, |at, _| at == outer.id) != Some(false))
            })
        })
    }

    /// The empty product, for a site whose type is the plain unit type.
    fn empty(&self, site: &Node) -> Option<Json> {
        let ty = self.tables.ty(site.ty.as_deref()?).ok()?;
        let unit = ty.kind == TypeKind::Unit
            && ty.items.is_none()
            && ty.definition.is_none()
            && ty.modifiers.is_empty();
        unit.then(|| json!({"kind": "tuple", "items": []}))
    }
}

fn adjusted(node: &Node) -> bool {
    node.adjustments.as_ref().is_some_and(|a| !a.is_empty())
}

/// Whether an integer's decimal text is in the range of its type's fixed width.
fn in_range(text: &str, ty: &Type) -> bool {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text),
    };
    let (Some(bits @ (8 | 16 | 32 | 64 | 128)), Some(signed)) = (ty.bits, ty.signed) else {
        return false;
    };
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let Ok(magnitude) = digits.parse::<u128>() else {
        return false;
    };
    let max = match (signed, negative) {
        (false, true) => 0,
        (false, false) => u128::MAX >> (128 - bits),
        (true, false) => (1u128 << (bits - 1)) - 1,
        (true, true) => 1u128 << (bits - 1),
    };
    magnitude <= max
}

fn statement(node: &Node) -> bool {
    matches!(
        node.kind,
        NodeKind::LocalDeclaration | NodeKind::ExpressionStatement | NodeKind::ItemDeclaration
    )
}

#[cfg(test)]
mod tests;
