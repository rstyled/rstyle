//! Check direct compiler scope edges before scheduling each owner. A bare
//! return exits every active scope and must end every enclosing block.
//! A pattern binds its parts in written order and is one declaration, so its
//! bindings share a region and close in the reverse of that order. A part that it
//! leaves out or only refers to stays in the variable or parameter it belongs to.
//! The plan knows which places are full after each statement. An assignment
//! evaluates its value first and then releases its target only if that is full,
//! and the end of a scope releases only the places that are still full. What is
//! left of one binding goes from its own destructor to its last part.
//! An unnamed value has the region that the compiler gives it, see `values`. A
//! destructuring assignment is a block with two more of these regions, see `unpacked`.

mod source;
mod unpacked;
mod values;

use super::evidence::{self, Event};
use super::{Builder, Exit, Held, Holder, Path, Release, Temporary, Value, join, kept, owners};
use rustc_hir::{
    BlockCheckMode, Body, Expr, ExprKind, HirId, LetStmt, LocalSource, Pat, PatKind, Stmt, StmtKind,
};
use rustc_middle::middle::region::{FirstStatementIndex, Scope, ScopeData, ScopeTree};
use rustc_middle::ty::{Ty, TyCtxt, TypeckResults};
use rustc_span::Span;
use serde_json::Value as Json;
use source::Part;
use std::collections::{HashMap, HashSet};
use unpacked::unpacks;
use values::Regions;

/// How the compiler reports the use of a place: its access and its mode.
type Use = [&'static str; 2];
const WRITTEN: Use = ["write", "value"];
const BORROWED: Use = ["read", "exclusive"];

/// The releases in their order, and the unnamed values among the holders. Those
/// that only refer to other values are listed too.
pub(super) struct Plan {
    pub releases: Vec<Release>,
    pub temporaries: Vec<Temporary>,
}

struct Walk<'tcx> {
    tcx: TyCtxt<'tcx>,
    tree: &'tcx ScopeTree,
    types: &'tcx TypeckResults<'tcx>,
    declared: HashSet<HirId>,
    /// The names that the compiler gives to the parts of a tuple that is assigned.
    parts: HashSet<HirId>,
    /// The roots of the open scopes, full or not, in the order they started. A
    /// parameter without a name comes before the bindings of its pattern.
    live: Vec<HirId>,
    /// What each root holds now.
    values: HashMap<HirId, Held>,
    /// The targets of all assignments so far, and the places borrowed to be written.
    targets: Vec<(HirId, Use)>,
    temporaries: Vec<Temporary>,
    /// Whether the source has any value that owns nothing.
    unowned: bool,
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

pub(super) fn plan<'tcx>(
    builder: &Builder<'_, 'tcx>,
    body: &Body<'tcx>,
    places: &[Json],
) -> Option<Plan> {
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
        parts: HashSet::new(),
        live: Vec::new(),
        values: HashMap::new(),
        targets: Vec::new(),
        temporaries: Vec::new(),
        unowned: false,
        releases: Vec::new(),
        events: Vec::new(),
    };
    walk.parameters(body, arguments)?;
    walk.block(body.value, destruction, 0)?;
    if walk.releases.is_empty() || !walk.complete(builder, places) {
        return None;
    }
    let unnamed = (&walk.parts, &walk.temporaries[..], walk.unowned);
    let observed = evidence::observed(builder, body, unnamed)?;
    (observed == walk.events).then_some(Plan {
        releases: walk.releases,
        temporaries: walk.temporaries,
    })
}

impl<'tcx> Walk<'tcx> {
    /// Every name was met, and every value has left its place. The compiler reports
    /// every write to a place of this body and every exclusive borrow of one, in source
    /// order. Each one must be a target in this plan.
    fn complete(&self, builder: &Builder<'_, 'tcx>, places: &[Json]) -> bool {
        let same = |(place, (id, used)): (&Json, &(HirId, Use))| {
            let [access, mode] = *used;
            place["node"] == builder.id(*id) && place["access"] == access && place["mode"] == mode
        };
        let names: HashSet<_> = self.declared.union(&self.parts).copied().collect();
        names == builder.bound
            && self.values.is_empty()
            && places.len() == self.targets.len()
            && places.iter().zip(&self.targets).all(same)
    }

    fn parameters(&mut self, body: &Body<'_>, arguments: Scope) -> Option<()> {
        for param in body.params {
            let bound = self.receive(param.pat)?;
            self.acquire(bound, arguments)?;
        }
        Some(())
    }

    /// A plain parameter is its binding. Any other one stays a root of its own,
    /// and its pattern moves parts out of it. That unnamed value lives before them.
    fn receive(&mut self, pat: &Pat<'_>) -> Option<Vec<HirId>> {
        let root = pat.hir_id;
        let whole = self.types.node_type_opt(root)?;
        self.values
            .insert(root, owners::given(self.tcx, whole, root)?);
        if matches!(pat.kind, PatKind::Binding(..)) {
            return Some(vec![self.name(pat)?]);
        }
        self.live.push(root);
        self.unpack(pat, root)
    }

    /// Each name takes its part out of the root, or refers to it there. The root
    /// keeps every part that is not taken.
    fn unpack(&mut self, pat: &Pat<'_>, root: HirId) -> Option<Vec<HirId>> {
        let whole = self.types.node_type_opt(pat.hir_id)?;
        (self.types.node_type_opt(root)? == whole).then_some(())?;
        let bound = self.pattern(pat, whole, true)?;
        for part in &bound {
            let path = vec![part.step];
            let from = Holder { root, path };
            if part.borrowed {
                self.events.push(Event::Borrow(part.id, from));
            } else {
                let value = self.take(&from)?;
                self.fill(Holder::whole(part.id), value)?;
            }
        }
        Some(bound.into_iter().map(|part| part.id).collect())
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

    /// What a literal or a call holds once all of it is built.
    fn build(&mut self, init: &Expr<'_>, whole: Ty<'tcx>) -> Option<Held> {
        if let Some(owner) = owners::leaf(self.tcx, whole) {
            self.single(init, &owner)?;
            self.events.push(Event::Construct(init.span));
            return Some(Held::from([(Path::new(), Value::Built(init.span))]));
        }
        match kept::content(self.tcx, whole) {
            Some(inner) => self.keep(init, inner),
            None => self.group(init, whole),
        }
    }

    /// `ManuallyDrop::new` turns all that its argument holds into one kept value.
    fn keep(&mut self, init: &Expr<'_>, inner: Ty<'tcx>) -> Option<Held> {
        let held = self.build(self.wrapped(init, inner)?, inner)?;
        self.events.push(Event::Keep(init.span, held));
        Some(Held::from([(Path::new(), Value::Kept(init.span))]))
    }

    /// What one part of a literal holds. The base of a struct update loses the field
    /// that it gives, and a number in a union is nothing to release.
    fn supply(&mut self, part: Part<'_>, union: bool) -> Option<Held> {
        let init = match part {
            Part::Written(init) => init,
            Part::Omitted(from) => return Some(Held::from([(Path::new(), self.take(&from)?)])),
        };
        let ty = self.types.expr_ty_opt(init)?;
        if union && ty.is_integral() {
            self.written(init)?;
            return Some(Held::new());
        }
        self.build(init, ty)
    }

    /// Build every part of a literal in written order, then the whole, which can be
    /// one more value itself.
    fn group(&mut self, init: &Expr<'_>, whole: Ty<'tcx>) -> Option<Held> {
        let mut held = Held::new();
        for (step, part) in self.literal(init, whole)? {
            for (below, value) in self.supply(part, whole.is_union())? {
                let first = held.insert(join(&[step], &below), value).is_none();
                first.then_some(())?;
            }
        }
        let own = owners::itself(self.tcx, whole, init.span);
        held.extend(own.map(|value| (Path::new(), value)));
        self.events.push(Event::Group(init.span, held.clone()));
        Some(held)
    }

    /// A binding of a literal, or of a reference to a whole variable. Neither holds
    /// anything to release.
    fn idle(&mut self, root: HirId, init: &Expr<'_>) -> Option<Held> {
        let ty = self.types.node_type_opt(root)?;
        if kept::scalar(ty) {
            self.written(init)?;
        } else {
            kept::reference(self.tcx, ty).then_some(())?;
            let whole = self.borrowed(init)?;
            self.events.push(Event::Borrow(root, Holder::whole(whole)));
        }
        Some(Held::new())
    }

    /// One binding gets the value of another place, what a literal or a call builds, or
    /// a part of an unnamed value.
    fn owned(&mut self, init: &Expr<'_>, regions: Regions) -> Option<Held> {
        if self.holder(init).is_some() {
            return Some(Held::from([(Path::new(), self.assigned(init)?)]));
        }
        self.initial(init, regions)
    }

    /// What one binding gets first. One without an owner can refer to an unnamed value.
    fn first(&mut self, root: HirId, init: &Expr<'_>, regions: Regions) -> Option<Held> {
        if let Some(nothing) = self.idle(root, init) {
            return Some(nothing);
        }
        if owners::plain(self.tcx, self.types.node_type_opt(root)?) {
            return self.referred(init, regions).map(|()| Held::new());
        }
        self.owned(init, regions)
    }

    fn initialize(
        &mut self,
        pat: &Pat<'_>,
        init: &Expr<'_>,
        regions: Regions,
    ) -> Option<Vec<HirId>> {
        let root = self.name(pat)?;
        for (path, value) in self.first(root, init, regions)? {
            self.fill(Holder { root, path }, value)?;
        }
        Some(vec![root])
    }

    /// Build the whole, then move each part to its binding.
    fn split(&mut self, pat: &Pat<'_>, init: &Expr<'_>) -> Option<Vec<HirId>> {
        let whole = self.types.node_type_opt(pat.hir_id)?;
        let mut held = self.build(init, whole)?;
        let bound = self.pattern(pat, whole, false)?;
        for part in &bound {
            let value = held.remove([part.step].as_slice())?;
            self.fill(Holder::whole(part.id), value)?;
        }
        held.is_empty()
            .then(|| bound.into_iter().map(|part| part.id).collect())
    }

    /// The assigned value comes from a constructor call, or empties another place.
    fn assigned(&mut self, value: &Expr<'_>) -> Option<Value> {
        if matches!(value.kind, ExprKind::Call(..)) {
            let ty = self.types.expr_ty_opt(value)?;
            owners::alone(self.tcx, ty).then_some(())?;
            return self.build(value, ty)?.remove(&Path::new());
        }
        let from = self.holder(value)?;
        self.take(&from)
    }

    /// MIR is checked against the very same order that will be emitted.
    fn release(&mut self, release: Release, event: Event) {
        self.events.push(event);
        self.releases.push(release);
    }

    /// The old value of a target is released there, but a kept one is only lost.
    fn replace(&mut self, holder: &Holder, span: Span, site: HirId) {
        match self.take(holder) {
            None => {}
            Some(old) if old.kept() => self.events.push(Event::Lose(holder.clone())),
            Some(_) => {
                let event = Event::Replace(holder.clone(), span);
                let release = Release {
                    holder: holder.clone(),
                    site,
                    exit: Exit::Assignment,
                };
                self.release(release, event);
            }
        }
    }

    /// The target of the assignment at this site, without its old value. A field
    /// of a packed value is no target, even if it is empty.
    fn target(&mut self, target: &Expr<'_>, site: HirId) -> Option<Holder> {
        let holder = self.holder(target)?;
        let whole = self.types.node_type_opt(holder.root)?;
        owners::along(self.tcx, whole, &holder.path)?;
        self.targets.push((target.hir_id, WRITTEN));
        self.replace(&holder, target.span, site);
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

    /// The bindings of one declaration. What its initializer leaves without a name
    /// ends with the statement, or with the bindings if it is extended.
    fn bound(&mut self, local: &LetStmt<'_>, regions: Regions) -> Option<Vec<HirId>> {
        match local.init {
            None => Some(vec![self.empty(local.pat)?]),
            Some(init) if matches!(local.pat.kind, PatKind::Binding(..)) => {
                self.initialize(local.pat, init, regions)
            }
            Some(init) => match self.named(init) {
                Some(root) => self.unpack(local.pat, root),
                None => self.split(local.pat, init),
            },
        }
    }

    fn local(&mut self, local: &LetStmt<'_>, regions: Regions) -> Option<()> {
        if local.ty.is_some()
            || local.els.is_some()
            || local.super_.is_some()
            || !matches!(local.source, LocalSource::Normal)
        {
            return None;
        }
        let bound = self.bound(local, regions)?;
        (!bound.is_empty()).then_some(())?;
        self.acquire(bound, regions.rest?.0)?;
        if let Some(init) = local.init {
            self.end(regions.inner.0, init.hir_id);
        }
        Some(())
    }

    /// Release what the ending roots still hold, the last root first. The order
    /// of the paths is the order inside one root. A root that never got a value,
    /// or lost it to a move, is skipped, and so is each kept value.
    fn close(&mut self, site: HirId, base: usize, exit: Exit) {
        for root in self.live.split_off(base).into_iter().rev() {
            let held = self.values.remove(&root).unwrap_or_default();
            for (path, _) in held.into_iter().filter(|(_, value)| !value.kept()) {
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
            StmtKind::Semi(expr) if unpacks(expr) => {
                under(self.tree, scope(expr.hir_id, ScopeData::Node), node)?;
                self.unpack_into(expr, depth).map(|()| false)
            }
            StmtKind::Semi(expr) if !matches!(expr.kind, ExprKind::Block(..)) => {
                self.expression(expr, (node, stmt.hir_id), depth)
            }
            StmtKind::Semi(expr) | StmtKind::Expr(expr) => self.block(expr, node, depth + 1),
            StmtKind::Item(_) => None,
        }
    }

    /// Whether the statement leaves the function.
    fn expression(&mut self, expr: &Expr<'_>, inner: (Scope, HirId), depth: usize) -> Option<bool> {
        under(self.tree, scope(expr.hir_id, ScopeData::Node), inner.0)?;
        match expr.kind {
            ExprKind::Ret(None) => {
                self.close(expr.hir_id, 0, Exit::Return);
                Some(true)
            }
            ExprKind::Assign(..) => self.assignment(expr).map(|()| false),
            _ => {
                let rest = None;
                self.discard(expr, Regions { inner, rest, depth })
            }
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
                let first = FirstStatementIndex::from_usize(i);
                let rest = scope(block.hir_id, ScopeData::Remainder(first));
                under(self.tree, rest, current)?;
                let node = scope(stmt.hir_id, ScopeData::Node);
                let regions = Regions {
                    inner: (node, local.hir_id),
                    rest: Some((rest, expr.hir_id)),
                    depth,
                };
                self.local(local, regions)?;
                current = rest;
            }
            if self.statement(stmt, current, depth)? {
                return (i + 1 == block.stmts.len()).then_some(true);
            }
        }
        self.close(expr.hir_id, base, Exit::Block);
        Some(false)
    }
}
