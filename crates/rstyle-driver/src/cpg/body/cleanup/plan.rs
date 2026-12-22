//! Check direct compiler scope edges before scheduling each owner. A bare
//! return exits every active scope and must end every enclosing block.

use super::evidence::{self, Event};
use super::{Builder, Method, Release};
use rustc_hir::def::{DefKind, Res};
use rustc_hir::{
    BindingMode, BlockCheckMode, Body, Expr, ExprKind, HirId, LetStmt, LocalSource, Pat, PatKind,
    Stmt, StmtKind,
};
use rustc_middle::middle::region::{Scope, ScopeData, ScopeTree};
use rustc_middle::ty::{self, TypeckResults};
use std::collections::HashSet;

struct Walk<'a, 'tcx> {
    tree: &'tcx ScopeTree,
    types: &'tcx TypeckResults<'tcx>,
    method: &'a Method<'tcx>,
    live: Vec<HirId>,
    releases: Vec<Release>,
    events: Vec<Event>,
}

fn scope(id: HirId, data: ScopeData) -> Scope {
    Scope {
        local_id: id.local_id,
        data,
    }
}

fn under(tree: &ScopeTree, child: Scope, parent: Scope) -> Option<()> {
    (tree.opt_encl_scope(child) == Some(parent)).then_some(())
}

pub(super) fn releases<'tcx>(
    builder: &Builder<'_, 'tcx>,
    body: &Body<'tcx>,
    method: &Method<'tcx>,
) -> Option<Vec<Release>> {
    let tree = builder.tcx.region_scope_tree(builder.owner);
    let root = body.value.hir_id;
    if tree.root_body != Some(root) {
        return None;
    }
    let arguments = scope(root, ScopeData::Arguments);
    let destruction = scope(root, ScopeData::Destruction);
    under(tree, arguments, scope(root, ScopeData::CallSite))?;
    under(tree, destruction, arguments)?;
    let mut walk = Walk {
        tree,
        types: builder.typeck,
        method,
        live: Vec::new(),
        releases: Vec::new(),
        events: Vec::new(),
    };
    walk.parameters(body, arguments)?;
    walk.block(body.value, destruction, 0)?;
    let owners = walk
        .releases
        .iter()
        .map(|r| r.binding)
        .collect::<HashSet<_>>();
    if owners != builder.bound || owners.len() != walk.releases.len() {
        return None;
    }
    (evidence::observed(builder, body, method)? == walk.events).then_some(walk.releases)
}

impl Walk<'_, '_> {
    fn binding(&self, pat: &Pat<'_>) -> Option<HirId> {
        let PatKind::Binding(BindingMode::NONE, id, _, None) = pat.kind else {
            return None;
        };
        (id == pat.hir_id
            && id.owner == self.tree.root_body?.owner
            && !pat.span.from_expansion()
            && self.types.pat_binding_modes().get(id) == Some(&BindingMode::NONE)
            && self.types.node_type_opt(id)? == self.method.owner)
            .then_some(id)
    }

    fn parameters(&mut self, body: &Body<'_>, arguments: Scope) -> Option<()> {
        for param in body.params {
            let binding = self.binding(param.pat)?;
            if self.tree.var_scope(binding.local_id)? != arguments {
                return None;
            }
            self.live.push(binding);
        }
        Some(())
    }

    fn initializer(&self, local: &LetStmt<'_>) -> Option<()> {
        if local.ty.is_some()
            || local.els.is_some()
            || local.super_.is_some()
            || !matches!(local.source, LocalSource::Normal)
        {
            return None;
        }
        let init = local.init?;
        let ExprKind::Call(callee, [arg]) = init.kind else {
            return None;
        };
        let ty::FnDef(ctor, _) = *self.types.expr_ty_opt(callee)?.kind() else {
            return None;
        };
        let ExprKind::Path(ref path) = callee.kind else {
            return None;
        };
        let Res::Def(DefKind::Ctor(..), declared) = self.types.qpath_res(path, callee.hir_id)
        else {
            return None;
        };
        (ctor == self.method.constructor
            && declared == ctor
            && matches!(arg.kind, ExprKind::Lit(_))
            && self.types.expr_ty_opt(arg)? == self.method.field
            && self.types.expr_ty_opt(init)? == self.method.owner
            && [init, callee, arg]
                .iter()
                .all(|expr| self.types.expr_adjustments(expr).is_empty()))
        .then_some(())
    }

    fn local(&mut self, local: &LetStmt<'_>, at: (HirId, usize), current: Scope) -> Option<Scope> {
        self.initializer(local)?;
        let id = self.binding(local.pat)?;
        let owner = self.tree.var_scope(id.local_id)?;
        let ScopeData::Remainder(first) = owner.data else {
            return None;
        };
        if owner.local_id != at.0.local_id || first.as_u32() as usize != at.1 {
            return None;
        }
        under(self.tree, owner, current)?;
        self.events.push(Event::Construct(id, local.init?.span));
        self.live.push(id);
        Some(owner)
    }

    fn close(&mut self, site: HirId, base: usize, returning: bool) {
        let first = self.releases.len();
        let ending = self.live.drain(base..).rev();
        let releases = ending.map(|binding| Release {
            binding,
            site,
            returning,
        });
        self.releases.extend(releases);

        // Check MIR against the very same order that will be emitted.
        let scheduled = &self.releases[first..];
        let events = scheduled.iter().map(|r| Event::Release(r.binding));
        self.events.extend(events);
    }

    fn statement(&mut self, stmt: &Stmt<'_>, current: Scope, depth: usize) -> Option<bool> {
        let node = scope(stmt.hir_id, ScopeData::Node);
        let end = scope(stmt.hir_id, ScopeData::Destruction);
        under(self.tree, node, end)?;
        under(self.tree, end, current)?;
        match stmt.kind {
            StmtKind::Let(_) => Some(false),
            StmtKind::Semi(expr) if matches!(expr.kind, ExprKind::Ret(None)) => {
                under(self.tree, scope(expr.hir_id, ScopeData::Node), node)?;
                self.close(expr.hir_id, 0, true);
                Some(true)
            }
            StmtKind::Semi(expr) | StmtKind::Expr(expr) => self.block(expr, node, depth + 1),
            StmtKind::Item(_) => None,
        }
    }

    fn block(&mut self, expr: &Expr<'_>, parent: Scope, depth: usize) -> Option<bool> {
        let ExprKind::Block(block, None) = expr.kind else {
            return None;
        };
        if depth > 32
            || block.expr.is_some()
            || !matches!(block.rules, BlockCheckMode::DefaultBlock)
        {
            return None;
        }
        let base = if depth == 0 { 0 } else { self.live.len() };
        let outer = scope(expr.hir_id, ScopeData::Node);
        let mut current = scope(block.hir_id, ScopeData::Node);
        under(self.tree, outer, parent)?;
        under(self.tree, current, outer)?;
        for (i, stmt) in block.stmts.iter().enumerate() {
            if let StmtKind::Let(local) = stmt.kind {
                current = self.local(local, (block.hir_id, i), current)?;
            }
            if self.statement(stmt, current, depth)? {
                return (i + 1 == block.stmts.len()).then_some(true);
            }
        }
        self.close(expr.hir_id, base, false);
        Some(false)
    }
}
