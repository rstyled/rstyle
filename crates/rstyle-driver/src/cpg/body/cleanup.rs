//! Direct, synchronous cleanup on completion of a fully recognized source body.
//! Each owner must have the same closed local record type. The compiler resolves
//! its one user destructor, and its only field needs no further drop glue.
//! A flat pattern may split a tuple or record of such owners into bindings.
//! An assignment may move an owner into a binding, or into a field of a record
//! binding. It first releases the value that is still there.

mod emit;
mod evidence;
mod plan;

use super::Builder;
use rustc_abi::FieldIdx;
use rustc_hir::def::DefKind;
use rustc_hir::def_id::DefId;
use rustc_hir::{self as hir, HirId, PatKind};
use rustc_middle::ty::{self, Ty, TyCtxt};
use serde_json::Value;
use std::collections::HashSet;

struct Method<'tcx> {
    owner: Ty<'tcx>,
    field: Ty<'tcx>,
    constructor: DefId,
    target: DefId,
    receiver: Ty<'tcx>,
    callable: Ty<'tcx>,
}

/// A binding that holds one owner, or one field of a binding that holds several.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Holder {
    binding: HirId,
    field: Option<FieldIdx>,
}

impl Holder {
    fn whole(binding: HirId) -> Self {
        Self {
            binding,
            field: None,
        }
    }

    fn part(binding: HirId, field: FieldIdx) -> Self {
        Self {
            binding,
            field: Some(field),
        }
    }
}

/// What releases a value: the end of a block, a bare return, or an assignment
/// to the place that still holds it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Exit {
    Block,
    Return,
    Assignment,
}

/// The value came from a parameter or the actual constructor, directly, as one
/// part of a larger value, or through assignments. Its owner is only moved
/// before this implicit cleanup.
struct Release {
    holder: Holder,
    site: HirId,
    exit: Exit,
}

fn method<'tcx>(tcx: TyCtxt<'tcx>, owner: Ty<'tcx>) -> Option<Method<'tcx>> {
    let ty::Adt(adt, args) = *owner.kind() else {
        return None;
    };
    if !adt.did().is_local() || !adt.is_struct() || !args.is_empty() {
        return None;
    }
    let variant = adt.non_enum_variant();
    let [member] = variant.fields.raw.as_slice() else {
        return None;
    };
    let field = member.ty(tcx, args).skip_norm_wip();
    if !field.is_integral() || adt.async_destructor(tcx).is_some() {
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
        owner,
        field,
        constructor: variant.ctor_def_id()?,
        target,
        receiver,
        callable: tcx.type_of(target).instantiate_identity().skip_norm_wip(),
    })
}

/// The number of parts, if every part is an owner and the whole has no
/// destructor. Once each part is moved out, the whole has nothing to release.
fn parts<'tcx>(tcx: TyCtxt<'tcx>, whole: Ty<'tcx>, owner: Ty<'tcx>) -> Option<usize> {
    match *whole.kind() {
        ty::Tuple(items) => {
            (!items.is_empty() && items.iter().all(|item| item == owner)).then_some(items.len())
        }
        ty::Adt(adt, args) if adt.did().is_local() && adt.is_struct() && args.is_empty() => {
            if adt.destructor(tcx).is_some() || adt.async_destructor(tcx).is_some() {
                return None;
            }
            let fields = &adt.non_enum_variant().fields.raw;
            let owned = fields
                .iter()
                .all(|field| field.ty(tcx, args).skip_norm_wip() == owner);
            (!fields.is_empty() && owned).then_some(fields.len())
        }
        _ => None,
    }
}

impl<'tcx> Builder<'_, 'tcx> {
    /// Each destructured parameter also has one unnamed symbol for its whole value.
    fn split_parameters(&self, body: &hir::Body<'tcx>) -> HashSet<String> {
        let params = body.params.iter().enumerate();
        params
            .filter(|(_, param)| !matches!(param.pat.kind, PatKind::Binding(..)))
            .map(|(position, _)| format!("s{}.param{position}", self.prefix))
            .collect()
    }

    /// Every binding is one owner, or a tuple or record of such owners. A type
    /// of the second kind has no destructor, so the owner is the same whichever
    /// binding is looked at first.
    fn direct_owners(&self, body: &hir::Body<'tcx>) -> Option<Method<'tcx>> {
        if self.bound.iter().any(|id| id.owner.def_id != self.owner) {
            return None;
        }
        let types = self
            .bound
            .iter()
            .map(|&id| Some((self.symbol_id(id), self.typeck.node_type_opt(id)?)))
            .collect::<Option<Vec<_>>>()?;
        let method = types.iter().find_map(|&(_, ty)| method(self.tcx, ty))?;
        let mut owners = HashSet::new();
        let mut others = self.split_parameters(body);
        for (symbol, ty) in types {
            if ty == method.owner {
                owners.insert(symbol);
            } else {
                parts(self.tcx, ty, method.owner)?;
                others.insert(symbol);
            }
        }
        let known = self.symbols.iter().all(|s| {
            let Some(id) = s["id"].as_str() else {
                return false;
            };
            let released = s["type"]
                .as_str()
                .is_some_and(|t| self.unit.has_workspace_destructor(t));
            others.contains(id) || owners.contains(id) && released
        });
        (known && owners.len() + others.len() == self.symbols.len()).then_some(method)
    }

    fn cleanup_source(&self, root: HirId) -> bool {
        let id = self.owner.to_def_id();
        self.node_observations
            .get(&self.id(root))
            .and_then(|v| v.get("drop_scopes"))
            .is_some()
            && self.tcx.def_kind(id) == DefKind::Fn
            && self.tcx.generics_of(id).count() == 0
            && !self.tcx.is_const_fn(id)
            && !self.tcx.asyncness(id).is_async()
            && ordinary(self.tcx, id)
            && self.nodes.iter().all(written)
    }

    /// Keep the source tree intact if any binding, transfer or write is unsupported.
    pub(in crate::cpg) fn add_scope_calls(
        &mut self,
        body: &hir::Body<'tcx>,
        (places, nested): (&[Value], &[Value]),
    ) {
        if nested.is_empty()
            && self.cleanup_source(body.value.hir_id)
            && let Some(method) = self.direct_owners(body)
            && let Some(releases) = plan::releases(self, body, &method, places)
        {
            emit::append(self, method, releases);
        }
    }
}

fn ordinary(tcx: TyCtxt<'_>, id: DefId) -> bool {
    let sig = tcx.fn_sig(id).instantiate_identity().skip_binder();
    sig.output().is_unit()
        && sig.abi() == rustc_abi::ExternAbi::Rust
        && !sig.safety().is_unsafe()
        && !sig.c_variadic()
        && !tcx.def_span(id).from_expansion()
}

fn written(node: &Value) -> bool {
    node["provenance"]["origin"] == "source"
        && node.get("synthetic").is_none()
        && node.get("span").is_some()
        && node["children"].is_array()
}
