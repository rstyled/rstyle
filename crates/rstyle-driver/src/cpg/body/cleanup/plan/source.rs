//! What one part of the source says by itself: a name, a pattern, a literal, or a
//! place. Nothing here changes the plan.

use super::super::{Holder, Path, Step, kept, owners};
use super::Walk;
use rustc_abi::{FIRST_VARIANT, FieldIdx, VariantIdx};
use rustc_ast::LitKind;
use rustc_hir::def::{DefKind, Res};
use rustc_hir::def_id::DefId;
use rustc_hir::{
    BindingMode, BorrowKind, Expr, ExprKind, HirId, Mutability, Pat, PatKind, QPath,
    StructTailExpr, UnOp,
};
use rustc_middle::ty::{self, Ty, consts::ConstExt};

/// One name of a flat pattern. It takes the part at this step, or refers to it.
pub(super) struct Bound {
    pub step: Step,
    pub id: HirId,
    pub borrowed: bool,
}

/// One part of a literal: an expression, or a field that a struct update leaves out
/// and takes from its base.
pub(super) enum Part<'h> {
    Written(&'h Expr<'h>),
    Omitted(Holder),
}

impl<'tcx> Walk<'tcx> {
    /// A name that takes a whole value, whether or not it can change later.
    pub(super) fn name(&self, pat: &Pat<'_>) -> Option<HirId> {
        self.binding(pat, &[BindingMode::NONE, BindingMode::MUT])
    }

    /// A name that its pattern declares by itself, in one of these modes.
    fn binding(&self, pat: &Pat<'_>, modes: &[BindingMode]) -> Option<HirId> {
        let PatKind::Binding(mode, id, _, None) = pat.kind else {
            return None;
        };
        (modes.contains(&mode)
            && id == pat.hir_id
            && id.owner == self.tree.root_body?.owner
            && !pat.span.from_expansion()
            && self.types.pat_binding_modes().get(id) == Some(&mode))
        .then_some(id)
    }

    /// A name that gets one owner or kept value later, or a value that owns nothing.
    pub(super) fn empty(&self, pat: &Pat<'_>) -> Option<HirId> {
        let id = self.name(pat)?;
        let ty = self.types.node_type_opt(id)?;
        (owners::alone(self.tcx, ty) || owners::plain(self.tcx, ty)).then_some(id)
    }

    /// One name inside a pattern: for one owner, or with `ref` for a part that stays
    /// where it is. A `mut` there is outside this closed form.
    fn part(&self, step: Step, pat: &Pat<'_>, stays: bool) -> Option<Bound> {
        let reference = self.binding(pat, &[BindingMode::REF]).filter(|_| stays);
        let borrowed = reference.is_some();
        let id = reference.or_else(|| self.binding(pat, &[BindingMode::NONE]))?;
        let ty = self.types.node_type_opt(id)?;
        let known = if borrowed {
            kept::reference(self.tcx, ty)
        } else {
            owners::leaf(self.tcx, ty).is_some()
        };
        known.then_some(Bound { step, id, borrowed })
    }

    /// The variant that a path names directly, not through an alias. A struct or a
    /// union has one variant.
    fn record(&self, path: &QPath<'_>, id: HirId, whole: Ty<'tcx>) -> Option<VariantIdx> {
        let adt = whole.ty_adt_def()?;
        let Res::Def(kind, declared) = self.types.qpath_res(path, id) else {
            return None;
        };
        match kind {
            DefKind::Struct | DefKind::Union if declared == adt.did() => Some(FIRST_VARIANT),
            DefKind::Variant => {
                let mut variants = adt.variants().iter_enumerated();
                variants
                    .find(|(_, variant)| variant.def_id == declared)
                    .map(|(index, _)| index)
            }
            _ => None,
        }
    }

    /// The bindings of a flat pattern in written order, each with its part. Only a
    /// value that stays in its variable or parameter may keep a part, which a
    /// wildcard leaves out or `ref` refers to. A rest, a nested pattern and a field
    /// shorthand are outside this closed form.
    pub(super) fn pattern(
        &self,
        pat: &Pat<'_>,
        whole: Ty<'tcx>,
        stays: bool,
    ) -> Option<Vec<Bound>> {
        if stays && matches!(pat.kind, PatKind::Wild) {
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
            .filter(|(_, item)| !(stays && matches!(item.kind, PatKind::Wild)))
            .map(|(field, item)| self.part(Step::Field(field), item, stays))
            .collect()
    }

    /// The variable that a struct update names as its base, if there is an update.
    fn base(&self, tail: StructTailExpr<'_>, whole: Ty<'tcx>) -> Option<Option<HirId>> {
        match tail {
            StructTailExpr::None => Some(None),
            StructTailExpr::Base(base) if self.types.expr_ty_opt(base)? == whole => {
                self.named(base).map(Some)
            }
            _ => None,
        }
    }

    /// The parts of a literal in evaluation order, each with its position. The fields
    /// that a struct update leaves out come last, in declaration order.
    pub(super) fn literal<'h>(
        &self,
        init: &Expr<'h>,
        whole: Ty<'tcx>,
    ) -> Option<Vec<(Step, Part<'h>)>> {
        let plain = self.types.expr_adjustments(init).is_empty();
        (plain && self.types.expr_ty_opt(init)? == whole).then_some(())?;
        let numbered = |items: &'h [Expr<'h>]| items.iter().enumerate().collect::<Vec<_>>();
        let (variant, items, base) = match init.kind {
            ExprKind::Tup(items) | ExprKind::Array(items) => (FIRST_VARIANT, numbered(items), None),
            ExprKind::Call(callee, items) => {
                let named = self.constructor(callee)?;
                let mut variants = whole.ty_adt_def()?.variants().iter_enumerated();
                let found = variants.find(|(_, variant)| variant.ctor_def_id() == Some(named))?;
                (found.0, numbered(items), None)
            }
            ExprKind::Struct(path, items, tail) => {
                let variant = self.record(path, init.hir_id, whole)?;
                let items = items
                    .iter()
                    .map(|item| {
                        let field = self.types.opt_field_index(item.hir_id)?;
                        Some((field.as_usize(), item.expr))
                    })
                    .collect::<Option<_>>()?;
                (variant, items, self.base(tail, whole)?)
            }
            _ => return None,
        };
        let parts = owners::members(self.tcx, whole, Some(variant))?;
        let written = items
            .iter()
            .map(|&(index, item)| Some((parts.get(index)?.0, Part::Written(item))));
        let left = parts.iter().enumerate();
        let omitted = left
            .filter(|(index, _)| items.iter().all(|(at, _)| at != index))
            .map(|(_, &(step, ty))| Some((step, self.omitted(base?, step, ty)?)));
        written.chain(omitted).collect()
    }

    /// A field that leaves the base of a struct update as one value.
    fn omitted<'h>(&self, root: HirId, step: Step, ty: Ty<'tcx>) -> Option<Part<'h>> {
        let path = vec![step];
        owners::alone(self.tcx, ty).then_some(Part::Omitted(Holder { root, path }))
    }

    /// The constructor that a callee names directly.
    pub(super) fn constructor(&self, callee: &Expr<'_>) -> Option<DefId> {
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
    pub(super) fn single(&self, init: &Expr<'_>, owner: &owners::Leaf<'tcx>) -> Option<()> {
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

    /// A literal, used as it is.
    pub(super) fn written(&self, init: &Expr<'_>) -> Option<()> {
        let plain = self.types.expr_adjustments(init).is_empty();
        (plain && matches!(init.kind, ExprKind::Lit(_))).then_some(())
    }

    /// The argument of a call that names the language's own `ManuallyDrop::new`.
    pub(super) fn wrapped<'h>(&self, init: &'h Expr<'h>, inner: Ty<'tcx>) -> Option<&'h Expr<'h>> {
        let ExprKind::Call(callee, [arg]) = init.kind else {
            return None;
        };
        let ExprKind::Path(ref path) = callee.kind else {
            return None;
        };
        let Res::Def(DefKind::AssocFn, function) = self.types.qpath_res(path, callee.hir_id) else {
            return None;
        };
        let plain = [init, callee, arg]
            .iter()
            .all(|expr| self.types.expr_adjustments(expr).is_empty());
        let same = self.types.expr_ty_opt(arg)? == inner;
        (plain && same && kept::wraps(self.tcx, function)).then_some(arg)
    }

    /// The local that a path names directly.
    pub(super) fn named(&self, expr: &Expr<'_>) -> Option<HirId> {
        let ExprKind::Path(ref name) = expr.kind else {
            return None;
        };
        let Res::Local(root) = self.types.qpath_res(name, expr.hir_id) else {
            return None;
        };
        self.types.expr_adjustments(expr).is_empty().then_some(root)
    }

    /// The binding that a shared reference leads to as a whole.
    pub(super) fn borrowed(&self, init: &Expr<'_>) -> Option<HirId> {
        let ExprKind::AddrOf(BorrowKind::Ref, Mutability::Not, whole) = init.kind else {
            return None;
        };
        let plain = self.types.expr_adjustments(init).is_empty();
        plain.then(|| self.named(whole))?
    }

    /// A binding of one owner or kept value, or a field of a binding that holds several.
    pub(super) fn holder(&self, expr: &Expr<'_>) -> Option<Holder> {
        let (base, path) = match expr.kind {
            ExprKind::Field(base, _) => {
                let field = self.types.opt_field_index(expr.hir_id)?;
                (base, vec![Step::Field(field)])
            }
            _ => (expr, Path::new()),
        };
        let root = self.named(base)?;
        let plain = self.types.expr_adjustments(expr).is_empty();
        (plain && owners::alone(self.tcx, self.types.expr_ty_opt(expr)?))
            .then_some(Holder { root, path })
    }

    /// The expression that a place expression starts from, and the step from its
    /// value. A reference leads to its value without one.
    pub(super) fn above<'h>(&self, expr: &'h Expr<'h>) -> Option<(&'h Expr<'h>, Option<Step>)> {
        self.types.expr_adjustments(expr).is_empty().then_some(())?;
        match expr.kind {
            ExprKind::Field(base, _) => {
                let field = self.types.opt_field_index(expr.hir_id)?;
                Some((base, Some(Step::Field(field))))
            }
            ExprKind::Index(base, at, _) => Some((base, Some(self.element(base, at)?))),
            ExprKind::Unary(UnOp::Deref, base) => {
                let reference = matches!(self.types.expr_ty_opt(base)?.kind(), ty::Ref(..));
                reference.then_some((base, None))
            }
            _ => None,
        }
    }

    /// A written index that is in range, so its check always passes.
    fn element(&self, base: &Expr<'_>, at: &Expr<'_>) -> Option<Step> {
        let ty::Array(_, length) = *self.types.expr_ty_opt(base)?.kind() else {
            return None;
        };
        let ExprKind::Lit(literal) = at.kind else {
            return None;
        };
        let LitKind::Int(value, _) = literal.node else {
            return None;
        };
        let index = u64::try_from(value.get()).ok()?;
        (self.types.expr_adjustments(at).is_empty()
            && self.types.expr_ty_opt(at)?.is_usize()
            && index < length.try_to_target_usize(self.tcx)?)
        .then_some(Step::Element(index))
    }

    /// The name that a pattern copies out of one owner, if it has one.
    pub(super) fn copied(&self, pat: &Pat<'_>, whole: Ty<'tcx>) -> Option<Vec<HirId>> {
        let direct = self.types.node_type_opt(pat.hir_id)? == whole;
        (direct && !pat.span.from_expansion()).then_some(())?;
        let (path, item) = match pat.kind {
            PatKind::Wild => return Some(Vec::new()),
            PatKind::TupleStruct(ref path, [item], rest) if rest.as_opt_usize().is_none() => {
                (path, item)
            }
            _ => return None,
        };
        let Res::Def(DefKind::Ctor(..), named) = self.types.qpath_res(path, pat.hir_id) else {
            return None;
        };
        let PatKind::Binding(BindingMode::NONE, ..) = item.kind else {
            return None;
        };
        (named == owners::leaf(self.tcx, whole)?.constructor).then_some(vec![self.name(item)?])
    }
}
