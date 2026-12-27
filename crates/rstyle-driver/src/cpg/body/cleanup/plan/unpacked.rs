//! Assignments inside a statement, and those that take a tuple apart. The compiler
//! turns `(a, b) = (x, y)` into a block: a `let` gives each part a name, and then each
//! name is assigned to its target. An unnamed value in the tuple ends with that `let`,
//! before any target is written. One that the `let` extends ends with the block. An
//! assignment to a single place has no region of its own, so its unnamed values stay
//! until the statement around it ends.
//! Every target is a variable. Only the first one may hold an owner, so nothing that
//! this plan releases can see in which order the targets are written.

use super::super::super::destructuring_assignment;
use super::super::{Held, Step, join, owners};
use super::values::Regions;
use super::{Event, WRITTEN, Walk, scope, under};
use rustc_abi::FieldIdx;
use rustc_hir::{Block, BlockCheckMode, Expr, ExprKind, HirId, LetStmt, PatKind, Stmt, StmtKind};
use rustc_middle::middle::region::{FirstStatementIndex, Scope, ScopeData};

/// The block of a destructuring assignment. The names and the targets have the order of
/// the values.
struct Unpacked<'h> {
    block: &'h Block<'h>,
    /// The `let`, and the statement that it is.
    local: (&'h LetStmt<'h>, HirId),
    tuple: &'h Expr<'h>,
    values: &'h [Expr<'h>],
    names: Vec<HirId>,
    targets: Vec<&'h Expr<'h>>,
}

/// Whether an expression is the block that the compiler makes of such an assignment.
pub(super) fn unpacks(expr: &Expr<'_>) -> bool {
    matches!(expr.kind, ExprKind::Block(block, None) if destructuring_assignment(block))
}

/// The target and the value of a statement that is one assignment.
fn write<'h>(stmt: &Stmt<'h>) -> Option<(&'h Expr<'h>, &'h Expr<'h>)> {
    let (StmtKind::Semi(expr) | StmtKind::Expr(expr)) = stmt.kind else {
        return None;
    };
    match expr.kind {
        ExprKind::Assign(target, value, _) => Some((target, value)),
        _ => None,
    }
}

impl<'tcx> Walk<'tcx> {
    /// One item of a tuple. An assignment there has the value `()`.
    pub(super) fn item(&mut self, item: &Expr<'_>, regions: Regions) -> Option<()> {
        if unpacks(item) {
            return self.unpack_into(item, regions.depth);
        }
        match item.kind {
            ExprKind::Assign(target, value, _) => self.set((target, value), item.hir_id, regions),
            _ => self.plain(item, regions),
        }
    }

    /// An assignment to a single place.
    fn set(
        &mut self,
        (target, value): (&Expr<'_>, &Expr<'_>),
        site: HirId,
        regions: Regions,
    ) -> Option<()> {
        let held = self.valued(value, regions)?;
        self.put(target, held, site)
    }

    /// What an assigned value holds: one owner that is built there, or nothing.
    fn valued(&mut self, value: &Expr<'_>, regions: Regions) -> Option<Held> {
        let ty = self.types.expr_ty_opt(value)?;
        if owners::leaf(self.tcx, ty).is_some() {
            return self.build(value, ty);
        }
        self.plain(value, regions).map(|()| Held::new())
    }

    /// Write a variable. If it gets an owner, it first releases the one it still has.
    fn put(&mut self, target: &Expr<'_>, mut held: Held, site: HirId) -> Option<()> {
        self.named(target)?;
        let ty = self.types.expr_ty_opt(target)?;
        let Some((path, value)) = held.pop_first() else {
            owners::plain(self.tcx, ty).then_some(())?;
            self.targets.push((target.hir_id, WRITTEN));
            return Some(());
        };
        // A transfer here moves exactly one whole owner, never part of a group.
        (path.is_empty() && held.is_empty()).then_some(())?;
        owners::leaf(self.tcx, ty)?;
        let holder = self.target(target, site)?;
        self.fill(holder, value)
    }

    /// Evaluate the tuple, end the `let`, write the targets, and end the block.
    pub(super) fn unpack_into(&mut self, expr: &Expr<'_>, depth: usize) -> Option<()> {
        (depth < 32).then_some(())?;
        let parts = self.unpacked(expr)?;
        let rest = self.rest(expr, &parts)?;
        let (local, statement) = parts.local;
        let inner = scope(statement, ScopeData::Node);
        let regions = Regions {
            inner: (inner, local.hir_id),
            rest: Some((rest, expr.hir_id)),
            depth: depth + 1,
        };
        let held = self.tuple(&parts, regions)?;
        self.end(inner, parts.tuple.hir_id);
        self.finish(parts, held, (rest, expr.hir_id))
    }

    /// Write the targets from left to right and end the block. Only the first target gets
    /// what the tuple holds.
    fn finish(
        &mut self,
        parts: Unpacked<'_>,
        mut held: Held,
        (rest, end): (Scope, HirId),
    ) -> Option<()> {
        for target in parts.targets {
            self.put(target, std::mem::take(&mut held), end)?;
        }
        self.end(rest, end);
        self.parts.extend(parts.names);
        Some(())
    }

    /// The values from left to right, then their tuple. Only its first item can hold
    /// anything.
    fn tuple(&mut self, parts: &Unpacked<'_>, regions: Regions) -> Option<Held> {
        let (first, others) = parts.values.split_first()?;
        let held = self.valued(first, regions)?;
        for value in others {
            self.plain(value, regions)?;
        }
        let step = Step::Field(FieldIdx::ZERO);
        let whole = held.iter();
        let whole: Held = whole
            .map(|(path, value)| (join(&[step], path), value.clone()))
            .collect();
        if !whole.is_empty() {
            self.events.push(Event::Group(parts.tuple.span, whole));
        }
        Some(held)
    }

    /// The block in its parts. A nested target, a wildcard, a rest and a value that is
    /// no tuple literal are outside this closed form.
    fn unpacked<'h>(&self, expr: &Expr<'h>) -> Option<Unpacked<'h>> {
        let ExprKind::Block(block, None) = expr.kind else {
            return None;
        };
        let (first, writes) = block.stmts.split_first()?;
        let StmtKind::Let(local) = first.kind else {
            return None;
        };
        let tuple = local.init?;
        let (PatKind::Tuple(names, rest), ExprKind::Tup(values)) = (local.pat.kind, tuple.kind)
        else {
            return None;
        };
        let direct = matches!(block.rules, BlockCheckMode::DefaultBlock)
            && block.expr.is_none()
            && local.ty.is_none()
            && local.els.is_none()
            && local.super_.is_none()
            && rest.as_opt_usize().is_none();
        let same = self.types.expr_adjustments(tuple).is_empty()
            && self.types.expr_ty_opt(tuple)? == self.types.node_type_opt(local.pat.hir_id)?;
        let complete = names.len() == values.len() && names.len() == writes.len();
        (direct && same && complete).then_some(())?;
        let names = names.iter().map(|name| self.name(name));
        let names = names.collect::<Option<Vec<_>>>()?;
        let targets = writes.iter().zip(&names).map(|(stmt, name)| {
            let (target, value) = write(stmt)?;
            (self.named(value)? == *name).then_some(target)
        });
        Some(Unpacked {
            block,
            local: (local, first.hir_id),
            tuple,
            values,
            targets: targets.collect::<Option<_>>()?,
            names,
        })
    }

    /// The region after the `let`. Each name lives as long as it, and each statement of
    /// the block has a region of its own in it.
    fn rest(&self, expr: &Expr<'_>, parts: &Unpacked<'_>) -> Option<Scope> {
        let id = parts.block.hir_id;
        let block = scope(id, ScopeData::Node);
        let first = FirstStatementIndex::from_usize(0);
        let rest = scope(id, ScopeData::Remainder(first));
        under(self.tree, block, scope(expr.hir_id, ScopeData::Node))?;
        under(self.tree, rest, block)?;
        for stmt in parts.block.stmts {
            let end = scope(stmt.hir_id, ScopeData::Destruction);
            under(self.tree, scope(stmt.hir_id, ScopeData::Node), end)?;
            under(self.tree, end, rest)?;
        }
        let lives = |name: &HirId| self.tree.var_scope(name.local_id) == Some(rest);
        parts.names.iter().all(lives).then_some(rest)
    }
}
