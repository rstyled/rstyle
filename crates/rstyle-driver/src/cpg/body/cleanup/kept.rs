//! Values that a scope never releases, and variables that hold nothing to release.
//! The language drops neither the content of its own `ManuallyDrop` nor a field of a
//! union. The planner follows such a value from its constructor through every place,
//! and a planned body calls nothing but `ManuallyDrop::new` and destructors. So a plan
//! says that its scope makes no release of such a place. It does not say what becomes
//! of the value: a destructor of a type above any place that held it can release it,
//! or exchange it for another one.

use super::owners;
use rustc_hir::def_id::DefId;
use rustc_middle::ty::{self, Ty, TyCtxt};
use rustc_span::sym;

/// The owner inside a `ManuallyDrop`, whatever alias names the type.
pub(super) fn content<'tcx>(tcx: TyCtxt<'tcx>, whole: Ty<'tcx>) -> Option<Ty<'tcx>> {
    let ty::Adt(adt, args) = *whole.kind() else {
        return None;
    };
    let [arg] = args.as_slice() else {
        return None;
    };
    let inner = arg.as_type()?;
    (adt.is_manually_drop() && owners::supported(tcx, inner)).then_some(inner)
}

/// Whether a function is the language's own `ManuallyDrop::new`. A function of a
/// trait for the same type can have the same name and do anything.
pub(super) fn wraps(tcx: TyCtxt<'_>, function: DefId) -> bool {
    let kept = |id| {
        let whole = tcx.type_of(id).instantiate_identity().skip_norm_wip();
        whole.ty_adt_def().is_some_and(ty::AdtDef::is_manually_drop)
    };
    tcx.item_name(function) == sym::new && tcx.inherent_impl_of_assoc(function).is_some_and(kept)
}

/// A local union whose only field is a number or a kept value. If it has a
/// destructor of its own, that is a direct local method.
pub(super) fn union<'tcx>(tcx: TyCtxt<'tcx>, whole: Ty<'tcx>) -> bool {
    let members = owners::members(tcx, whole, None).unwrap_or_default();
    let [(_, only)] = members[..] else {
        return false;
    };
    whole.is_union()
        && (only.is_integral() || content(tcx, only).is_some())
        && (!owners::dropped(tcx, whole) || owners::method(tcx, whole).is_some())
}

/// A number, a `bool` or a `char`.
pub(super) fn scalar(ty: Ty<'_>) -> bool {
    ty.is_integral() || ty.is_bool() || ty.is_char()
}

/// A shared reference to a value that the planner follows.
pub(super) fn reference<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    matches!(*ty.kind(), ty::Ref(_, inner, mode) if mode.is_not() && owners::carried(tcx, inner))
}
