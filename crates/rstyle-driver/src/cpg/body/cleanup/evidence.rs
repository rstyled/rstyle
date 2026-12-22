//! Admit only complete normal paths with a concrete compiler drop per owner.
//! Read optimized MIR via its cached query. Earlier bodies can be stolen by
//! optimization. A source region by itself cannot show that a drop survived.

use super::{Builder, Method};
use rustc_hir::{self as hir, HirId};
use rustc_middle::mir::{
    AggregateKind, BasicBlock, Body, Local, Operand, RETURN_PLACE, Rvalue, START_BLOCK, Statement,
    StatementKind, Terminator, TerminatorKind, VarDebugInfo, VarDebugInfoContents,
};
use rustc_middle::ty;
use rustc_span::Span;
use std::collections::{HashMap, HashSet};

#[derive(PartialEq, Eq)]
pub(super) enum Event {
    Construct(HirId, Span),
    Release(HirId),
}

struct Receiver {
    binding: HirId,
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
    if declarations.len() != builder.bound.len() || body.local_decls.len() != declarations.len() + 1
    {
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

fn constructor<'tcx>(
    statement: &Statement<'tcx>,
    method: &Method<'tcx>,
    slots: &Slots,
) -> Option<Event> {
    let StatementKind::Assign(assignment) = &statement.kind else {
        return None;
    };
    let (place, Rvalue::Aggregate(kind, fields)) = &**assignment else {
        return None;
    };
    let AggregateKind::Adt(id, _, args, _, None) = &**kind else {
        return None;
    };
    let [Operand::Constant(value)] = fields.raw.as_slice() else {
        return None;
    };
    let ty::Adt(adt, _) = *method.owner.kind() else {
        return None;
    };
    let slot = slots.get(&place.as_local()?)?;
    (*id == adt.did() && args.is_empty() && value.ty() == method.field)
        .then_some(Event::Construct(slot.binding, statement.source_info.span))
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

fn normal_path<'tcx>(
    body: &Body<'tcx>,
    method: &Method<'tcx>,
    slots: &Slots,
) -> Option<Vec<Event>> {
    let mut events = Vec::new();
    let mut seen = HashSet::new();
    let mut block = START_BLOCK;
    // Each step must end in a whole-owner drop or the unique normal return.
    // Optimizations or instrumentation can erase evidence. Omit the entire plan.
    while seen.insert(block) {
        let data = body.basic_blocks.get(block)?;
        if data.is_cleanup {
            return None;
        }
        for statement in &data.statements {
            events.push(constructor(statement, method, slots)?);
        }
        let term = data.terminator.as_ref()?;
        if matches!(term.kind, TerminatorKind::Return) {
            return Some(events);
        }
        let (event, next) = release(term, slots)?;
        events.push(event);
        block = next;
    }
    None
}

fn arguments(body: &Body<'_>, source: &hir::Body<'_>, slots: &Slots) -> Option<()> {
    if body.arg_count != source.params.len() {
        return None;
    }
    for (arg, param) in body.args_iter().zip(source.params) {
        if slots.get(&arg)?.binding != param.pat.hir_id {
            return None;
        }
    }
    Some(())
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
    let slots = slots(builder, method.owner, body)?;
    arguments(body, source, &slots)?;
    normal_path(body, method, &slots)
}
