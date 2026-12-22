//! Admit only complete normal paths with a concrete compiler drop per owner.
//! Read optimized MIR via its cached query. Earlier bodies can be stolen by
//! optimization. A source region by itself cannot show that a drop survived.
//! A destructured value is followed from each constructor through the whole to
//! its binding, so neither equal payloads nor equal types can stand in for it.

use super::{Builder, Method, parts};
use rustc_abi::FieldIdx;
use rustc_hir::{self as hir, HirId};
use rustc_middle::mir::{
    AggregateKind, BasicBlock, Body, Local, Operand, Place, RETURN_PLACE, Rvalue, START_BLOCK,
    Statement, Terminator, TerminatorKind, VarDebugInfo, VarDebugInfoContents,
};
use rustc_middle::ty::{self, TyCtxt};
use rustc_span::Span;
use std::collections::{HashMap, HashSet};

/// Where an owner came from: a constructor call, or a part of a parameter.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Value {
    Built(Span),
    Part(HirId, FieldIdx),
}

/// A group lists its values by field index, whatever order they were built in.
#[derive(PartialEq, Eq)]
pub(super) enum Event {
    Construct(Span),
    Group(Span, Vec<Value>),
    Bind(HirId, Value),
    Release(HirId),
}

struct Receiver {
    binding: HirId,
    declared: Span,
    scope_end: Span,
}

type Slots = HashMap<Local, Receiver>;

fn direct_local<'tcx>(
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
    let decl = body.local_decls.get(slot)?;
    (slot != RETURN_PLACE
        && var.composite.is_none()
        && decl.ty == owner
        && !decl.mutability.is_mut()
        && decl.source_info.span == var.source_info.span)
        .then_some(slot)
}

fn receiver(builder: &Builder<'_, '_>, id: HirId, var: &VarDebugInfo<'_>) -> Option<Receiver> {
    let tcx = builder.tcx;
    let hir::Node::Pat(pat) = tcx.hir_node(id) else {
        return None;
    };
    let hir::PatKind::Binding(_, _, ident, None) = pat.kind else {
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
        declared: pat.span,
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
        let slot = direct_local(body, var, owner)?;
        if slots.insert(slot, receiver(builder, id, var)?).is_some() {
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
    /// Owners in a place without a source binding: a temporary, or one field.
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
            if matches!(param.pat.kind, hir::PatKind::Binding(..)) {
                (self.slots.get(&arg)?.binding == id).then_some(())?;
                continue;
            }
            let whole = body.local_decls.get(arg)?.ty;
            for index in 0..parts(self.tcx, whole, self.method.owner)? {
                let value = Value::Part(id, FieldIdx::from_usize(index));
                self.held.insert(self.part(arg, index), value);
            }
        }
        Some(())
    }

    /// A value leaves its exact place once. A copy, or a move of anything larger
    /// or smaller than one owner, is unknown.
    fn take(&mut self, operand: &Operand<'tcx>) -> Option<Value> {
        matches!(operand, Operand::Move(_)).then_some(())?;
        self.held.remove(&operand.place()?)
    }

    fn bind(&mut self, target: Local, value: Value) -> Option<()> {
        let slot = self.slots.get(&target)?;
        self.events.push(Event::Bind(slot.binding, value));
        Some(())
    }

    /// The declaration of a binding moves one part into it.
    fn unpack(&mut self, target: Local, part: &Operand<'tcx>) -> Option<()> {
        let value = self.take(part)?;
        self.bind(target, value)
    }

    /// An owner is built in its binding, or in a temporary until a whole takes it.
    fn construct(&mut self, target: Local, span: Span) -> Option<()> {
        self.events.push(Event::Construct(span));
        if self.slots.contains_key(&target) {
            return self.bind(target, Value::Built(span));
        }
        self.held.insert(Place::from(target), Value::Built(span));
        Some(())
    }

    fn group(&mut self, target: Local, fields: &[Operand<'tcx>], span: Span) -> Option<()> {
        let mut values = Vec::new();
        for field in fields {
            values.push(self.take(field)?);
        }
        for (index, value) in values.iter().enumerate() {
            self.held.insert(self.part(target, index), value.clone());
        }
        self.events.push(Event::Group(span, values));
        Some(())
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
        let target = place.as_local()?;
        let span = statement.source_info.span;
        self.assigned.insert(target).then_some(())?;
        match value {
            Rvalue::Aggregate(kind, fields) => {
                self.aggregate(target, (kind, fields.raw.as_slice()), span)
            }
            Rvalue::Use(operand, _) if self.slots.get(&target)?.declared == span => {
                self.unpack(target, operand)
            }
            _ => None,
        }
    }

    /// Every local other than the return place was seen, and nothing is left
    /// in a compiler temporary that the source plan does not know about.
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
            let (event, next) = release(term, &self.slots)?;
            self.events.push(event);
            block = next;
        }
    }
}

fn release(term: &Terminator<'_>, slots: &Slots) -> Option<(Event, BasicBlock)> {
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
    let slot = slots.get(&place.as_local()?)?;
    (slot.scope_end == term.source_info.span).then_some((Event::Release(slot.binding), *target))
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
