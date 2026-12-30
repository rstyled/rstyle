//! Direct, synchronous cleanup on completion of a fully recognized source body.
//! Each binding or parameter holds owners of closed local types, alone or as the
//! parts of a tuple, array, struct or enum. The compiler resolves the one user
//! destructor of each owner. A whole value releases itself first and then its
//! parts, in the order of the compiler's own drop glue.
//! A flat pattern may split a tuple or record of owners into bindings. What it
//! leaves in a variable or parameter, or only refers to there, is released with it.
//! A struct update moves the fields that it leaves out from its base, and the base
//! keeps the others.
//! An assignment may move an owner into a binding, or into a field of a record
//! binding. It first releases the value that is still there.
//! A binding may also hold a union or a `ManuallyDrop`, which no scope releases, or
//! a literal or a reference, see `kept`. They get no call. Their body still needs a
//! complete plan, which shows that nothing in it releases them in another way.
//! A value without a name is released at the end of its statement, or later if a
//! `let` extends its life. The function gets a symbol for each of them.
//! A destructuring assignment may move one owner into its first target and write
//! variables that own nothing after it. What its value leaves without a name is released
//! before the targets are written, or after them if the assignment extends its life.

mod emit;
mod evidence;
mod glue;
mod kept;
mod owners;
mod plan;
mod temporaries;

use super::Builder;
use rustc_abi::{FieldIdx, VariantIdx};
use rustc_hir::def::DefKind;
use rustc_hir::def_id::DefId;
use rustc_hir::{self as hir, HirId, PatKind};
use rustc_middle::middle::region::Scope;
use rustc_middle::ty::{Ty, TyCtxt};
use rustc_span::Span;
use serde_json::Value as Json;
use std::collections::{BTreeMap, HashSet};

/// From a value to one of its direct parts. The order within one value is the
/// order in which the language releases the parts.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Field(FieldIdx),
    Variant(VariantIdx, FieldIdx),
    Element(u64),
}

impl Step {
    fn variant(self) -> Option<VariantIdx> {
        match self {
            Step::Variant(index, _) => Some(index),
            Step::Field(_) | Step::Element(_) => None,
        }
    }
}

/// A shorter path sorts before the paths that extend it, as an own destructor
/// runs before those of the parts.
type Path = Vec<Step>;

fn join(above: &[Step], below: &[Step]) -> Path {
    [above, below].concat()
}

/// A place with a destructor of its own, or with a kept value. The root is a binding,
/// the pattern of a parameter that takes the parameter apart, or the expression that
/// makes an unnamed value.
#[derive(Clone, PartialEq, Eq)]
struct Holder {
    root: HirId,
    path: Path,
}

impl Holder {
    fn whole(root: HirId) -> Self {
        let path = Path::new();
        Self { root, path }
    }
}

/// Where the value of such a place came from: a constructor call, a literal, or a
/// parameter. A kept one came from the call of `ManuallyDrop::new` or the literal of a
/// union, and no scope releases it.
#[derive(Clone, PartialEq, Eq)]
enum Value {
    Built(Span),
    Given(HirId, Path),
    Kept(Span),
}

impl Value {
    fn kept(&self) -> bool {
        matches!(self, Value::Kept(_))
    }
}

/// The places inside one value that hold something, by their paths.
type Held = BTreeMap<Path, Value>;

/// What releases a value: the end of a block, a bare return, an assignment to the
/// place that still holds it, or the end of an expression.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Exit {
    Block,
    Return,
    Assignment,
    Expression,
}

/// An unnamed value that keeps a place of its own until its region ends.
struct Temporary {
    /// The expression that makes the value.
    id: HirId,
    region: Scope,
    /// The node that ends with the region.
    end: HirId,
    /// The expression that uses the value where it is.
    user: Option<HirId>,
}

/// The value came from a parameter or the actual constructor, directly, as one
/// part of a larger value, or through assignments. Its owner is only moved
/// before this implicit cleanup.
struct Release {
    holder: Holder,
    site: HirId,
    exit: Exit,
}

/// One symbol of the function with the pattern or expression that introduces it.
struct Root<'tcx> {
    id: HirId,
    symbol: String,
    ty: Ty<'tcx>,
}

impl<'tcx> Builder<'_, 'tcx> {
    /// Each destructured parameter also has one unnamed symbol for its whole value.
    fn split_parameters(&self, body: &hir::Body<'tcx>) -> Option<Vec<Root<'tcx>>> {
        let params = body.params.iter().enumerate();
        params
            .filter(|(_, param)| !matches!(param.pat.kind, PatKind::Binding(..)))
            .map(|(position, param)| {
                let id = param.pat.hir_id;
                let ty = self.typeck.node_type_opt(id)?;
                let symbol = format!("s{}.param{position}", self.prefix);
                Some(Root { id, symbol, ty })
            })
            .collect()
    }

    fn bindings(&self) -> Option<Vec<Root<'tcx>>> {
        self.bound
            .iter()
            .map(|&id| {
                let ty = self.typeck.node_type_opt(id)?;
                let symbol = self.symbol_id(id);
                (id.owner.def_id == self.owner).then_some(Root { id, symbol, ty })
            })
            .collect()
    }

    /// A value has nothing to release, or it holds owners and kept values and nothing
    /// else.
    fn known(&self, ty: Ty<'tcx>, name: &Json) -> bool {
        let mut named = name.as_str().into_iter();
        let released = named.any(|name| self.unit.has_workspace_destructor(name));
        kept::scalar(ty)
            || kept::reference(self.tcx, ty)
            || owners::plain(self.tcx, ty)
            || owners::carried(self.tcx, ty) && (released || !owners::dropped(self.tcx, ty))
    }

    /// Every symbol of the function stands for a binding or a parameter of a known
    /// type. A function may have none.
    fn direct_owners(&self, body: &hir::Body<'tcx>) -> Option<Vec<Root<'tcx>>> {
        let mut roots = self.bindings()?;
        roots.extend(self.split_parameters(body)?);
        let known = |root: &Root<'tcx>| {
            let mut symbols = self.symbols.iter().filter(|s| s["id"] == root.symbol);
            let (Some(symbol), None) = (symbols.next(), symbols.next()) else {
                return false;
            };
            self.known(root.ty, &symbol["type"])
        };
        (roots.len() == self.symbols.len() && roots.iter().all(known)).then_some(roots)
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
            && self.written()
    }

    /// The program writes every node, or it is what the compiler makes of a destructuring
    /// assignment. The plan knows the form of that.
    fn written(&self) -> bool {
        let lowering = self.lowering_nodes();
        self.nodes.iter().all(|node| {
            let added = node["id"].as_str().is_some_and(|id| lowering.contains(id));
            sourced(node) && node.get("synthetic").is_none() != added
        })
    }

    /// A destructuring assignment has more children than its target and its value. They and
    /// all nodes below them are such nodes. Each node comes after its children.
    fn lowering_nodes(&self) -> HashSet<&str> {
        let mut found = HashSet::new();
        for node in self.nodes.iter().rev() {
            let own = match node["id"].as_str() {
                Some(id) if found.contains(id) => 0,
                _ if node["kind"] == "assignment" => 2,
                _ => continue,
            };
            let children = node["children"].as_array().into_iter().flatten();
            found.extend(children.skip(own).filter_map(Json::as_str));
        }
        found
    }

    /// Keep the source tree intact if any binding, transfer or write is unsupported.
    pub(in crate::cpg) fn add_scope_calls(
        &mut self,
        body: &hir::Body<'tcx>,
        (places, nested): (&[Json], &[Json]),
    ) {
        if nested.is_empty()
            && self.cleanup_source(body.value.hir_id)
            && let Some(mut roots) = self.direct_owners(body)
            && let Some(plan) = plan::plan(self, body, places)
            && let Some((symbols, unnamed)) = temporaries::resolve(self, &plan.temporaries)
        {
            roots.extend(unnamed);
            if emit::append(self, &roots, plan.releases) {
                temporaries::record(self, &plan.temporaries, symbols);
            }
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

/// A node of the function's own text, not of a macro.
fn sourced(node: &Json) -> bool {
    node["provenance"]["origin"] == "source"
        && node.get("span").is_some()
        && node["children"].is_array()
}
