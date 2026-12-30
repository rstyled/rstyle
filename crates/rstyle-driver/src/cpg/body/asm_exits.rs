//! Keep assembly opaque while exposing its runtime inputs and possible continuations.

use super::super::flow::AsmExits;
use super::{Builder, ExprKind};
use rustc_ast::{AsmMacro, InlineAsmOptions};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{Block, Expr, HirId, InlineAsm, InlineAsmOperand, Pat, PatKind};
use std::ops::ControlFlow;

/// A hidden transfer in an earlier operand can invalidate a later cut in the CFG.
/// Check the immediate body as a whole before exposing operands or labels.
#[derive(Default)]
struct Dispatch {
    needed: bool,
}

impl<'tcx> Visitor<'tcx> for Dispatch {
    type Result = ControlFlow<()>;

    fn visit_pat(&mut self, pat: &'tcx Pat<'tcx>) -> Self::Result {
        // The CFG visits alternatives in sequence. A guard can be skipped entirely.
        if matches!(pat.kind, PatKind::Guard(..)) {
            return ControlFlow::Break(());
        }
        intravisit::walk_pat(self, pat)
    }

    fn visit_block(&mut self, block: &'tcx Block<'tcx>) -> Self::Result {
        // A try block can be the target of a break with no written label.
        if block.targeted_by_break {
            return ControlFlow::Break(());
        }
        intravisit::walk_block(self, block)
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) -> Self::Result {
        match expr.kind {
            // A named jump may use a hygienic label that the CFG resolves only by text.
            ExprKind::Break(dst, _) | ExprKind::Continue(dst) if dst.label.is_some() => {
                ControlFlow::Break(())
            }
            // A newly exposed closure could itself contain deferred coroutine code.
            ExprKind::Closure(_)
            | ExprKind::ConstBlock(_)
            | ExprKind::Use(..)
            | ExprKind::UnsafeBinderCast(..) => ControlFlow::Break(()),
            _ => intravisit::walk_expr(self, expr),
        }
    }

    fn visit_inline_asm(&mut self, site: &'tcx InlineAsm<'tcx>, id: HirId) -> Self::Result {
        if site.asm_macro != AsmMacro::Asm {
            return ControlFlow::Break(());
        }
        self.needed |= site.options.contains(InlineAsmOptions::NORETURN);
        for (op, _) in site.operands {
            match op {
                InlineAsmOperand::Label { .. } => self.needed = true,
                InlineAsmOperand::In { .. }
                | InlineAsmOperand::Const { .. }
                | InlineAsmOperand::SymFn { .. }
                | InlineAsmOperand::SymStatic { .. } => {}
                _ => return ControlFlow::Break(()),
            }
        }
        intravisit::walk_inline_asm(self, site, id)
    }
}

impl<'tcx> Builder<'_, 'tcx> {
    fn dispatchable(&mut self, id: HirId) -> bool {
        if self.tcx.hir_enclosing_body_owner(id) != self.owner {
            return false;
        }
        *self.trace_asm.get_or_insert_with(|| {
            let mut scan = Dispatch::default();
            scan.visit_expr(self.tcx.hir_body_owned_by(self.owner).value)
                .is_continue()
                && scan.needed
        })
    }

    fn asm_operand(
        &mut self,
        operand: &InlineAsmOperand<'tcx>,
        exits: &mut AsmExits,
    ) -> Option<String> {
        match operand {
            InlineAsmOperand::In { expr, .. } => {
                let input = self.expr(expr)?;
                exits.inputs.push(input.clone());
                Some(input)
            }
            InlineAsmOperand::Label { block } => {
                let label = self.block(block, None);
                exits.labels.push(label.clone());
                Some(label)
            }
            _ => None,
        }
    }

    /// Keep children in source order. The flow walk visits all inputs before dispatch.
    pub(super) fn asm_children(
        &mut self,
        hir_id: HirId,
        site: &'tcx InlineAsm<'tcx>,
    ) -> Vec<String> {
        if !self.dispatchable(hir_id) {
            return Vec::new();
        }
        let mut exits = AsmExits {
            inputs: Vec::new(),
            labels: Vec::new(),
            noreturn: site.options.contains(InlineAsmOptions::NORETURN),
        };
        let children = site
            .operands
            .iter()
            .filter_map(|(operand, _)| self.asm_operand(operand, &mut exits))
            .collect();
        self.asm_exits.insert(self.id(hir_id), exits);
        children
    }
}
