//! Values without a name in the compiler's output, and values that own nothing.
//! The compiler declares the local of a value at the expression that makes it. A copy
//! that it makes for a drop is declared at the drop, so it is never taken for one.

use super::super::{Builder, Temporary, owners};
use super::{Reader, Receiver, Slots, scope_end};
use rustc_middle::mir::{
    AggregateKind, AssertKind, BasicBlock, BinOp, Body, BorrowKind, Local, Place, Rvalue,
    Terminator, TerminatorKind,
};
use std::collections::HashMap;

/// Each planned value has exactly one local, which has no name in the source.
pub(super) fn temporaries<'tcx>(
    builder: &Builder<'_, 'tcx>,
    body: &Body<'tcx>,
    (slots, kept): (&mut Slots, &[Temporary]),
) -> Option<()> {
    if kept.is_empty() {
        return Some(());
    }
    let mut declared: HashMap<_, Vec<Local>> = HashMap::new();
    for (local, decl) in body.local_decls.iter_enumerated() {
        let place = (decl.source_info.span, decl.ty);
        declared.entry(place).or_default().push(local);
    }
    for value in kept {
        let ty = builder.typeck.node_type_opt(value.id)?;
        if owners::plain(builder.tcx, ty) {
            continue;
        }
        let [local] = declared.get(&(builder.tcx.hir_span(value.id), ty))?[..] else {
            return None;
        };
        let receiver = Receiver {
            root: value.id,
            mutable: false,
            scope_end: scope_end(builder, value.region),
        };
        slots.insert(local, receiver).is_none().then_some(())?;
    }
    Some(())
}

impl<'tcx> Reader<'_, 'tcx> {
    /// A whole local gets a value that owns nothing. That neither fills nor empties a
    /// place with an owner.
    pub(super) fn owns_nothing(&self, target: Place<'tcx>, value: &Rvalue<'tcx>) -> Option<()> {
        let ty = self.body.local_decls.get(target.as_local()?)?.ty;
        let expected = match value {
            Rvalue::Use(..) => owners::plain(self.tcx, ty),
            Rvalue::Ref(_, BorrowKind::Shared | BorrowKind::Mut { .. }, _) => {
                owners::plain(self.tcx, ty)
            }
            Rvalue::Aggregate(kind, _) => {
                matches!(**kind, AggregateKind::Tuple) && owners::plain(self.tcx, ty)
            }
            Rvalue::BinaryOp(BinOp::Lt, _) => ty.is_bool(),
            _ => false,
        };
        expected.then_some(())
    }

    /// The bounds check of an index. The source plan has only indices in range, so the
    /// normal path goes on here.
    pub(super) fn checked(&self, term: &Terminator<'tcx>) -> Option<BasicBlock> {
        match &term.kind {
            TerminatorKind::Assert {
                expected: true,
                msg,
                target,
                ..
            } if self.unowned && matches!(**msg, AssertKind::BoundsCheck { .. }) => Some(*target),
            _ => None,
        }
    }
}
