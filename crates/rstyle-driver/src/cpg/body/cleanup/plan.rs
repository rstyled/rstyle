//! Check direct compiler scope edges before scheduling each owner. A bare
//! return exits every active scope and must end every enclosing block.
//! A pattern binds its parts in written order and is one declaration, so its
//! bindings share a region and close in the reverse of that order.
//! The plan knows which holders are full after each statement. An assignment
//! evaluates its value first and then releases its target only if that is full,
//! and the end of a scope releases only the bindings that are still full.

use super::evidence::{self, Event, Value};
use super::{Builder, Exit, Holder, Method, Release, parts};
use rustc_abi::FieldIdx;
use rustc_hir::def::{DefKind, Res};
use rustc_hir::{
    BindingMode, BlockCheckMode, Body, Expr, ExprKind, HirId, LetStmt, LocalSource, Pat, PatKind,
    QPath, Stmt, StmtKind, StructTailExpr,
};
use rustc_middle::middle::region::{Scope, ScopeData, ScopeTree};
use rustc_middle::ty::{self, Ty, TyCtxt, TypeckResults};
use serde_json::Value as Json;
use std::collections::{HashMap, HashSet};

struct Walk<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    tree: &'tcx ScopeTree,
    types: &'tcx TypeckResults<'tcx>,
    method: &'a Method<'tcx>,
    declared: HashSet<HirId>,
    /// The bindings of the open scopes, full or not, in declaration order.
    live: Vec<HirId>,
    /// The holders that are full now.
    values: HashMap<Holder, Value>,
    /// The targets of all assignments so far.
    targets: Vec<HirId>,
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
    places: &[Json],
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
        declared: HashSet::new(),
        live: Vec::new(),
        values: HashMap::new(),
        targets: Vec::new(),
        releases: Vec::new(),
        events: Vec::new(),
    };
    walk.parameters(body, arguments)?;
    walk.block(body.value, destruction, 0)?;
    // A field that is still full here belongs to a record that closed with it.
    // Dropping the rest of a record is not a single call.
    if walk.declared != builder.bound || !walk.values.is_empty() || !walk.writes(builder, places) {
        return None;
    }
    (evidence::observed(builder, body, method)? == walk.events).then_some(walk.releases)
}

impl<'tcx> Walk<'_, 'tcx> {
    /// The compiler reports every write to a place of this body, in source
    /// order. Each one must be the target of an assignment in this plan.
    fn writes(&self, builder: &Builder<'_, 'tcx>, places: &[Json]) -> bool {
        let targets = self.targets.iter().map(|&id| builder.id(id));
        places.len() == self.targets.len()
            && places
                .iter()
                .zip(targets)
                .all(|(place, id)| place["access"] == "write" && place["node"] == id)
    }

    /// A name that takes a whole value, whether or not it can change later.
    fn name(&self, pat: &Pat<'_>) -> Option<HirId> {
        let PatKind::Binding(mode, id, _, None) = pat.kind else {
            return None;
        };
        (matches!(mode, BindingMode::NONE | BindingMode::MUT)
            && id == pat.hir_id
            && id.owner == self.tree.root_body?.owner
            && !pat.span.from_expansion()
            && self.types.pat_binding_modes().get(id) == Some(&mode))
        .then_some(id)
    }

    fn binding(&self, pat: &Pat<'_>) -> Option<HirId> {
        let id = self.name(pat)?;
        (self.types.node_type_opt(id)? == self.method.owner).then_some(id)
    }

    /// One name inside a pattern. A `mut` there is outside this closed form.
    fn part(&self, pat: &Pat<'_>) -> Option<HirId> {
        let PatKind::Binding(BindingMode::NONE, ..) = pat.kind else {
            return None;
        };
        self.binding(pat)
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
                .map(|(i, item)| Some((FieldIdx::from_usize(i), self.part(item)?)))
                .collect::<Option<Vec<_>>>()?,
            PatKind::Struct(ref path, items, None) if self.record(path, pat.hir_id, whole) => items
                .iter()
                .map(|item| {
                    if item.is_shorthand {
                        return None;
                    }
                    let field = self.types.opt_field_index(item.hir_id)?;
                    Some((field, self.part(item.pat)?))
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
                let id = self.binding(pat)?;
                self.values.insert(Holder::whole(id), Value::Whole(id));
                vec![id]
            } else {
                let bound = self.pattern(pat, self.types.node_type_opt(pat.hir_id)?)?;
                for &(field, id) in &bound {
                    self.fill(Holder::whole(id), Value::Part(pat.hir_id, field))?;
                }
                bound.into_iter().map(|(_, id)| id).collect()
            };
            self.acquire(bound, arguments)?;
        }
        Some(())
    }

    /// Bindings of one declaration start to live in order, in the same region.
    fn acquire(&mut self, bound: Vec<HirId>, region: Scope) -> Option<()> {
        for &id in &bound {
            let first = self.declared.insert(id);
            (first && self.tree.var_scope(id.local_id) == Some(region)).then_some(())?;
        }
        self.live.extend(bound);
        Some(())
    }

    /// A value enters a holder that must be empty.
    fn fill(&mut self, holder: Holder, value: Value) -> Option<()> {
        self.events.push(Event::Bind(holder, value.clone()));
        self.values.insert(holder, value).is_none().then_some(())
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

    fn build(&mut self, init: &Expr<'_>) -> Option<Value> {
        self.constructor(init)?;
        self.events.push(Event::Construct(init.span));
        Some(Value::Built(init.span))
    }

    /// Build every part of a literal in written order, then the whole. The
    /// values are listed by field index.
    fn group(&mut self, init: &Expr<'_>, whole: Ty<'tcx>) -> Option<Vec<Value>> {
        let mut values = vec![None; parts(self.tcx, whole, self.method.owner)?];
        for (field, part) in self.literal(init, whole)? {
            let value = self.build(part)?;
            let slot = values.get_mut(field.as_usize())?;
            slot.replace(value).is_none().then_some(())?;
        }
        let values = values.into_iter().collect::<Option<Vec<_>>>()?;
        self.events.push(Event::Group(init.span, values.clone()));
        Some(values)
    }

    /// One constructor call or literal directly initializes one binding.
    fn single(&mut self, pat: &Pat<'_>, init: &Expr<'_>) -> Option<Vec<HirId>> {
        let id = self.name(pat)?;
        let ty = self.types.node_type_opt(id)?;
        let filled = if ty == self.method.owner {
            vec![(Holder::whole(id), self.build(init)?)]
        } else {
            let values = self.group(init, ty)?.into_iter().enumerate();
            values
                .map(|(index, value)| (Holder::part(id, FieldIdx::from_usize(index)), value))
                .collect()
        };
        for (holder, value) in filled {
            self.fill(holder, value)?;
        }
        Some(vec![id])
    }

    /// Build the whole, then move each part to its binding.
    fn split(&mut self, pat: &Pat<'_>, init: &Expr<'_>) -> Option<Vec<HirId>> {
        let whole = self.types.node_type_opt(pat.hir_id)?;
        let values = self.group(init, whole)?;
        let bound = self.pattern(pat, whole)?;
        for &(field, id) in &bound {
            let value = values.get(field.as_usize())?.clone();
            self.fill(Holder::whole(id), value)?;
        }
        Some(bound.into_iter().map(|(_, id)| id).collect())
    }

    /// A binding of one owner, or a field of a binding that holds several.
    fn holder(&self, expr: &Expr<'_>) -> Option<Holder> {
        let (root, field) = match expr.kind {
            ExprKind::Field(base, _) => (base, Some(self.types.opt_field_index(expr.hir_id)?)),
            _ => (expr, None),
        };
        let ExprKind::Path(ref path) = root.kind else {
            return None;
        };
        let Res::Local(binding) = self.types.qpath_res(path, root.hir_id) else {
            return None;
        };
        let plain = [root, expr]
            .iter()
            .all(|expr| self.types.expr_adjustments(expr).is_empty());
        (plain && self.types.expr_ty_opt(expr)? == self.method.owner)
            .then_some(Holder { binding, field })
    }

    /// The assigned value comes from a constructor call, or empties another holder.
    fn assigned(&mut self, value: &Expr<'_>) -> Option<Value> {
        if matches!(value.kind, ExprKind::Call(..)) {
            return self.build(value);
        }
        let from = self.holder(value)?;
        self.values.remove(&from)
    }

    /// Leave a holder empty. What it still held is released, and MIR is checked
    /// against the very same order that will be emitted.
    fn release(&mut self, release: Release, event: Event) {
        if self.values.remove(&release.holder).is_some() {
            self.events.push(event);
            self.releases.push(release);
        }
    }

    /// The target of the assignment at this site, without its old value.
    fn target(&mut self, target: &Expr<'_>, site: HirId) -> Option<Holder> {
        let holder = self.holder(target)?;
        self.targets.push(target.hir_id);
        let exit = Exit::Assignment;
        let event = Event::Replace(holder, target.span);
        self.release(Release { holder, site, exit }, event);
        Some(holder)
    }

    /// Evaluate the value, release what the target still holds, then move the
    /// value in. Naming a local or its field has no effect of its own, so the
    /// order of the release and the evaluation of the target cannot be observed.
    fn assignment(&mut self, expr: &Expr<'_>) -> Option<()> {
        let ExprKind::Assign(target, value, _) = expr.kind else {
            return None;
        };
        let value = self.assigned(value)?;
        let holder = self.target(target, expr.hir_id)?;
        self.fill(holder, value)
    }

    fn local(&mut self, local: &LetStmt<'_>, at: (HirId, usize), current: Scope) -> Option<Scope> {
        if local.ty.is_some()
            || local.els.is_some()
            || local.super_.is_some()
            || !matches!(local.source, LocalSource::Normal)
        {
            return None;
        }
        let bound = match local.init {
            None => vec![self.binding(local.pat)?],
            Some(init) if matches!(local.pat.kind, PatKind::Binding(..)) => {
                self.single(local.pat, init)?
            }
            Some(init) => self.split(local.pat, init)?,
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

    /// Release what the ending bindings still hold, the last one first. A
    /// binding that never got a value, or lost it to a move, is skipped.
    fn close(&mut self, site: HirId, base: usize, exit: Exit) {
        for binding in self.live.split_off(base).into_iter().rev() {
            let holder = Holder::whole(binding);
            self.release(Release { holder, site, exit }, Event::Release(holder));
        }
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
                self.close(expr.hir_id, 0, Exit::Return);
                Some(true)
            }
            StmtKind::Semi(expr) if matches!(expr.kind, ExprKind::Assign(..)) => {
                under(self.tree, scope(expr.hir_id, ScopeData::Node), node)?;
                self.assignment(expr)?;
                Some(false)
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
        self.close(expr.hir_id, base, Exit::Block);
        Some(false)
    }
}
