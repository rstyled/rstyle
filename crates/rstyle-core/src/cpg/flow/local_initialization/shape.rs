//! Account for every executable edge from the tree, including skipped arms
//! and early exits. A well-formed reaching graph alone cannot reveal a lost edge.

use super::Events;
use super::bindings::Bindings;
use super::evidence::{self, scalar};
use crate::cpg::model::{Function, Node, NodeKind, Origin, TypeKind};
use crate::cpg::tree::{Body, Tables};
use crate::runtime_bounds::contracts::PureExpressions;
use std::collections::{BTreeMap, BTreeSet};

type Port<'f> = (&'f str, &'f str);

struct Check<'f, 't> {
    body: Body<'f>,
    tables: &'t Tables<'t>,
    roles: &'t PureExpressions,
    bindings: Bindings<'f>,
    exit: &'f str,
    edges: Transfers<'f>,
}

pub(super) fn check<'f>(
    f: &'f Function,
    tables: &Tables<'_>,
    roles: &PureExpressions,
) -> Option<Events<'f>> {
    evidence::signature(f, tables, roles)?;
    let [exit] = f.cfg.exits.as_slice() else {
        return None;
    };
    let entry = f.cfg.entry.as_str();
    let body = Body::new(f).ok()?;
    if exit.kind != "normal"
        || exit.id == entry
        || body.node(entry).is_ok()
        || body.node(&exit.id).is_ok()
    {
        return None;
    }
    parameters(&body)?;
    source_tree(&body)?;
    let edges = Transfers(outgoing(f)?);
    let mut check = Check {
        body,
        tables,
        roles,
        edges,
        bindings: Bindings::new(f)?,
        exit: &exit.id,
    };
    check.root((entry, "normal"))?;
    if !check.edges.0.is_empty() {
        return None;
    }
    check.bindings.finish(f)
}

fn parameters(body: &Body<'_>) -> Option<()> {
    let mut parameters = BTreeSet::new();
    let mut patterns = BTreeSet::new();
    for (position, p) in body.function.signature.parameters.iter().enumerate() {
        let s = body.symbol(&p.symbol).ok()?;
        if let Some(id) = &p.pattern
            && (id.is_empty() || body.node(id).is_ok() || !patterns.insert(id))
        {
            return None;
        }
        if p.provenance.is_some()
            || p.position != position
            || !parameters.insert(&s.id)
            || s.kind != "parameter"
            || s.node.is_some()
            || s.ty.as_ref()? != &p.ty
            || p.bindings.as_deref()? != std::slice::from_ref(&s.id)
        {
            return None;
        }
    }
    Some(())
}

// In this acyclic subset each source has at most one edge per transfer kind.
fn outgoing(f: &Function) -> Option<BTreeMap<Port<'_>, &str>> {
    let mut edges = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for e in &f.cfg.edges {
        let key = (e.source.as_str(), e.kind.as_str());
        if e.loop_role.is_some()
            || !ids.insert(&e.id)
            || edges.insert(key, e.target.as_str()).is_some()
        {
            return None;
        }
    }
    Some(edges)
}

// Body validates every child and gives each node at most one parent. Walking
// from its parentless root visits each reachable node once. An incomplete
// count rejects any disconnected tree or cycle, including unused syntax.
fn source_tree(body: &Body<'_>) -> Option<()> {
    let mut pending = vec![body.root().ok()?];
    let mut seen = 0;
    while let Some(n) = pending.pop() {
        if !evidence::syntax(n)
            || n.synthetic
            || n.provenance.origin != Origin::Source
            || n.captures.is_some()
            || !n.modifiers.is_empty()
            || n.extension.is_some()
            || (n.kind != NodeKind::Block && n.adjustments.is_some())
        {
            return None;
        }
        seen += 1;
        pending.extend(body.children(n).ok()?);
    }
    (seen == body.function.nodes.len()).then_some(())
}

/// Each requested path consumes exactly its observed edges, in evaluation order.
struct Transfers<'f>(BTreeMap<Port<'f>, &'f str>);

impl<'f> Transfers<'f> {
    fn follow(&mut self, mut from: Port<'f>, targets: &[&'f str]) -> Option<Port<'f>> {
        for &to in targets {
            if self.0.remove(&from)? != to {
                return None;
            }
            from = (to, "normal");
        }
        Some(from)
    }
}

impl<'f> Check<'f, '_> {
    fn kind(&self, n: &Node) -> Option<TypeKind> {
        let ty = self.tables.ty(n.ty.as_deref()?).ok()?;
        (evidence::plain(ty)
            && ty.bits.is_none()
            && ty.signed.is_none()
            && ty.pointer_sized.is_none()
            && ty.key.is_none())
        .then_some(ty.kind)
    }

    fn literal(&self, n: &Node, expected: &str) -> Option<()> {
        let kind = scalar(self.roles, self.tables, n)?;
        let value = n.value.as_ref()?;
        let valid = match kind {
            TypeKind::Integer => value.integer_magnitude().is_some(),
            TypeKind::Bool => value.kind == "bool" && value.scalar_text()?.parse::<bool>().is_ok(),
            _ => false,
        };
        (valid
            && n.kind == NodeKind::Literal
            && n.children.is_empty()
            && n.ty.as_deref()? == expected)
            .then_some(())
    }

    fn declaration(&mut self, from: Port<'f>, decl: &'f Node) -> Option<Port<'f>> {
        let (first, rest) = decl.children.split_first()?;
        let binding = self.body.node(first).ok()?;
        scalar(self.roles, self.tables, binding)?;
        let rest = match rest {
            [id, more @ ..] if self.body.node(id).ok()?.kind == NodeKind::TypeAnnotation => {
                let annotation = self.body.node(id).ok()?;
                if annotation.ty != binding.ty || !annotation.children.is_empty() {
                    return None;
                }
                more
            }
            other => other,
        };
        let (next, seed) = match rest {
            [] => (from, None),
            [id] => {
                let n = self.body.node(id).ok()?;
                self.literal(n, binding.ty.as_deref()?)?;
                (self.edges.follow(from, &[&n.id])?, Some(n))
            }
            _ => return None,
        };
        self.bindings.declare(&self.body, (decl, binding), seed)?;
        self.edges.follow(next, &[&decl.id, &binding.id])
    }

    fn store(&mut self, from: Port<'f>, n: &'f Node) -> Option<Port<'f>> {
        let [lhs, rhs] = n.children.as_slice() else {
            return None;
        };
        let target = self.body.node(lhs).ok()?;
        let value = self.body.node(rhs).ok()?;
        if self.kind(n)? != TypeKind::Unit {
            return None;
        }
        self.literal(value, target.ty.as_deref()?)?;
        self.bindings.store(&self.body, target)?;
        self.edges.follow(from, &[&value.id, &target.id, &n.id])
    }

    fn root(&mut self, mut at: Port<'f>) -> Option<()> {
        let root = self.body.root().ok()?;
        if root.kind != NodeKind::Block
            || root.adjustments.is_some()
            || root.ty.as_ref()? != &self.body.function.signature.result
        {
            return None;
        }
        for id in &root.children {
            let child = self.body.node(id).ok()?;
            at = self.root_item(at, child, root)?;
        }
        self.edges.follow(at, &[&root.id, self.exit])?;
        Some(())
    }

    fn root_item(&mut self, at: Port<'f>, node: &'f Node, root: &Node) -> Option<Port<'f>> {
        match node.kind {
            NodeKind::LocalDeclaration => self.declaration(at, node),
            NodeKind::ExpressionStatement => self.statement(at, node, 0)?,
            NodeKind::Identifier
                if Some(&node.id) == root.children.last() && node.ty == root.ty =>
            {
                self.read(at, node)
            }
            _ => None,
        }
    }

    fn read(&mut self, at: Port<'f>, n: &'f Node) -> Option<Port<'f>> {
        self.bindings.read(&self.body, n)?;
        self.edges.follow(at, &[&n.id])
    }

    fn statement(
        &mut self,
        at: Port<'f>,
        stmt: &'f Node,
        depth: usize,
    ) -> Option<Option<Port<'f>>> {
        let [id] = stmt.children.as_slice() else {
            return None;
        };
        let expr = self.body.node(id).ok()?;
        if expr.kind == NodeKind::Return {
            self.leave(at, expr)?;
            return Some(None);
        }
        let next = self.expression(at, expr, depth)?;
        Some(Some(self.edges.follow(next, &[&stmt.id])?))
    }

    fn expression(&mut self, at: Port<'f>, expr: &'f Node, depth: usize) -> Option<Port<'f>> {
        match expr.kind {
            NodeKind::Assignment => self.store(at, expr),
            NodeKind::Identifier => self.read(at, expr),
            NodeKind::If if depth < 32 => self.branch(at, expr, depth + 1),
            _ => None,
        }
    }

    fn leave(&mut self, at: Port<'f>, expr: &'f Node) -> Option<()> {
        let [id] = expr.children.as_slice() else {
            return None;
        };
        let value = self.body.node(id).ok()?;
        self.literal(value, &self.body.function.signature.result)?;
        self.edges.follow(at, &[&value.id, &expr.id])?;
        self.edges.follow((&expr.id, "return"), &[self.exit])?;
        (self.kind(expr)? == TypeKind::Bottom).then_some(())
    }

    fn condition(&mut self, from: Port<'f>, id: &str) -> Option<&'f str> {
        let guard = self.body.node(id).ok()?;
        if scalar(self.roles, self.tables, guard)? != TypeKind::Bool {
            return None;
        }
        self.bindings.guard(&self.body, guard)?;
        self.edges.follow(from, &[&guard.id])?;
        Some(&guard.id)
    }

    fn branch(&mut self, from: Port<'f>, n: &'f Node, depth: usize) -> Option<Port<'f>> {
        if self.kind(n)? != TypeKind::Unit {
            return None;
        }
        let (condition, yes, no) = match n.children.as_slice() {
            [condition, yes] => (condition, yes, None),
            [condition, yes, no] => (condition, yes, Some(no)),
            _ => return None,
        };
        let guard = self.condition(from, condition)?;
        let mut joined = None;
        for (kind, block) in [("true", Some(yes)), ("false", no)] {
            let start = (guard, kind);
            let end = match block {
                Some(id) => self.arm(start, (id, n), depth)?,
                None => Some(start),
            };
            if let Some(port) = end {
                joined = Some(self.edges.follow(port, &[&n.id])?);
            }
        }
        joined
    }

    fn arm(
        &mut self,
        start: Port<'f>,
        (id, branch): (&str, &Node),
        depth: usize,
    ) -> Option<Option<Port<'f>>> {
        let block = self.body.node(id).ok()?;
        if block.kind != NodeKind::Block {
            return None;
        }
        let mut at = Some(start);
        for child in &block.children {
            let stmt = self.body.node(child).ok()?;
            if stmt.kind != NodeKind::ExpressionStatement {
                return None;
            }
            at = self.statement(at?, stmt, depth)?;
        }
        if let Some(end) = at {
            if block.ty != branch.ty || block.adjustments.is_some() {
                return None;
            }
            return Some(Some(self.edges.follow(end, &[&block.id])?));
        }
        let [cast] = block.adjustments.as_deref()? else {
            return None;
        };
        let roles = self.roles.structured_control.as_ref()?;
        (self.kind(block)? == TypeKind::Bottom
            && cast.kind == roles.bottom_coercion
            && cast.mode.is_none()
            && cast.target == branch.ty)
            .then_some(None)
    }
}
