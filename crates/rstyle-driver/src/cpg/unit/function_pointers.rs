//! Contract keys for two concrete pointer types. Inspect the function's own
//! binder before the type table interns its erased components.

use rustc_middle::ty::{self, Ty, TyCtxt};
use serde_json::Value;

const FREE: &str = "rust:const_ptr_fn_shared_unit_free";
const BOUND: &str = "rust:const_ptr_fn_shared_unit_bound";

pub(super) fn key<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> Option<&'static str> {
    let ty::RawPtr(function, mode) = *ty.kind() else {
        return None;
    };
    if mode.is_mut() || !matches!(function.kind(), ty::FnPtr(..)) {
        return None;
    }
    let binder = function.fn_sig(tcx);
    let signature = binder.skip_binder();
    let [parameter] = signature.inputs() else {
        return None;
    };
    let ty::Ref(region, referent, borrow) = *parameter.kind() else {
        return None;
    };
    if borrow.is_mut()
        || !referent.is_unit()
        || !signature.output().is_unit()
        || signature.safety().is_unsafe()
        || signature.c_variadic()
        || signature.splatted().is_some()
        || signature.abi() != rustc_abi::ExternAbi::Rust
    {
        return None;
    }
    match (binder.bound_vars().as_slice(), region.kind()) {
        ([], ty::ReStatic | ty::ReErased) => Some(FREE),
        (
            [ty::BoundVariableKind::Region(kind)],
            ty::ReBound(ty::BoundVarIndexKind::Bound(ty::INNERMOST), bound),
        ) if bound.var == ty::BoundVar::ZERO
            && bound.kind == *kind
            && matches!(
                kind,
                ty::BoundRegionKind::Anon | ty::BoundRegionKind::Named(_)
            ) =>
        {
            Some(BOUND)
        }
        _ => None,
    }
}

/// The same table ID can be encountered more than once. Disagreement
/// removes the class permanently, including when one encounter is unknown.
pub(super) fn retain(record: &mut Value, observed: Option<&str>) {
    let previous = record["key"].as_str();
    if matches!(previous, Some(FREE | BOUND))
        && observed != previous
        && let Some(fields) = record.as_object_mut()
    {
        fields.remove("key");
    }
}

#[cfg(test)]
mod tests {
    use super::{BOUND, FREE, retain};
    use serde_json::json;

    #[test]
    fn an_ambiguous_pointer_class_never_depends_on_visit_order() {
        for (first, other) in [(BOUND, FREE), (FREE, BOUND)] {
            let initial = json!({"kind":"pointer","target":"t","key":first});
            let mut record = initial.clone();
            retain(&mut record, Some(first));
            assert_eq!(record, initial);
            retain(&mut record, Some(other));
            retain(&mut record, Some(first));
            assert_eq!(record, json!({"kind":"pointer","target":"t"}));
        }
    }

    #[test]
    fn unknown_occurrences_withhold_only_the_optional_pointer_keys() {
        let unknown = json!({"kind":"pointer","target":"t"});
        let mut record = unknown.clone();
        retain(&mut record, Some(BOUND));
        assert_eq!(record, unknown);
        let mut named = json!({"kind":"pointer","target":"t","key":FREE});
        retain(&mut named, None);
        assert_eq!(named, unknown);
        let mut unrelated = json!({"kind":"integer","key":"sample:count"});
        retain(&mut unrelated, None);
        assert_eq!(unrelated["key"], "sample:count");
    }
}
