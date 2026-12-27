//! The parts of a closed value that have a destructor of their own.
//! A value may be a tuple, an array of known length, or a local struct or enum,
//! to any depth. Anything else in it, even a number, leaves it unsupported.

use super::{Held, Path, Step, Value, join, kept};
use rustc_abi::{FIRST_VARIANT, FieldIdx, VariantIdx};
use rustc_hir::HirId;
use rustc_hir::def_id::DefId;
use rustc_middle::ty::{self, Ty, TyCtxt, consts::ConstExt};
use rustc_span::Span;

/// A larger value is left out, so that no type makes a plan expensive.
const LIMIT: usize = 64;

/// The one user destructor of a type.
pub(super) struct Method<'tcx> {
    pub target: DefId,
    pub receiver: Ty<'tcx>,
    pub callable: Ty<'tcx>,
}

/// An owner that a call of its own constructor builds from one integer. Nothing
/// is left to drop after its destructor.
pub(super) struct Leaf<'tcx> {
    pub field: Ty<'tcx>,
    pub constructor: DefId,
}

fn local<'tcx>(ty: Ty<'tcx>) -> Option<ty::AdtDef<'tcx>> {
    let ty::Adt(adt, args) = *ty.kind() else {
        return None;
    };
    (adt.did().is_local() && args.is_empty()).then_some(adt)
}

/// What a whole value holds besides its parts: something to release by its own
/// destructor, or, as a union without one, something that no scope releases.
pub(super) fn itself<'tcx>(tcx: TyCtxt<'tcx>, whole: Ty<'tcx>, span: Span) -> Option<Value> {
    if dropped(tcx, whole) {
        return Some(Value::Built(span));
    }
    whole.is_union().then_some(Value::Kept(span))
}

/// Whether the type itself has a destructor, supported or not.
pub(super) fn dropped<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    ty.ty_adt_def()
        .is_some_and(|adt| adt.has_dtor(tcx) || adt.async_destructor(tcx).is_some())
}

pub(super) fn method<'tcx>(tcx: TyCtxt<'tcx>, owner: Ty<'tcx>) -> Option<Method<'tcx>> {
    let adt = local(owner)?;
    if adt.async_destructor(tcx).is_some() {
        return None;
    }
    let target = adt.destructor(tcx)?.did;
    let implemented = tcx.opt_associated_item(target)?.trait_item_def_id()?;
    if tcx.parent(implemented) != tcx.lang_items().drop_trait()?
        || !target.is_local()
        || tcx.generics_of(target).count() != 0
    {
        return None;
    }
    let signature = tcx.fn_sig(target).instantiate_identity().skip_binder();
    let &[receiver] = signature.inputs() else {
        return None;
    };
    let ty::Ref(_, inner, mode) = *receiver.kind() else {
        return None;
    };
    if !mode.is_mut() || inner != owner || !signature.output().is_unit() {
        return None;
    }
    Some(Method {
        target,
        receiver,
        callable: tcx.type_of(target).instantiate_identity().skip_norm_wip(),
    })
}

pub(super) fn leaf<'tcx>(tcx: TyCtxt<'tcx>, owner: Ty<'tcx>) -> Option<Leaf<'tcx>> {
    let adt = local(owner).filter(|adt| adt.is_struct())?;
    let variant = adt.non_enum_variant();
    let [member] = variant.fields.raw.as_slice() else {
        return None;
    };
    let args = tcx.mk_args(&[]);
    let field = member.ty(tcx, args).skip_norm_wip();
    if !field.is_integral() || method(tcx, owner).is_none() {
        return None;
    }
    Some(Leaf {
        field,
        constructor: variant.ctor_def_id()?,
    })
}

/// The direct parts of a value in declaration order. Those of an enum depend on
/// its variant. A packed value may lose its parts to other places, but none can be
/// released inside it, see `along`.
pub(super) fn members<'tcx>(
    tcx: TyCtxt<'tcx>,
    whole: Ty<'tcx>,
    variant: Option<VariantIdx>,
) -> Option<Vec<(Step, Ty<'tcx>)>> {
    match *whole.kind() {
        ty::Tuple(items) => Some(
            items
                .iter()
                .enumerate()
                .map(|(index, item)| (Step::Field(FieldIdx::from_usize(index)), item))
                .collect(),
        ),
        ty::Array(item, length) => {
            let length = length.try_to_target_usize(tcx)?;
            (length <= LIMIT as u64)
                .then(|| (0..length).map(|i| (Step::Element(i), item)).collect())
        }
        _ => {
            let adt = local(whole)?;
            let index = if adt.is_enum() {
                variant?
            } else {
                FIRST_VARIANT
            };
            let args = tcx.mk_args(&[]);
            let fields = adt.variant(index).fields.iter_enumerated();
            Some(
                fields
                    .map(|(field, member)| {
                        let step = if adt.is_enum() {
                            Step::Variant(index, field)
                        } else {
                            Step::Field(field)
                        };
                        (step, member.ty(tcx, args).skip_norm_wip())
                    })
                    .collect(),
            )
        }
    }
}

/// The types of all direct parts, whatever the variant. A union has none that a
/// scope could release.
fn contained<'tcx>(tcx: TyCtxt<'tcx>, whole: Ty<'tcx>) -> Option<Vec<Ty<'tcx>>> {
    let groups = match local(whole).filter(|adt| adt.is_enum()) {
        Some(adt) => adt
            .variants()
            .indices()
            .map(|index| members(tcx, whole, Some(index)))
            .collect::<Option<Vec<_>>>()?,
        None => vec![members(tcx, whole, None)?],
    };
    let types: Vec<_> = groups.into_iter().flatten().map(|(_, ty)| ty).collect();
    (!types.is_empty() && !whole.is_union()).then_some(types)
}

/// Every part leads to an owner, and every destructor on the way is a direct
/// local method. A type cannot contain itself here, because nothing in this form
/// is a pointer.
/// A destructor may write to its whole value, so it can leave another variant in
/// any enum there, and the drop glue reads that one afterwards. No enum may have a
/// destructor of its own or lie below a type that has one. An enum above such a
/// type, or beside it, is out of its reach.
pub(super) fn supported<'tcx>(tcx: TyCtxt<'tcx>, whole: Ty<'tcx>) -> bool {
    closed(tcx, whole, false)
}

/// The same for a variable, which may also have parts that no scope releases. A
/// parameter may not: its caller made the value, and nothing here shows how.
pub(super) fn carried<'tcx>(tcx: TyCtxt<'tcx>, whole: Ty<'tcx>) -> bool {
    closed(tcx, whole, true)
}

/// A value that has no other place inside it: one owner, or a kept value.
pub(super) fn alone<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    leaf(tcx, ty).is_some() || kept::content(tcx, ty).is_some()
}

fn closed<'tcx>(tcx: TyCtxt<'tcx>, whole: Ty<'tcx>, keeps: bool) -> bool {
    let mut open = vec![(whole, false)];
    let mut owners = 0;
    while let Some((ty, above)) = open.pop() {
        let kept = keeps && (kept::content(tcx, ty).is_some() || kept::union(tcx, ty));
        if kept || leaf(tcx, ty).is_some() {
            owners += 1;
            if owners > LIMIT {
                return false;
            }
            continue;
        }
        let own = dropped(tcx, ty);
        if own && method(tcx, ty).is_none() {
            return false;
        }
        let written = above || own;
        if written && ty.ty_adt_def().is_some_and(|adt| adt.is_enum()) {
            return false;
        }
        let Some(parts) = contained(tcx, ty) else {
            return false;
        };
        open.extend(parts.into_iter().map(|part| (part, written)));
    }
    true
}

/// A value that owns nothing: integers, references to supported values, and tuples
/// and references of such values. Nothing in it is ever released.
pub(super) fn plain<'tcx>(tcx: TyCtxt<'tcx>, whole: Ty<'tcx>) -> bool {
    let mut open = vec![whole];
    while let Some(ty) = open.pop() {
        match *ty.kind() {
            ty::Ref(_, inner, _) if supported(tcx, inner) => {}
            ty::Ref(_, inner, _) => open.push(inner),
            ty::Tuple(items) => open.extend(items),
            _ if ty.is_integral() => {}
            _ => return false,
        }
    }
    true
}

/// What a parameter holds when the function starts. The variant of an enum is
/// unknown there.
pub(super) fn given<'tcx>(tcx: TyCtxt<'tcx>, whole: Ty<'tcx>, root: HirId) -> Option<Held> {
    supported(tcx, whole).then_some(())?;
    let mut found = Held::new();
    let mut open = vec![(Path::new(), whole)];
    while let Some((path, ty)) = open.pop() {
        if leaf(tcx, ty).is_none() {
            for (step, part) in members(tcx, ty, None)? {
                open.push((join(&path, &[step]), part));
            }
        }
        if dropped(tcx, ty) {
            found.insert(path.clone(), Value::Given(root, path));
        }
    }
    Some(found)
}

/// The type of each place on the way from a value to one of its parts. Every
/// release needs this way. No part of a packed value has one, however deep it is.
/// The compiler drops a copy of a part that is not aligned there, and such a
/// release has no place in the source. This check is wider than that: it does not
/// ask for the alignment, so it also refuses a part that is dropped in place.
pub(super) fn along<'tcx>(
    tcx: TyCtxt<'tcx>,
    whole: Ty<'tcx>,
    path: &[Step],
) -> Option<Vec<Ty<'tcx>>> {
    let mut types = vec![whole];
    let mut current = whole;
    for step in path {
        let packed = current.ty_adt_def().is_some_and(|adt| adt.repr().packed());
        (!packed).then_some(())?;
        let parts = members(tcx, current, step.variant())?;
        current = parts.into_iter().find(|(at, _)| at == step)?.1;
        types.push(current);
    }
    Some(types)
}
