//! Admit only complete normal paths with a concrete compiler drop per owner.
//! Read optimized MIR via its cached query. Earlier bodies can be stolen by
//! optimization. A source region by itself cannot show that a drop survived.
//! Each value is followed from its constructor through every place that holds it,
//! so neither equal payloads nor equal types can stand in for it. A place must be
//! empty when a value enters it, and holds nothing after a move or a drop.

use super::{Builder, Holder, Method, parts};
use rustc_abi::FieldIdx;
use rustc_hir::{self as hir, HirId};
use rustc_middle::mir::{
    AggregateKind, BasicBlock, Body, Local, LocalDecl, Operand, Place, ProjectionElem,
    RETURN_PLACE, Rvalue, START_BLOCK, Statement, Terminator, TerminatorKind, VarDebugInfo,
    VarDebugInfoContents,
};
use rustc_middle::ty::{self, TyCtxt};
use rustc_span::Span;
use std::collections::{HashMap, HashSet};

/// Where an owner came from: a constructor call, a parameter, or a part of one.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Value {
    Built(Span),
    Whole(HirId),
    Part(HirId, FieldIdx),
}

/// A group lists its values by field index, whatever order they were built in.
/// A release ends the scope of its holder. A replacement drops the old value at
/// the target of an assignment, whose span it has.
#[derive(PartialEq, Eq)]
pub(super) enum Event {
    Construct(Span),
    Group(Span, Vec<Value>),
    Bind(Holder, Value),
    Release(Holder),
    Replace(Holder, Span),
}

struct Receiver {
    binding: HirId,
    mutable: bool,
    scope_end: Span,
}

type Slots = HashMap<Local, Receiver>;

fn direct_local<'tcx>(
    tcx: TyCtxt<'tcx>,
    body: &Body<'tcx>,
    var: &VarDebugInfo<'tcx>,
    owner: ty::Ty<'tcx>,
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
    (slot != RETURN_PLACE
        && var.composite.is_none()
        && (ty == owner || parts(tcx, ty, owner).is_some()))
    .then_some(slot)
}

/// A binding has its own local, or shares the one of a temporary that only ever
/// moved into it. The second kind has the declaration of the temporary.
fn declares(decl: &LocalDecl<'_>, var: &VarDebugInfo<'_>, mutable: bool) -> bool {
    decl.source_info.span != var.source_info.span || decl.mutability.is_mut() == mutable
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
    let scope = tree.var_scope(id.local_id)?;
    let scope_end = tcx.sess.source_map().end_point(scope.span(tcx, tree));
    Some(Receiver {
        binding: id,
        mutable: mode.1.is_mut(),
        scope_end,
    })
}

/// Join by declaration, never by spelling alone or an assumed allocation order.
/// Both debug information and actual places must have a one-to-one mapping.
fn slots<'tcx>(
    builder: &Builder<'_, 'tcx>,
    owner: ty::Ty<'tcx>,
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
        let slot = direct_local(builder.tcx, body, var, owner)?;
        let found = receiver(builder, id, var)?;
        let decl = body.local_decls.get(slot)?;
        if !declares(decl, var, found.mutable) || slots.insert(slot, found).is_some() {
            return None;
        }
    }
    declarations.is_empty().then_some(slots)
}

/// A constructor call with a literal payload.
fn constructor<'tcx>(
    kind: &AggregateKind<'tcx>,
    fields: &[Operand<'tcx>],
    method: &Method<'tcx>,
) -> Option<()> {
    let AggregateKind::Adt(id, _, args, _, None) = kind else {
        return None;
    };
    let [Operand::Constant(value)] = fields else {
        return None;
    };
    let ty::Adt(adt, _) = *method.owner.kind() else {
        return None;
    };
    (*id == adt.did() && args.is_empty() && value.ty() == method.field).then_some(())
}

fn builds(kind: &AggregateKind<'_>, whole: ty::Ty<'_>) -> bool {
    matches!((kind, whole.kind()), (AggregateKind::Tuple, ty::Tuple(_)))
        || matches!((kind, whole.kind()),
            (AggregateKind::Adt(id, _, args, _, None), ty::Adt(adt, _))
                if *id == adt.did() && args.is_empty())
}

struct Reader<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    body: &'a Body<'tcx>,
    method: &'a Method<'tcx>,
    slots: Slots,
    /// The places that hold an owner now, with or without a source name.
    held: HashMap<Place<'tcx>, Value>,
    assigned: HashSet<Local>,
    events: Vec<Event>,
}

impl<'tcx> Reader<'_, 'tcx> {
    fn part(&self, whole: Local, index: usize) -> Place<'tcx> {
        let field = FieldIdx::from_usize(index);
        self.tcx
            .mk_place_field(Place::from(whole), field, self.method.owner)
    }

    /// A simple parameter is its binding. Any other owns its parts at entry.
    fn arguments(&mut self, source: &hir::Body<'_>) -> Option<()> {
        let body = self.body;
        (body.arg_count == source.params.len()).then_some(())?;
        for (arg, param) in body.args_iter().zip(source.params) {
            let id = param.pat.hir_id;
            self.assigned.insert(arg);
            let whole = body.local_decls.get(arg)?.ty;
            if matches!(param.pat.kind, hir::PatKind::Binding(..)) {
                let named = self.slots.get(&arg)?.binding == id;
                (named && whole == self.method.owner).then_some(())?;
                self.held.insert(Place::from(arg), Value::Whole(id));
                continue;
            }
            for index in 0..parts(self.tcx, whole, self.method.owner)? {
                let value = Value::Part(id, FieldIdx::from_usize(index));
                self.held.insert(self.part(arg, index), value);
            }
        }
        Some(())
    }

    /// The source name of a place, if it has one.
    fn holder(&self, place: Place<'tcx>) -> Option<Holder> {
        let binding = self.slots.get(&place.local)?.binding;
        match place.as_ref().projection {
            [] => Some(Holder::whole(binding)),
            [ProjectionElem::Field(field, _)] => Some(Holder::part(binding, *field)),
            _ => None,
        }
    }

    /// A value leaves its exact place once. The optimizer may spell the last
    /// move of an owner as a copy, so the place counts as empty after either.
    /// Anything larger or smaller than one owner is unknown.
    fn take(&mut self, operand: &Operand<'tcx>) -> Option<Value> {
        self.held.remove(&operand.place()?)
    }

    /// A value enters an empty place. Only a place with a source name is an event.
    fn store(&mut self, place: Place<'tcx>, value: Value) -> Option<()> {
        if let Some(holder) = self.holder(place) {
            self.events.push(Event::Bind(holder, value.clone()));
        }
        self.held.insert(place, value).is_none().then_some(())
    }

    /// One owner moves into a local, or into a field of a named one.
    fn transfer(&mut self, target: Place<'tcx>, operand: &Operand<'tcx>) -> Option<()> {
        let direct = target.as_local().is_some() || self.holder(target).is_some();
        let ty = target.ty(self.body, self.tcx).ty;
        (direct && ty == self.method.owner).then_some(())?;
        let value = self.take(operand)?;
        self.store(target, value)
    }

    /// An owner is built in its binding, or in a temporary that it then leaves.
    fn construct(&mut self, target: Local, span: Span) -> Option<()> {
        self.events.push(Event::Construct(span));
        self.store(Place::from(target), Value::Built(span))
    }

    fn group(&mut self, target: Local, fields: &[Operand<'tcx>], span: Span) -> Option<()> {
        let mut values = Vec::new();
        for field in fields {
            values.push(self.take(field)?);
        }
        self.events.push(Event::Group(span, values.clone()));
        for (index, value) in values.into_iter().enumerate() {
            let part = self.part(target, index);
            self.store(part, value)?;
        }
        Some(())
    }

    /// The compiler marks which owners to drop if a later step unwinds. No step
    /// of a normal path that passes here can read such a mark.
    fn marks(&self, target: Place<'tcx>, value: &Operand<'tcx>) -> Option<()> {
        let local = target.as_local()?;
        let unnamed = !self.slots.contains_key(&local);
        let flag = self.body.local_decls.get(local)?.ty.is_bool();
        (unnamed && flag && value.constant().is_some()).then_some(())
    }

    fn aggregate(
        &mut self,
        target: Local,
        (kind, fields): (&AggregateKind<'tcx>, &[Operand<'tcx>]),
        span: Span,
    ) -> Option<()> {
        let ty = self.body.local_decls.get(target)?.ty;
        if ty == self.method.owner {
            constructor(kind, fields, self.method)?;
            return self.construct(target, span);
        }
        let size = parts(self.tcx, ty, self.method.owner)?;
        (builds(kind, ty) && size == fields.len()).then_some(())?;
        self.group(target, fields, span)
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

    /// The scope of a binding closes at its own span. Any other drop is taken
    /// for the replacement at the target of an assignment. The source plan must
    /// have that target, at the same step.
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
        let holder = self.holder(*place)?;
        self.held.remove(place)?;
        let span = term.source_info.span;
        let ending = self.slots.get(&place.local)?.scope_end == span;
        self.events.push(if ending && holder.field.is_none() {
            Event::Release(holder)
        } else {
            Event::Replace(holder, span)
        });
        Some(*target)
    }

    /// Every local other than the return place was seen, and no place still
    /// holds an owner that the normal path never drops.
    fn finish(self) -> Option<Vec<Event>> {
        let complete = self.assigned.len() + 1 == self.body.local_decls.len()
            && !self.assigned.contains(&RETURN_PLACE)
            && self.held.is_empty();
        complete.then_some(self.events)
    }

    fn normal_path(mut self) -> Option<Vec<Event>> {
        let body = self.body;
        let mut seen = HashSet::new();
        let mut block = START_BLOCK;
        // Each step must end in a whole-owner drop or the unique normal return.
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
    method: &Method<'tcx>,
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
        method,
        slots: slots(builder, method.owner, body)?,
        held: HashMap::new(),
        assigned: HashSet::new(),
        events: Vec::new(),
    };
    reader.arguments(source)?;
    reader.normal_path()
}
