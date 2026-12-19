//! Closure nodes, their captured bindings, and the calls that explicitly name them.

use rstyle_core::cpg::model::{Function, Node, NodeKind, Ran, Ref};

use crate::emit::{Arg, Emitter, Rel};

pub(crate) fn emit_closures(emitter: &mut Emitter, fn_id: &str, function: &Function) {
    let owner = Arg::Str(fn_id);
    for node in &function.nodes {
        if node.kind == NodeKind::Closure {
            emit_closure_node(emitter, owner, node);
        }
    }

    for body in &function.cfg.closures {
        emitter.row(
            Rel::ClosureEntry,
            &[owner, Arg::Str(&body.node), Arg::Str(&body.entry)],
        );
    }

    for reference in &function.refs {
        emit_invocations(emitter, owner, reference);
    }
}

// A frontend can report closures and captures without a separate CFG for each body.
fn emit_closure_node(emitter: &mut Emitter, owner: Arg<'_>, node: &Node) {
    let closure = Arg::Str(&node.id);
    emitter.row(Rel::Closure, &[owner, closure]);
    for capture in node.captures.iter().flatten() {
        emitter.row(
            Rel::ClosureCapture,
            &[
                owner,
                closure,
                Arg::Str(&capture.symbol),
                Arg::Str(&capture.mode),
            ],
        );
    }
}

fn emit_invocations(emitter: &mut Emitter, owner: Arg<'_>, reference: &Ref) {
    let call = Arg::Str(&reference.node);
    if let Some(id) = &reference.closure {
        emitter.row(
            Rel::ClosureInvoke,
            &[owner, call, Arg::Str(id), Arg::Str("direct")],
        );
    }

    let runs = reference
        .calls_back
        .as_ref()
        .and_then(|cb| cb.runs.as_deref());
    for ran in runs.unwrap_or_default() {
        if let Ran::Closure { id } = ran {
            emitter.row(
                Rel::ClosureInvoke,
                &[owner, call, Arg::Str(id), Arg::Str("callback")],
            );
        }
    }
}
