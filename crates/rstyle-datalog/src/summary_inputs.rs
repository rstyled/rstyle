//! Site-local summary evidence. Specialize a guard only for a proven constant
//! or an unmodified boolean formal, possibly under logical negation.

use std::collections::{HashMap, HashSet};

use rstyle_core::cpg::model::{
    AccessMode, Function, Node, NodeKind, RefStatus, TargetKind, TypeKind, Unit,
};
use rstyle_core::cpg::tree::{Body, Tables};

use crate::emit::{Arg, Emitter, Rel};
use crate::summary_effects::emit_effects;
use crate::summary_guards::emit_guards;

pub(crate) fn emit_inputs(
    emitter: &mut Emitter,
    unit: &Unit,
    tables: &Tables<'_>,
) -> Result<(), String> {
    for function in unit.functions.iter().flatten() {
        let owner = Arg::Str(&tables.definition(&function.definition)?.stable_identity);
        let body = Body::new(function)?;
        emit_guards(emitter, owner, function);
        emit_effects(emitter, owner, &body, tables)?;
        let formals = boolean_reads(function, tables);
        for node in &function.nodes {
            if let Some((pos, positive)) = boolean(&body, tables, &formals, node) {
                emitter.row(
                    Rel::SummaryBoolean,
                    &[
                        owner,
                        Arg::Str(&node.id),
                        Arg::Int(pos),
                        Arg::Bool(positive),
                    ],
                );
            }
        }
    }
    Ok(())
}

fn boolean_reads<'a>(function: &'a Function, tables: &Tables<'_>) -> HashMap<&'a str, i64> {
    let changed: HashSet<_> = function
        .accesses
        .iter()
        .filter(|a| a.mode != AccessMode::Read)
        .map(|a| &a.symbol)
        .collect();
    let sig = &function.signature;
    let receiver = sig.receiver.iter().map(|p| (&p.symbol, &p.ty));
    let params = sig.parameters.iter().map(|p| (&p.symbol, &p.ty));
    let positions: HashMap<_, _> = receiver
        .chain(params)
        .enumerate()
        .filter(|(_, (sym, ty))| {
            !changed.contains(sym) && tables.ty(ty).is_ok_and(|t| t.kind == TypeKind::Bool)
        })
        .map(|(i, (sym, _))| (sym, i as i64))
        .collect();
    function
        .accesses
        .iter()
        .filter_map(|a| Some((a.node.as_str(), *positions.get(&a.symbol)?)))
        .collect()
}

fn boolean<'a>(
    body: &Body<'a>,
    tables: &Tables<'_>,
    formals: &HashMap<&str, i64>,
    mut node: &'a Node,
) -> Option<(i64, bool)> {
    let mut positive = true;
    while node.kind == NodeKind::Operator
        && node.operator.as_deref() == Some("not")
        && body.reference(&node.id).is_none()
    {
        positive = !positive;
        node = body.child(node, 0).ok()?;
    }
    if node.kind == NodeKind::Identifier
        && let Some(&pos) = formals.get(node.id.as_str())
    {
        return Some((pos, positive));
    }
    let value = if let Some(literal) = node.value.as_ref().filter(|x| x.kind == "bool") {
        literal.value.as_ref()?.parse::<bool>().ok()?
    } else {
        let reference = body.reference(&node.id)?;
        let target = reference.target.as_ref()?;
        if reference.status != RefStatus::Resolved || target.kind != TargetKind::Definition {
            return None;
        }
        tables.boolean_constant(tables.named_definition(target.id.as_deref())?)?
    };
    Some((-1, value == positive))
}
