//! Check direct compiler scope edges before scheduling each owner. A bare
//! return exits every active scope and must end every enclosing block.
//! A pattern binds its parts in written order and is one declaration, so its
//! bindings share a region and close in the reverse of that order.
//! The plan knows which places are full after each statement. An assignment
//! evaluates its value first and then releases its target only if that is full,
//! and the end of a scope releases only the places that are still full. What is
//! left of one binding goes from its own destructor to its last part.

use super::evidence::{self, Event};
use super::{Builder, Exit, Held, Holder, Path, Release, Step, Value, join, owners};
use rustc_abi::{FIRST_VARIANT, FieldIdx, VariantIdx};
use rustc_hir::def::{DefKind, Res};
use rustc_hir::def_id::DefId;
use rustc_hir::{
    BindingMode, BlockCheckMode, Body, Expr, ExprKind, HirId, LetStmt, LocalSource, Pat, PatKind,
    QPath, Stmt, StmtKind, StructTailExpr,
};
use rustc_middle::middle::region::{Scope, ScopeData, ScopeTree};
use rustc_middle::ty::{self, Ty, TyCtxt, TypeckResults};
use serde_json::Value as Json;
use std::collections::{HashMap, HashSet};

struct Walk<'tcx> {
    tcx: TyCtxt<'tcx>,
    tree: &'tcx ScopeTree,
    types: &'tcx TypeckResults<'tcx>,
    declared: HashSet<HirId>,
    /// The roots of the open scopes, full or not, in declaration order. A
    /// parameter without a name comes before the bindings of its pattern.
    live: Vec<HirId>,
    /// What each root holds now.
    values: HashMap<HirId, Held>,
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
        declared: HashSet::new(),
        live: Vec::new(),
        values: HashMap::new(),
        targets: Vec::new(),
        releases: Vec::new(),
        events: Vec::new(),
    };
    walk.parameters(body, arguments)?;
    walk.block(body.value, destruction, 0)?;
    if walk.declared != builder.bound || !walk.values.is_empty() || !walk.writes(builder, places) {
        return None;
    }
    (evidence::observed(builder, body)? == walk.events).then_some(walk.releases)
}

impl<'tcx> Walk<'tcx> {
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

    /// A name for one owner.
    fn binding(&self, pat: &Pat<'_>) -> Option<HirId> {
        let id = self.name(pat)?;
        owners::leaf(self.tcx, self.types.node_type_opt(id)?).map(|_| id)
    }

    /// One name inside a pattern. A `mut` there is outside this closed form.
    fn part(&self, pat: &Pat<'_>) -> Option<HirId> {
        let PatKind::Binding(BindingMode::NONE, ..) = pat.kind else {
            return None;
        };
        self.binding(pat)
    }

    /// The variant that a path names directly, not through an alias. A struct has
    /// one variant.
    fn record(&self, path: &QPath<'_>, id: HirId, whole: Ty<'tcx>) -> Option<VariantIdx> {
        let adt = whole.ty_adt_def()?;
        let Res::Def(kind, declared) = self.types.qpath_res(path, id) else {
            return None;
        };
        match kind {
            DefKind::Struct if declared == adt.did() => Some(FIRST_VARIANT),
            DefKind::Variant => {
                let mut variants = adt.variants().iter_enumerated();
                variants
                    .find(|(_, variant)| variant.def_id == declared)
                    .map(|(index, _)| index)
            }
            _ => None,
        }
    }

    /// The bindings of a flat pattern in written order, each with its part.
    /// Only a parameter may keep a part that a wildcard leaves out. A rest, a
    /// nested pattern and a field shorthand are outside this closed form.
    fn pattern(
        &self,
        pat: &Pat<'_>,
        whole: Ty<'tcx>,
        parameter: bool,
    ) -> Option<Vec<(Step, HirId)>> {
        if parameter && matches!(pat.kind, PatKind::Wild) {
            return Some(Vec::new());
        }
        let items: Vec<(FieldIdx, &Pat<'_>)> = match pat.kind {
            PatKind::Tuple(items, rest) if rest.as_opt_usize().is_none() => items
                .iter()
                .enumerate()
                .map(|(i, item)| (FieldIdx::from_usize(i), item))
                .collect(),
            PatKind::Struct(ref path, items, None) => {
                self.record(path, pat.hir_id, whole)?;
                items
                    .iter()
                    .filter(|item| !item.is_shorthand)
                    .map(|item| Some((self.types.opt_field_index(item.hir_id)?, item.pat)))
                    .collect::<Option<_>>()?
            }
            _ => return None,
        };
        let complete = items.len() == owners::members(self.tcx, whole, None)?.len();
        (complete && !pat.span.from_expansion()).then_some(())?;
        items
            .into_iter()
            .filter(|(_, item)| !(parameter && matches!(item.kind, PatKind::Wild)))
            .map(|(field, item)| Some((Step::Field(field), self.part(item)?)))
            .collect()
    }

    /// The parts of a literal in evaluation order, each with its position.
    fn literal<'h>(&self, init: &Expr<'h>, whole: Ty<'tcx>) -> Option<Vec<(Step, &'h Expr<'h>)>> {
        let plain = self.types.expr_adjustments(init).is_empty();
        (plain && self.types.expr_ty_opt(init)? == whole).then_some(())?;
        let numbered = |items: &'h [Expr<'h>]| items.iter().enumerate().collect::<Vec<_>>();
        let (variant, items) = match init.kind {
            ExprKind::Tup(items) | ExprKind::Array(items) => (FIRST_VARIANT, numbered(items)),
            ExprKind::Call(callee, items) => {
                let named = self.constructor(callee)?;
                let mut variants = whole.ty_adt_def()?.variants().iter_enumerated();
                let found = variants.find(|(_, variant)| variant.ctor_def_id() == Some(named))?;
                (found.0, numbered(items))
            }
            ExprKind::Struct(path, items, StructTailExpr::None) => {
                let variant = self.record(path, init.hir_id, whole)?;
                let items = items
                    .iter()
                    .map(|item| {
                        let field = self.types.opt_field_index(item.hir_id)?;
                        Some((field.as_usize(), item.expr))
                    })
                    .collect::<Option<_>>()?;
                (variant, items)
            }
            _ => return None,
        };
        let parts = owners::members(self.tcx, whole, Some(variant))?;
        (parts.len() == items.len()).then_some(())?;
        items
            .into_iter()
            .map(|(index, item)| Some((parts.get(index)?.0, item)))
            .collect()
    }

    /// A plain parameter is its binding. Any other one stays a root of its own,
    /// and its pattern moves parts out of it.
    fn parameters(&mut self, body: &Body<'_>, arguments: Scope) -> Option<()> {
        for param in body.params {
            let root = param.pat.hir_id;
            let whole = self.types.node_type_opt(root)?;
            self.values
                .insert(root, owners::given(self.tcx, whole, root)?);
            let bound = if matches!(param.pat.kind, PatKind::Binding(..)) {
                vec![self.name(param.pat)?]
            } else {
                self.unpack(param.pat, whole)?
            };
            self.acquire(bound, arguments)?;
        }
        Some(())
    }

    /// The unnamed value of a parameter lives before the parts that leave it.
    fn unpack(&mut self, pat: &Pat<'_>, whole: Ty<'tcx>) -> Option<Vec<HirId>> {
        let root = pat.hir_id;
        self.live.push(root);
        let bound = self.pattern(pat, whole, true)?;
        for &(step, id) in &bound {
            let path = vec![step];
            let value = self.take(&Holder { root, path })?;
            self.fill(Holder::whole(id), value)?;
        }
        Some(bound.into_iter().map(|(_, id)| id).collect())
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

    /// A value enters a place that must be empty.
    fn fill(&mut self, holder: Holder, value: Value) -> Option<()> {
        self.events.push(Event::Bind(holder.clone(), value.clone()));
        let held = self.values.entry(holder.root).or_default();
        held.insert(holder.path, value).is_none().then_some(())
    }

    fn take(&mut self, holder: &Holder) -> Option<Value> {
        self.values.get_mut(&holder.root)?.remove(&holder.path)
    }

    /// The constructor that a callee names directly.
    fn constructor(&self, callee: &Expr<'_>) -> Option<DefId> {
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
        (declared == ctor && self.types.expr_adjustments(callee).is_empty()).then_some(ctor)
    }

    /// A call of the constructor of one owner with a literal.
    fn single(&self, init: &Expr<'_>, owner: &owners::Leaf<'tcx>) -> Option<()> {
        let ExprKind::Call(callee, [arg]) = init.kind else {
            return None;
        };
        (self.constructor(callee)? == owner.constructor
            && matches!(arg.kind, ExprKind::Lit(_))
            && self.types.expr_ty_opt(arg)? == owner.field
            && [init, arg]
                .iter()
                .all(|expr| self.types.expr_adjustments(expr).is_empty()))
        .then_some(())
    }

    /// Build every part of a literal in written order, then the whole. A whole
    /// with a destructor of its own is one more value.
    fn build(&mut self, init: &Expr<'_>, whole: Ty<'tcx>) -> Option<Held> {
        let built = Value::Built(init.span);
        if let Some(owner) = owners::leaf(self.tcx, whole) {
            self.single(init, &owner)?;
            self.events.push(Event::Construct(init.span));
            return Some(Held::from([(Path::new(), built)]));
        }
        let mut held = Held::new();
        for (step, part) in self.literal(init, whole)? {
            let ty = self.types.expr_ty_opt(part)?;
            for (below, value) in self.build(part, ty)? {
                let first = held.insert(join(&[step], &below), value).is_none();
                first.then_some(())?;
            }
        }
        if owners::dropped(self.tcx, whole) {
            held.insert(Path::new(), built);
        }
        self.events.push(Event::Group(init.span, held.clone()));
        Some(held)
    }

    /// One constructor call or literal directly initializes one binding.
    fn initialize(&mut self, pat: &Pat<'_>, init: &Expr<'_>) -> Option<Vec<HirId>> {
        let root = self.name(pat)?;
        let ty = self.types.node_type_opt(root)?;
        for (path, value) in self.build(init, ty)? {
            self.fill(Holder { root, path }, value)?;
        }
        Some(vec![root])
    }

    /// Build the whole, then move each part to its binding.
    fn split(&mut self, pat: &Pat<'_>, init: &Expr<'_>) -> Option<Vec<HirId>> {
        let whole = self.types.node_type_opt(pat.hir_id)?;
        let mut held = self.build(init, whole)?;
        let bound = self.pattern(pat, whole, false)?;
        for &(step, id) in &bound {
            let value = held.remove([step].as_slice())?;
            self.fill(Holder::whole(id), value)?;
        }
        held.is_empty()
            .then(|| bound.into_iter().map(|(_, id)| id).collect())
    }

    /// A binding of one owner, or a field of a binding that holds several.
    fn holder(&self, expr: &Expr<'_>) -> Option<Holder> {
        let (base, path) = match expr.kind {
            ExprKind::Field(base, _) => {
                let field = self.types.opt_field_index(expr.hir_id)?;
                (base, vec![Step::Field(field)])
            }
            _ => (expr, Path::new()),
        };
        let ExprKind::Path(ref name) = base.kind else {
            return None;
        };
        let Res::Local(root) = self.types.qpath_res(name, base.hir_id) else {
            return None;
        };
        let plain = [base, expr]
            .iter()
            .all(|expr| self.types.expr_adjustments(expr).is_empty());
        (plain && owners::leaf(self.tcx, self.types.expr_ty_opt(expr)?).is_some())
            .then_some(Holder { root, path })
    }

    /// The assigned value comes from a constructor call, or empties another place.
    fn assigned(&mut self, value: &Expr<'_>) -> Option<Value> {
        if matches!(value.kind, ExprKind::Call(..)) {
            let owner = self.types.expr_ty_opt(value)?;
            owners::leaf(self.tcx, owner)?;
            return self.build(value, owner)?.remove(&Path::new());
        }
        let from = self.holder(value)?;
        self.take(&from)
    }

    /// MIR is checked against the very same order that will be emitted.
    fn release(&mut self, release: Release, event: Event) {
        self.events.push(event);
        self.releases.push(release);
    }

    /// The target of the assignment at this site, without its old value. A field
    /// of a packed value is no target, even if it is empty.
    fn target(&mut self, target: &Expr<'_>, site: HirId) -> Option<Holder> {
        let holder = self.holder(target)?;
        let whole = self.types.node_type_opt(holder.root)?;
        owners::along(self.tcx, whole, &holder.path)?;
        self.targets.push(target.hir_id);
        if self.take(&holder).is_some() {
            let event = Event::Replace(holder.clone(), target.span);
            let release = Release {
                holder: holder.clone(),
                site,
                exit: Exit::Assignment,
            };
            self.release(release, event);
        }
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
                self.initialize(local.pat, init)?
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

    /// Release what the ending roots still hold, the last root first. The order
    /// of the paths is the order inside one root. A root that never got a value,
    /// or lost it to a move, is skipped.
    fn close(&mut self, site: HirId, base: usize, exit: Exit) {
        for root in self.live.split_off(base).into_iter().rev() {
            for path in self.values.remove(&root).unwrap_or_default().into_keys() {
                let holder = Holder { root, path };
                let event = Event::Release(holder.clone());
                self.release(Release { holder, site, exit }, event);
            }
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
