//! Values without a name. One that something refers to, or that a statement throws
//! away, keeps a place of its own until its region ends. The compiler says which
//! region that is: the statement, the tail of a block, or, if a `let` extends it, the
//! rest of the block. The last value of a region is released first.
//! A value that owns nothing is followed only for the unnamed values in it.

use super::super::{Exit, Held, Holder, Path, Temporary, join, owners};
use super::{BORROWED, Walk, scope, under};
use rustc_hir::{
    Arm, Block, BlockCheckMode, BorrowKind, Expr, ExprKind, HirId, MatchSource, Mutability,
};
use rustc_middle::middle::region::{Scope, ScopeData};
use std::collections::HashSet;

/// Where an unnamed value may end, each region with the node that ends with it.
#[derive(Clone, Copy)]
pub(super) struct Regions {
    /// The statement or the tail that is evaluated.
    pub inner: (Scope, HirId),
    /// The rest of the block after the `let` that is evaluated.
    pub rest: Option<(Scope, HirId)>,
    pub depth: usize,
}

impl Regions {
    fn end(self, region: Scope) -> Option<HirId> {
        let known = [Some(self.inner), self.rest];
        let mut known = known.into_iter().flatten();
        known.find(|(at, _)| *at == region).map(|(_, node)| node)
    }
}

/// What a place expression leads to: a part of a root, or something that a
/// reference or an unnamed group of references leads to.
enum Place {
    Own(Holder),
    Behind,
}

/// Whether the evaluation of an expression ends at a bare return in a tuple.
fn stops(expr: &Expr<'_>) -> bool {
    match expr.kind {
        ExprKind::Ret(None) => true,
        ExprKind::Tup(items) => items.iter().any(stops),
        _ => false,
    }
}

/// A shared reference to a literal is a constant, not a temporary.
fn constant(expr: &Expr<'_>) -> bool {
    match expr.kind {
        ExprKind::AddrOf(BorrowKind::Ref, Mutability::Not, inner) => {
            matches!(inner.kind, ExprKind::Lit(_))
        }
        _ => false,
    }
}

impl<'tcx> Walk<'tcx> {
    /// The value of a statement is thrown away. Whether that leaves the function.
    pub(super) fn discard(&mut self, expr: &Expr<'_>, regions: Regions) -> Option<bool> {
        if stops(expr) {
            self.unfinished(expr, regions.inner.0)?;
            return Some(true);
        }
        self.evaluate(expr, regions)?;
        self.end(regions.inner.0, expr.hir_id);
        Some(false)
    }

    fn evaluate(&mut self, expr: &Expr<'_>, regions: Regions) -> Option<()> {
        if owners::supported(self.tcx, self.types.expr_ty_opt(expr)?) {
            return self.materialize(expr, None, regions).map(drop);
        }
        self.plain(expr, regions)
    }

    /// Release what a region ends with. An extended value can be younger, and stays.
    pub(super) fn end(&mut self, region: Scope, site: HirId) {
        let ending = self.temporaries.iter().filter(|kept| kept.region == region);
        let ending: HashSet<_> = ending.map(|kept| kept.id).collect();
        self.live.sort_by_key(|id| ending.contains(id));
        let base = self.live.partition_point(|id| !ending.contains(id));
        self.close(site, base, Exit::Expression);
    }

    fn hold(&mut self, kept: Temporary, held: Held) -> Option<()> {
        let root = kept.id;
        self.live.push(root);
        self.temporaries.push(kept);
        for (path, value) in held {
            self.fill(Holder { root, path }, value)?;
        }
        Some(())
    }

    /// An expression whose value is used where it is gets a place of its own.
    fn materialize(
        &mut self,
        expr: &Expr<'_>,
        user: Option<HirId>,
        regions: Regions,
    ) -> Option<Place> {
        let id = expr.hir_id;
        let region = self.tree.temporary_scope(id.local_id).temp_lifetime?;
        let end = regions.end(region)?;
        let kept = Temporary {
            id,
            region,
            end,
            user,
        };
        let ty = self.types.expr_ty_opt(expr)?;
        if !owners::supported(self.tcx, ty) {
            return self.aside(expr, kept, regions);
        }
        let held = self.build(expr, ty)?;
        self.hold(kept, held)?;
        Some(Place::Own(Holder::whole(id)))
    }

    /// A place for a value that owns nothing. Without a temporary in it, the value may
    /// be a constant, which has none.
    fn aside(&mut self, expr: &Expr<'_>, kept: Temporary, regions: Regions) -> Option<Place> {
        let before = self.temporaries.len();
        self.plain(expr, regions)?;
        (self.temporaries.len() > before).then_some(())?;
        self.temporaries.push(kept);
        Some(Place::Behind)
    }

    pub(super) fn plain(&mut self, expr: &Expr<'_>, regions: Regions) -> Option<()> {
        let direct = self.types.expr_adjustments(expr).is_empty();
        (direct && owners::plain(self.tcx, self.types.expr_ty_opt(expr)?)).then_some(())?;
        self.unowned = true;
        match expr.kind {
            ExprKind::AddrOf(BorrowKind::Ref, mode, inner) => {
                self.borrow(expr, (mode, inner), regions)
            }
            _ => self.composed(expr, regions),
        }
    }

    fn composed(&mut self, expr: &Expr<'_>, regions: Regions) -> Option<()> {
        match expr.kind {
            ExprKind::Tup(items) => items.iter().try_for_each(|item| self.item(item, regions)),
            ExprKind::Block(..) | ExprKind::Match(..) => self.scoped(expr, regions),
            _ => self.step(expr, regions).map(drop),
        }
    }

    /// An expression with a region of its own.
    fn scoped(&mut self, expr: &Expr<'_>, regions: Regions) -> Option<()> {
        match expr.kind {
            ExprKind::Block(block, None) => self.tail(expr, block, regions),
            ExprKind::Match(scrutinee, [arm], MatchSource::Normal) => {
                self.matched(expr, (scrutinee, arm), regions)
            }
            _ => None,
        }
    }

    /// Only a value that this function owns may be borrowed to be written. The
    /// compiler reports such a borrow of a named one.
    fn borrow(
        &mut self,
        expr: &Expr<'_>,
        (mode, inner): (Mutability, &Expr<'_>),
        regions: Regions,
    ) -> Option<()> {
        if constant(expr) {
            return Some(());
        }
        let place = self.place(inner, expr.hir_id, regions)?;
        if mode.is_not() {
            return Some(());
        }
        let Place::Own(holder) = place else {
            return None;
        };
        if !self.unnamed(holder.root) {
            self.targets.push((inner.hir_id, BORROWED));
        }
        Some(())
    }

    fn unnamed(&self, root: HirId) -> bool {
        self.temporaries.iter().any(|kept| kept.id == root)
    }

    /// The place that an expression names, or the one that its value gets.
    fn place(&mut self, expr: &Expr<'_>, user: HirId, regions: Regions) -> Option<Place> {
        match expr.kind {
            ExprKind::Path(_) => Some(Place::Own(Holder::whole(self.named(expr)?))),
            ExprKind::Field(..) | ExprKind::Index(..) | ExprKind::Unary(..) => {
                self.step(expr, regions)
            }
            _ => self.materialize(expr, Some(user), regions),
        }
    }

    fn step(&mut self, expr: &Expr<'_>, regions: Regions) -> Option<Place> {
        let (base, step) = self.above(expr)?;
        let place = self.place(base, expr.hir_id, regions)?;
        Some(match (place, step) {
            (Place::Own(Holder { root, path }), Some(step)) => {
                let path = join(&path, &[step]);
                Place::Own(Holder { root, path })
            }
            _ => Place::Behind,
        })
    }

    /// The owners that a new binding takes: those of a literal, or one that leaves an
    /// unnamed value. That value keeps its other parts.
    pub(super) fn initial(&mut self, init: &Expr<'_>, regions: Regions) -> Option<Held> {
        let ty = self.types.expr_ty_opt(init)?;
        if !matches!(init.kind, ExprKind::Field(..)) {
            return self.build(init, ty);
        }
        owners::leaf(self.tcx, ty)?;
        let Place::Own(from) = self.step(init, regions)? else {
            return None;
        };
        self.unnamed(from.root).then_some(())?;
        Some(Held::from([(Path::new(), self.take(&from)?)]))
    }

    /// A binding without an owner starts with a reference to an unnamed value, with a
    /// number from one, or with a reference to a constant.
    pub(super) fn referred(&mut self, init: &Expr<'_>, regions: Regions) -> Option<()> {
        let before = self.temporaries.len();
        self.plain(init, regions)?;
        (constant(init) || self.temporaries.len() > before).then_some(())
    }

    /// A block that is only a tail. The unnamed values of the tail end before those of
    /// the statement around it.
    fn tail(&mut self, expr: &Expr<'_>, block: &Block<'_>, regions: Regions) -> Option<()> {
        let value = block.expr?;
        let direct = block.stmts.is_empty() && matches!(block.rules, BlockCheckMode::DefaultBlock);
        (direct && regions.depth < 32).then_some(())?;
        let region = scope(value.hir_id, ScopeData::Node);
        let end = scope(value.hir_id, ScopeData::Destruction);
        let inside = scope(block.hir_id, ScopeData::Node);
        under(self.tree, region, end)?;
        under(self.tree, end, inside)?;
        under(self.tree, inside, scope(expr.hir_id, ScopeData::Node))?;
        let regions = Regions {
            inner: (region, value.hir_id),
            depth: regions.depth + 1,
            ..regions
        };
        self.plain(value, regions)?;
        self.end(region, value.hir_id);
        Some(())
    }

    /// The scrutinee is a place, and stays where it is while the arm runs. The arm can
    /// take single parts out of it if it is a variable or a parameter.
    fn matched(
        &mut self,
        expr: &Expr<'_>,
        (scrutinee, arm): (&Expr<'_>, &Arm<'_>),
        regions: Regions,
    ) -> Option<()> {
        self.place(scrutinee, expr.hir_id, regions)?;
        let whole = self.types.expr_ty_opt(scrutinee)?;
        let names = match self.copied(arm.pat, whole) {
            Some(names) => names,
            None => self.unpack(arm.pat, self.named(scrutinee)?)?,
        };
        let end = scope(arm.hir_id, ScopeData::Destruction);
        under(self.tree, end, scope(expr.hir_id, ScopeData::Node))?;
        self.arm(arm, names, regions.depth + 1)
    }

    /// The one arm always runs, and must not leave the function. What its names still
    /// hold is released at the end of its block.
    fn arm(&mut self, arm: &Arm<'_>, names: Vec<HirId>, depth: usize) -> Option<()> {
        let region = scope(arm.hir_id, ScopeData::Node);
        under(self.tree, region, scope(arm.hir_id, ScopeData::Destruction))?;
        arm.guard.is_none().then_some(())?;
        let base = self.live.len();
        self.acquire(names, region)?;
        let leaves = self.block(arm.body, region, depth)?;
        (!leaves).then_some(())?;
        self.close(arm.body.hir_id, base, Exit::Block);
        Some(())
    }

    /// A tuple with a return in it. The items before the return have their values, which
    /// the tuple never takes. Those after it are never evaluated.
    fn unfinished(&mut self, tuple: &Expr<'_>, parent: Scope) -> Option<()> {
        let ExprKind::Tup(items) = tuple.kind else {
            return None;
        };
        let region = scope(tuple.hir_id, ScopeData::Node);
        under(self.tree, region, parent)?;
        let (before, rest) = items.split_at(items.iter().position(stops)?);
        let (stop, after) = rest.split_first()?;
        for item in before {
            self.operand(item, (region, tuple.hir_id))?;
        }
        after
            .iter()
            .all(|item| self.unreached(item))
            .then_some(())?;
        self.stop(stop, region)
    }

    /// An owner that waits for the other items ends with the tuple.
    fn operand(&mut self, item: &Expr<'_>, (region, end): (Scope, HirId)) -> Option<()> {
        let ty = self.types.expr_ty_opt(item)?;
        owners::leaf(self.tcx, ty)?;
        let held = self.build(item, ty)?;
        let kept = Temporary {
            id: item.hir_id,
            region,
            end,
            user: None,
        };
        self.hold(kept, held)
    }

    fn unreached(&self, item: &Expr<'_>) -> bool {
        let owner = self.types.expr_ty_opt(item);
        owner
            .and_then(|ty| owners::leaf(self.tcx, ty))
            .is_some_and(|owner| self.single(item, &owner).is_some())
    }

    fn stop(&mut self, expr: &Expr<'_>, region: Scope) -> Option<()> {
        if !matches!(expr.kind, ExprKind::Ret(None)) {
            return self.unfinished(expr, region);
        }
        under(self.tree, scope(expr.hir_id, ScopeData::Node), region)?;
        self.close(expr.hir_id, 0, Exit::Return);
        Some(())
    }
}
