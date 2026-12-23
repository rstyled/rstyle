//! Admit only complete normal paths with a concrete compiler drop per owner.
//! Read optimized MIR via its cached query. Earlier bodies can be stolen by
//! optimization. A source region by itself cannot show that a drop survived.
//! Each value is followed from its constructor through every place that holds it,
//! so neither equal payloads nor equal types can stand in for it. A place must be
//! empty when a value enters it, and holds nothing after a move or a drop.

use super::{Builder, Held, Holder, Path, Step, Value, glue, join, owners};
use rustc_abi::{FIRST_VARIANT, VariantIdx};
use rustc_hir::{self as hir, HirId};
use rustc_middle::middle::region::{Scope, ScopeData};
use rustc_middle::mir::{
    AggregateKind, BasicBlock, Body, Local, LocalDecl, Operand, Place, ProjectionElem,
    RETURN_PLACE, Rvalue, START_BLOCK, Statement, Terminator, TerminatorKind, VarDebugInfo,
    VarDebugInfoContents,
};
use rustc_middle::ty::{self, TyCtxt};
use rustc_span::Span;
use std::collections::{HashMap, HashSet};

/// A group lists its values by their paths, whatever order they were built in.
/// A release ends the scope of its root. A replacement drops the old value at
/// the target of an assignment, whose span it has.
#[derive(PartialEq, Eq)]
pub(super) enum Event {
    Construct(Span),
    Group(Span, Held),
    Bind(Holder, Value),
    Release(Holder),
    Replace(Holder, Span),
}

struct Receiver {
    root: HirId,
    mutable: bool,
    scope_end: Span,
}

type Slots = HashMap<Local, Receiver>;

fn direct_local<'tcx>(
    tcx: TyCtxt<'tcx>,
    body: &Body<'tcx>,
    var: &VarDebugInfo<'tcx>,
) -> Option<Local> {
    let VarDebugInfoContents::Place(place) = &var.value else {
        return None;
    };
    let slot = place.as_local()?;
    let arg = (slot.as_usize() <= body.arg_count).then_some(slot.as_usize());
    if var.argument_index.map(usize::from) != arg {
        return None;
    }
    let ty = body.local_decls.get(slot)?.ty;
    (slot != RETURN_PLACE && var.composite.is_none() && owners::supported(tcx, ty)).then_some(slot)
}

/// A binding has its own local, or shares the one of a temporary that only ever
/// moved into it. The second kind has the declaration of the temporary.
fn declares(decl: &LocalDecl<'_>, var: &VarDebugInfo<'_>, mutable: bool) -> bool {
    decl.source_info.span != var.source_info.span || decl.mutability.is_mut() == mutable
}

/// The last position of a region, where the compiler places its drops.
fn scope_end(builder: &Builder<'_, '_>, scope: Scope) -> Span {
    let tree = builder.tcx.region_scope_tree(builder.owner);
    let whole = scope.span(builder.tcx, tree);
    builder.tcx.sess.source_map().end_point(whole)
}

fn receiver(builder: &Builder<'_, '_>, id: HirId, var: &VarDebugInfo<'_>) -> Option<Receiver> {
    let tcx = builder.tcx;
    let hir::Node::Pat(pat) = tcx.hir_node(id) else {
        return None;
    };
    let hir::PatKind::Binding(mode, _, ident, None) = pat.kind else {
        return None;
    };
    if ident.name != var.name || pat.span != var.source_info.span {
        return None;
    }
    let tree = tcx.region_scope_tree(builder.owner);
    Some(Receiver {
        root: id,
        mutable: mode.1.is_mut(),
        scope_end: scope_end(builder, tree.var_scope(id.local_id)?),
    })
}

/// The arguments that a pattern takes apart have no name in the debug
/// information. Each keeps what its pattern leaves in it until the call ends.
fn unnamed(
    builder: &Builder<'_, '_>,
    source: &hir::Body<'_>,
    body: &Body<'_>,
) -> Vec<(Local, Receiver)> {
    let arguments = Scope {
        local_id: source.value.hir_id.local_id,
        data: ScopeData::Arguments,
    };
    let params = body.args_iter().zip(source.params);
    params
        .filter(|(_, param)| !matches!(param.pat.kind, hir::PatKind::Binding(..)))
        .map(|(slot, param)| {
            let receiver = Receiver {
                root: param.pat.hir_id,
                mutable: false,
                scope_end: scope_end(builder, arguments),
            };
            (slot, receiver)
        })
        .collect()
}

/// Join by declaration, never by spelling alone or an assumed allocation order.
/// Both debug information and actual places must have a one-to-one mapping.
fn slots<'tcx>(
    builder: &Builder<'_, 'tcx>,
    source: &hir::Body<'tcx>,
    body: &Body<'tcx>,
) -> Option<Slots> {
    let mut declarations: HashMap<_, _> = builder
        .bound
        .iter()
        .map(|&id| (builder.tcx.hir_span(id), id))
        .collect();
    if declarations.len() != builder.bound.len() {
        return None;
    }
    let mut slots = Slots::new();
    for var in &body.var_debug_info {
        let id = declarations.remove(&var.source_info.span)?;
        let slot = direct_local(builder.tcx, body, var)?;
        let found = receiver(builder, id, var)?;
        let decl = body.local_decls.get(slot)?;
        if !declares(decl, var, found.mutable) || slots.insert(slot, found).is_some() {
            return None;
        }
    }
    for (slot, found) in unnamed(builder, source, body) {
        slots.insert(slot, found).is_none().then_some(())?;
    }
    declarations.is_empty().then_some(slots)
}

/// The variant that an aggregate builds, if it builds a value of this type.
fn built(kind: &AggregateKind<'_>, whole: ty::Ty<'_>) -> Option<VariantIdx> {
    match (kind, whole.kind()) {
        (AggregateKind::Tuple, ty::Tuple(_)) | (AggregateKind::Array(_), ty::Array(..)) => {
            Some(FIRST_VARIANT)
        }
        (AggregateKind::Adt(id, variant, args, _, None), ty::Adt(adt, _))
            if *id == adt.did() && args.is_empty() =>
        {
            Some(*variant)
        }
        _ => None,
    }
}

/// From a local to a place inside it, through named parts only.
fn path(place: Place<'_>) -> Option<Path> {
    let mut path = Path::new();
    let mut inner = place.as_ref().projection;
    loop {
        inner = match inner {
            [] => return Some(path),
            [
                ProjectionElem::Downcast(_, variant),
                ProjectionElem::Field(field, _),
                rest @ ..,
            ] => {
                path.push(Step::Variant(*variant, *field));
                rest
            }
            [ProjectionElem::Field(field, _), rest @ ..] => {
                path.push(Step::Field(*field));
                rest
            }
            _ => return None,
        };
    }
}

struct Reader<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    body: &'a Body<'tcx>,
    slots: Slots,
    /// What each local holds now, with or without a source name.
    held: HashMap<Local, Held>,
    assigned: HashSet<Local>,
    events: Vec<Event>,
}

impl<'tcx> Reader<'_, 'tcx> {
    /// Every parameter is full at entry, whether it has a name or a pattern.
    fn arguments(&mut self, source: &hir::Body<'_>) -> Option<()> {
        let body = self.body;
        (body.arg_count == source.params.len()).then_some(())?;
        for (arg, param) in body.args_iter().zip(source.params) {
            let root = param.pat.hir_id;
            (self.slots.get(&arg)?.root == root).then_some(())?;
            self.assigned.insert(arg);
            let whole = body.local_decls.get(arg)?.ty;
            self.held.insert(arg, owners::given(self.tcx, whole, root)?);
        }
        Some(())
    }

    /// A value leaves its exact place once, with all of its parts. The optimizer
    /// may spell the last move of an owner as a copy, so the place counts as
    /// empty after either. Part of an owner is unknown.
    fn take(&mut self, place: Place<'tcx>) -> Option<Held> {
        let path = path(place)?;
        let all = self.held.get_mut(&place.local)?;
        let mut taken = Held::new();
        for (at, value) in std::mem::take(all) {
            match at.strip_prefix(path.as_slice()) {
                Some(below) => taken.insert(below.to_vec(), value),
                None => all.insert(at, value),
            };
        }
        (!taken.is_empty()).then_some(taken)
    }

    /// A value enters an empty place. Only a place with a source name is an event.
    fn store(&mut self, place: Place<'tcx>, value: Held) -> Option<()> {
        let path = path(place)?;
        let root = self.slots.get(&place.local).map(|slot| slot.root);
        let all = self.held.entry(place.local).or_default();
        let empty = !all.keys().any(|at| at.starts_with(&path));
        for (below, value) in value {
            let at = join(&path, &below);
            if let Some(root) = root {
                let path = at.clone();
                self.events
                    .push(Event::Bind(Holder { root, path }, value.clone()));
            }
            all.insert(at, value);
        }
        empty.then_some(())
    }

    /// One owner moves into a local, or into a field of a named one.
    fn transfer(&mut self, target: Place<'tcx>, operand: &Operand<'tcx>) -> Option<()> {
        let direct = target.as_local().is_some() || self.slots.contains_key(&target.local);
        let ty = target.ty(self.body, self.tcx).ty;
        (direct && owners::leaf(self.tcx, ty).is_some()).then_some(())?;
        let value = self.take(operand.place()?)?;
        self.store(target, value)
    }

    /// The parts move into their whole by position. A whole with a destructor of
    /// its own becomes one more owner.
    fn group(
        &mut self,
        whole: ty::Ty<'tcx>,
        (variant, fields): (VariantIdx, &[Operand<'tcx>]),
        span: Span,
    ) -> Option<Held> {
        let parts = owners::members(self.tcx, whole, Some(variant))?;
        (parts.len() == fields.len()).then_some(())?;
        let mut held = Held::new();
        for ((step, _), field) in parts.into_iter().zip(fields) {
            for (below, value) in self.take(field.place()?)? {
                held.insert(join(&[step], &below), value);
            }
        }
        if owners::dropped(self.tcx, whole) {
            held.insert(Path::new(), Value::Built(span));
        }
        Some(held)
    }

    /// The compiler marks which owners to drop if a later step unwinds. No step
    /// of a normal path that passes here can read such a mark.
    fn marks(&self, target: Place<'tcx>, value: &Operand<'tcx>) -> Option<()> {
        let local = target.as_local()?;
        let unnamed = !self.slots.contains_key(&local);
        let flag = self.body.local_decls.get(local)?.ty.is_bool();
        (unnamed && flag && value.constant().is_some()).then_some(())
    }

    /// An owner takes one literal, and any other value takes only its parts.
    fn aggregate(
        &mut self,
        target: Local,
        (kind, fields): (&AggregateKind<'tcx>, &[Operand<'tcx>]),
        span: Span,
    ) -> Option<()> {
        let ty = self.body.local_decls.get(target)?.ty;
        let variant = built(kind, ty)?;
        let (event, held) = if let Some(owner) = owners::leaf(self.tcx, ty) {
            let [Operand::Constant(value)] = fields else {
                return None;
            };
            (value.ty() == owner.field).then_some(())?;
            let held = Held::from([(Path::new(), Value::Built(span))]);
            (Event::Construct(span), held)
        } else {
            let held = self.group(ty, (variant, fields), span)?;
            (Event::Group(span, held.clone()), held)
        };
        self.events.push(event);
        self.store(Place::from(target), held)
    }

    fn assign(&mut self, statement: &Statement<'tcx>) -> Option<()> {
        let (place, value) = statement.kind.as_assign()?;
        let span = statement.source_info.span;
        self.assigned.insert(place.local);
        match value {
            Rvalue::Aggregate(kind, fields) => {
                self.aggregate(place.as_local()?, (kind, fields.raw.as_slice()), span)
            }
            Rvalue::Use(operand, _) => self
                .marks(*place, operand)
                .or_else(|| self.transfer(*place, operand)),
            _ => None,
        }
    }

    /// A root releases what it still holds at the end of its region. Any other
    /// drop is taken for the replacement at the target of an assignment. The
    /// source plan must have that target, at the same step. One drop of a larger
    /// value releases its parts in the order of its glue.
    fn release(&mut self, term: &Terminator<'tcx>) -> Option<BasicBlock> {
        let TerminatorKind::Drop {
            place,
            target,
            replace: false,
            drop: None,
            ..
        } = &term.kind
        else {
            return None;
        };
        let slot = self.slots.get(&place.local)?;
        let (root, span) = (slot.root, term.source_info.span);
        let ending = slot.scope_end == span;
        let above = path(*place)?;
        let held: Vec<_> = self.take(*place)?.into_keys().collect();
        let ty = place.ty(self.body, self.tcx).ty;
        for below in glue::order(self.tcx, ty, &held)? {
            let path = join(&above, &below);
            let holder = Holder { root, path };
            self.events.push(if ending {
                Event::Release(holder)
            } else {
                Event::Replace(holder, span)
            });
        }
        Some(*target)
    }

    /// Every local other than the return place was seen, and no place still
    /// holds an owner that the normal path never drops.
    fn finish(self) -> Option<Vec<Event>> {
        let complete = self.assigned.len() + 1 == self.body.local_decls.len()
            && !self.assigned.contains(&RETURN_PLACE)
            && self.held.values().all(Held::is_empty);
        complete.then_some(self.events)
    }

    fn normal_path(mut self) -> Option<Vec<Event>> {
        let body = self.body;
        let mut seen = HashSet::new();
        let mut block = START_BLOCK;
        // Each step must end in the drop of a full place or the unique normal return.
        // Optimizations or instrumentation can erase evidence. Omit the entire plan.
        loop {
            seen.insert(block).then_some(())?;
            let data = body.basic_blocks.get(block)?;
            (!data.is_cleanup).then_some(())?;
            for statement in &data.statements {
                self.assign(statement)?;
            }
            let term = data.terminator.as_ref()?;
            if matches!(term.kind, TerminatorKind::Return) {
                return self.finish();
            }
            block = self.release(term)?;
        }
    }
}

pub(super) fn observed<'tcx>(
    builder: &Builder<'_, 'tcx>,
    source: &hir::Body<'tcx>,
) -> Option<Vec<Event>> {
    let id = builder.owner.to_def_id();
    if !builder.tcx.is_mir_available(id) {
        return None;
    }
    let body = builder.tcx.optimized_mir(id);
    if body.source.def_id() != id || body.tainted_by_errors.is_some() || !body.return_ty().is_unit()
    {
        return None;
    }
    let mut reader = Reader {
        tcx: builder.tcx,
        body,
        slots: slots(builder, source, body)?,
        held: HashMap::new(),
        assigned: HashSet::new(),
        events: Vec::new(),
    };
    reader.arguments(source)?;
    reader.normal_path()
}
