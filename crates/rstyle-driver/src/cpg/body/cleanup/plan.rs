//! Check direct compiler scope edges before scheduling each owner. A bare
//! return exits every active scope and must end every enclosing block.
//! A pattern binds its parts in written order and is one declaration, so its
//! bindings share a region and close in the reverse of that order.

use super::evidence::{self, Event, Value};
use super::{Builder, Method, Release, parts};
use rustc_abi::FieldIdx;
use rustc_hir::def::{DefKind, Res};
use rustc_hir::{
    BindingMode, BlockCheckMode, Body, Expr, ExprKind, HirId, LetStmt, LocalSource, Pat, PatKind,
    QPath, Stmt, StmtKind, StructTailExpr,
};
use rustc_middle::middle::region::{Scope, ScopeData, ScopeTree};
use rustc_middle::ty::{self, Ty, TyCtxt, TypeckResults};
use std::collections::HashSet;

struct Walk<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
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
        tcx: builder.tcx,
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

impl<'tcx> Walk<'_, 'tcx> {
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

    /// A path that names the record itself, not an alias of it.
    fn record(&self, path: &QPath<'_>, id: HirId, whole: Ty<'tcx>) -> bool {
        matches!(self.types.qpath_res(path, id), Res::Def(DefKind::Struct, declared)
            if whole.ty_adt_def().is_some_and(|adt| declared == adt.did()))
    }

    /// The bindings of a flat pattern in written order, each with its field.
    /// A rest, a wildcard or a nested pattern leaves a part without its own
    /// binding here. A field shorthand is outside this closed form.
    fn pattern(&self, pat: &Pat<'_>, whole: Ty<'tcx>) -> Option<Vec<(FieldIdx, HirId)>> {
        let bound = match pat.kind {
            PatKind::Tuple(items, rest) if rest.as_opt_usize().is_none() => items
                .iter()
                .enumerate()
                .map(|(i, item)| Some((FieldIdx::from_usize(i), self.binding(item)?)))
                .collect::<Option<Vec<_>>>()?,
            PatKind::Struct(ref path, items, None) if self.record(path, pat.hir_id, whole) => items
                .iter()
                .map(|item| {
                    if item.is_shorthand {
                        return None;
                    }
                    let field = self.types.opt_field_index(item.hir_id)?;
                    Some((field, self.binding(item.pat)?))
                })
                .collect::<Option<Vec<_>>>()?,
            _ => return None,
        };
        let complete = bound.len() == parts(self.tcx, whole, self.method.owner)?;
        (complete && !pat.span.from_expansion()).then_some(bound)
    }

    /// The parts of a literal in evaluation order, each with its field.
    fn literal<'h>(
        &self,
        init: &Expr<'h>,
        whole: Ty<'tcx>,
    ) -> Option<Vec<(FieldIdx, &'h Expr<'h>)>> {
        let plain = self.types.expr_adjustments(init).is_empty();
        (plain && self.types.expr_ty_opt(init)? == whole).then_some(())?;
        match init.kind {
            ExprKind::Tup(items) => {
                let items = items.iter().enumerate();
                Some(
                    items
                        .map(|(i, item)| (FieldIdx::from_usize(i), item))
                        .collect(),
                )
            }
            ExprKind::Struct(path, items, StructTailExpr::None)
                if self.record(path, init.hir_id, whole) =>
            {
                items
                    .iter()
                    .map(|item| Some((self.types.opt_field_index(item.hir_id)?, item.expr)))
                    .collect()
            }
            _ => None,
        }
    }

    fn parameters(&mut self, body: &Body<'_>, arguments: Scope) -> Option<()> {
        for param in body.params {
            let pat = param.pat;
            let bound = if matches!(pat.kind, PatKind::Binding(..)) {
                vec![self.binding(pat)?]
            } else {
                let bound = self.pattern(pat, self.types.node_type_opt(pat.hir_id)?)?;
                let moves = bound
                    .iter()
                    .map(|&(field, id)| Event::Bind(id, Value::Part(pat.hir_id, field)));
                self.events.extend(moves);
                bound.into_iter().map(|(_, id)| id).collect()
            };
            self.acquire(bound, arguments)?;
        }
        Some(())
    }

    /// Bindings of one declaration start to live in order, in the same region.
    fn acquire(&mut self, bound: Vec<HirId>, region: Scope) -> Option<()> {
        let together = bound
            .iter()
            .all(|id| self.tree.var_scope(id.local_id) == Some(region));
        together.then(|| self.live.extend(bound))
    }

    fn initializer<'h>(&self, local: &LetStmt<'h>) -> Option<&'h Expr<'h>> {
        if local.ty.is_some()
            || local.els.is_some()
            || local.super_.is_some()
            || !matches!(local.source, LocalSource::Normal)
        {
            return None;
        }
        local.init
    }

    fn constructor(&self, init: &Expr<'_>) -> Option<()> {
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

    /// One constructor call directly initializes one binding.
    fn single(&mut self, pat: &Pat<'_>, init: &Expr<'_>) -> Option<Vec<HirId>> {
        self.constructor(init)?;
        let id = self.binding(pat)?;
        self.events.push(Event::Construct(init.span));
        self.events.push(Event::Bind(id, Value::Built(init.span)));
        Some(vec![id])
    }

    /// Build every part, then the whole, then move each part to its binding.
    fn split(&mut self, pat: &Pat<'_>, init: &Expr<'_>) -> Option<Vec<HirId>> {
        let whole = self.types.node_type_opt(pat.hir_id)?;
        let mut values = vec![None; parts(self.tcx, whole, self.method.owner)?];
        for (field, part) in self.literal(init, whole)? {
            self.constructor(part)?;
            self.events.push(Event::Construct(part.span));
            let slot = values.get_mut(field.as_usize())?;
            let first = slot.replace(Value::Built(part.span)).is_none();
            first.then_some(())?;
        }
        let values = values.into_iter().collect::<Option<Vec<_>>>()?;
        self.events.push(Event::Group(init.span, values.clone()));
        let bound = self.pattern(pat, whole)?;
        for &(field, id) in &bound {
            let value = values.get(field.as_usize())?.clone();
            self.events.push(Event::Bind(id, value));
        }
        Some(bound.into_iter().map(|(_, id)| id).collect())
    }

    fn local(&mut self, local: &LetStmt<'_>, at: (HirId, usize), current: Scope) -> Option<Scope> {
        let init = self.initializer(local)?;
        let bound = if matches!(local.pat.kind, PatKind::Binding(..)) {
            self.single(local.pat, init)?
        } else {
            self.split(local.pat, init)?
        };
        let owner = self.tree.var_scope(bound.first()?.local_id)?;
        let ScopeData::Remainder(first) = owner.data else {
            return None;
        };
        if owner.local_id != at.0.local_id || first.as_u32() as usize != at.1 {
            return None;
        }
        under(self.tree, owner, current)?;
        self.acquire(bound, owner)?;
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
