//! Check direct compiler scope edges before scheduling each owner. A bare
//! return exits every active scope and must end every enclosing block.
//! A pattern binds its parts in written order and is one declaration, so its
//! bindings share a region and close in the reverse of that order. A part that it
//! leaves out or only refers to stays in the variable or parameter it belongs to.
//! The plan knows which places are full after each statement. An assignment
//! evaluates its value first and then releases its target only if that is full,
//! and the end of a scope releases only the places that are still full. What is
//! left of one binding goes from its own destructor to its last part.

mod source;

use super::evidence::{self, Event};
use super::{Builder, Exit, Held, Holder, Path, Release, Value, join, kept, owners};
use rustc_hir::{
    BlockCheckMode, Body, Expr, ExprKind, HirId, LetStmt, LocalSource, Pat, PatKind, Stmt, StmtKind,
};
use rustc_middle::middle::region::{Scope, ScopeData, ScopeTree};
use rustc_middle::ty::{Ty, TyCtxt, TypeckResults};
use rustc_span::Span;
use serde_json::Value as Json;
use source::Part;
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

    /// A binding of a literal or of a reference holds nothing to release.
    fn idle(&mut self, root: HirId, init: &Expr<'_>) -> Option<Held> {
        if kept::scalar(self.types.node_type_opt(root)?) {
            self.written(init)?;
        } else {
            let whole = self.borrowed(init)?;
            self.events.push(Event::Borrow(root, Holder::whole(whole)));
        }
        Some(Held::new())
    }

    /// One binding gets what a literal or a call builds, or the value of another place.
    fn first(&mut self, root: HirId, init: &Expr<'_>) -> Option<Held> {
        let ty = self.types.node_type_opt(root)?;
        if kept::scalar(ty) || kept::reference(self.tcx, ty) {
            self.idle(root, init)
        } else if matches!(init.kind, ExprKind::Path(_) | ExprKind::Field(..)) {
            Some(Held::from([(Path::new(), self.assigned(init)?)]))
        } else {
            self.build(init, ty)
        }
    }

    fn initialize(&mut self, pat: &Pat<'_>, init: &Expr<'_>) -> Option<Vec<HirId>> {
        let root = self.name(pat)?;
        for (path, value) in self.first(root, init)? {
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
        self.targets.push(target.hir_id);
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

    /// The bindings of a declaration, each with its value.
    fn bound(&mut self, local: &LetStmt<'_>) -> Option<Vec<HirId>> {
        match local.init {
            None => Some(vec![self.empty(local.pat)?]),
            Some(init) if matches!(local.pat.kind, PatKind::Binding(..)) => {
                self.initialize(local.pat, init)
            }
            Some(init) => match self.named(init) {
                Some(root) => self.unpack(local.pat, root),
                None => self.split(local.pat, init),
            },
        }
    }

    fn local(&mut self, local: &LetStmt<'_>, at: (HirId, usize), current: Scope) -> Option<Scope> {
        if local.ty.is_some()
            || local.els.is_some()
            || local.super_.is_some()
            || !matches!(local.source, LocalSource::Normal)
        {
            return None;
        }
        let bound = self.bound(local)?;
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
