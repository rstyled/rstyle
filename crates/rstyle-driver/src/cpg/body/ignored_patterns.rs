//! An ignored pattern may name an upvar without accessing its value.
//! Check the actual source operation before consulting the closure environment.

use super::{Builder, Expr, ExprKind, HirId, Pat, PatKind, Res, UnOp, hir, ty};

fn wildcard(pat: &Pat<'_>) -> bool {
    matches!(pat.kind, PatKind::Wild)
}

/// Match only flat patterns that inspect neither a value nor a discriminant.
/// A multi-variant enum still reads its tag if one variant is uninhabited.
fn ignores_fields(pat: &Pat<'_>, input: ty::Ty<'_>) -> bool {
    match (pat.kind, input.kind()) {
        (PatKind::Tuple(fields, _), ty::Tuple(_)) => fields.iter().all(wildcard),
        (PatKind::TupleStruct(_, fields, _), ty::Adt(def, _)) => {
            def.variants().len() == 1
                && !def.is_variant_list_non_exhaustive()
                && fields.iter().all(wildcard)
        }
        (PatKind::Slice(left, middle, right), ty::Array(..)) => {
            left.iter().chain(right).all(wildcard) && middle.is_none_or(wildcard)
        }
        _ => false,
    }
}

impl<'tcx> Builder<'_, 'tcx> {
    /// Only the rest-only slice pattern skips the length test. Preserve
    /// overloaded dereferences, pointer computations and implicit adjustments.
    fn ignored_slice(&self, pat: &Pat<'_>, init: &'tcx Expr<'tcx>) -> Option<&'tcx Expr<'tcx>> {
        let PatKind::Slice([], Some(rest), []) = pat.kind else {
            return None;
        };
        let ExprKind::Unary(UnOp::Deref, base) = init.kind else {
            return None;
        };
        let ty::Ref(_, target, hir::Mutability::Not) = *self.typeck.expr_ty_opt(base)?.kind()
        else {
            return None;
        };
        (wildcard(rest)
            && matches!(target.kind(), ty::Slice(_))
            && self.typeck.type_dependent_def_id(init.hir_id).is_none())
        .then_some(base)
    }

    fn uncaptured_name(&self, name: &Expr<'_>) -> Option<HirId> {
        let ExprKind::Path(ref path) = name.kind else {
            return None;
        };
        let Res::Local(root) = self.typeck.qpath_res(path, name.hir_id) else {
            return None;
        };
        let owner = self.tcx.hir_enclosing_body_owner(name.hir_id);
        let hir::Node::Expr(expr) = self.tcx.hir_node_by_def_id(owner) else {
            return None;
        };
        let ExprKind::Closure(closure) = expr.kind else {
            return None;
        };
        if !matches!(closure.kind, hir::ClosureKind::Closure)
            || !self.typeck.expr_adjustments(name).is_empty()
            || !self.tcx.upvars_mentioned(owner)?.contains_key(&root)
        {
            return None;
        }
        self.tcx
            .closure_captures(owner)
            .iter()
            .all(|capture| capture.get_root_variable() != root)
            .then_some(name.hir_id)
    }

    pub(super) fn ignored_upvar(
        &self,
        local: &'tcx hir::LetStmt<'tcx>,
        init: &'tcx Expr<'tcx>,
    ) -> Option<HirId> {
        let pat = local.pat;
        if !matches!(
            pat.kind,
            PatKind::Tuple(..) | PatKind::TupleStruct(..) | PatKind::Slice(..)
        ) {
            return None;
        }
        if local.els.is_some()
            || self.lowering.is_some()
            || !self.typeck.expr_adjustments(init).is_empty()
            || self
                .typeck
                .pat_adjustments()
                .get(pat.hir_id)
                .is_some_and(|a| !a.is_empty())
        {
            return None;
        }
        let input = self.typeck.expr_ty_opt(init)?;
        if self.typeck.node_type_opt(pat.hir_id)? != input {
            return None;
        }
        let name = if ignores_fields(pat, input) {
            init
        } else {
            self.ignored_slice(pat, init)?
        };
        self.uncaptured_name(name)
    }
}
