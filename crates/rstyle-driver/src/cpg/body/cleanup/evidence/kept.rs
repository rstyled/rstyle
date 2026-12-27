//! The compiler's side of values that no scope releases, and of variables that hold
//! nothing to release.

use super::super::{Builder, Held, Holder, Path, Value, kept};
use super::{Event, Reader, path, receiver};
use rustc_hir::{HirId, Node};
use rustc_middle::mir::{
    BasicBlock, Local, Place, Terminator, TerminatorKind, VarDebugInfo, VarDebugInfoContents,
};

/// A variable that has no local, only the value of its literal. The source plan
/// asks for that literal, and its type has nothing to release.
pub(super) fn constant(builder: &Builder<'_, '_>, id: HirId, var: &VarDebugInfo<'_>) -> bool {
    let plain = var.composite.is_none() && var.argument_index.is_none();
    plain
        && matches!(var.value, VarDebugInfoContents::Const(_))
        && builder.typeck.node_type_opt(id).is_some_and(kept::scalar)
        && receiver(builder, id, var).is_some()
}

impl<'tcx> Reader<'_, 'tcx> {
    /// The result of a call enters its local.
    fn returned(&mut self, local: Local, value: Value) -> Option<()> {
        self.assigned.insert(local);
        self.store(Place::from(local), Held::from([(Path::new(), value)]))
    }

    /// `ManuallyDrop::new` takes a value with all of its parts and hands it back as
    /// one that no scope releases. Any other call can do more than that.
    pub(super) fn keep(&mut self, term: &Terminator<'tcx>) -> Option<BasicBlock> {
        let TerminatorKind::Call {
            func,
            args,
            destination,
            target,
            ..
        } = &term.kind
        else {
            return None;
        };
        let (function, _) = func.const_fn_def()?;
        let ([arg], local) = (&args[..], destination.as_local()?) else {
            return None;
        };
        let inner = kept::content(self.tcx, self.body.local_decls.get(local)?.ty)?;
        let same = arg.node.ty(self.body, self.tcx) == inner;
        (same && kept::wraps(self.tcx, function)).then_some(())?;
        let (held, span) = (self.take(arg.node.place()?)?, term.source_info.span);
        self.events.push(Event::Keep(span, held));
        self.returned(local, Value::Kept(span))?;
        *target
    }

    /// A named reference to a named variable or to a part of it. It neither fills nor
    /// empties a place. The source plan says which of the two it must be. An unnamed
    /// value has the slot of its expression, and no such event.
    pub(super) fn borrow(&mut self, target: Place<'tcx>, from: Place<'tcx>) -> Option<()> {
        let local = target.as_local()?;
        let ty = self.body.local_decls.get(local)?.ty;
        kept::reference(self.tcx, ty).then_some(())?;
        let root = self.slots.get(&local)?.root;
        let whole = self.slots.get(&from.local)?.root;
        matches!(self.tcx.hir_node(whole), Node::Pat(_)).then_some(())?;
        let from = Holder {
            root: whole,
            path: path(from)?,
        };
        self.events.push(Event::Borrow(root, from));
        Some(())
    }
}
