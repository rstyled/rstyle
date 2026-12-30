//! Typed, discarded register outputs of empty declarations. The expression
//! remains unsupported. Nothing here models instructions, memory or flags.

use super::Builder;
use rustc_ast::{AsmMacro, InlineAsmTemplatePiece};
use rustc_hir::{Expr, ExprKind, InlineAsm, InlineAsmOperand, InlineAsmRegOrRegClass};
use rustc_target::asm::{AArch64InlineAsmRegClass, InlineAsmArch, InlineAsmReg};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};

impl Builder<'_, '_> {
    pub(super) fn observe_resource_writes(&mut self, expr: &Expr<'_>, id: &str) {
        if let ExprKind::InlineAsm(site) = expr.kind
            && self.lowering.is_none()
            && expr.hir_id.owner.def_id == self.owner
            && !expr.span.is_dummy()
            && !expr.span.from_expansion()
            && let Some(arch) = self.tcx.sess.asm_arch
            && let Some(writes) = outputs(arch, site)
        {
            self.observe(id.to_owned(), "resource_writes", writes);
        }
    }
}

fn empty_declaration(site: &InlineAsm<'_>) -> bool {
    site.asm_macro == AsmMacro::Asm
        && site.options.is_empty()
        && matches!(site.template_strs, [(text, _, _)] if text.as_str().is_empty())
        && site
            .template
            .iter()
            .all(|piece| matches!(piece, InlineAsmTemplatePiece::String(s) if s.is_empty()))
}

#[derive(Default)]
struct Outputs {
    implicit: BTreeSet<String>,
    explicit: BTreeSet<String>,
}

impl Outputs {
    fn insert(&mut self, reg: InlineAsmReg, inferred: bool) -> bool {
        let name = reg.name().into_owned();
        if inferred {
            self.implicit.insert(name)
        } else {
            self.explicit.insert(name)
        }
    }
}

fn outputs(arch: InlineAsmArch, site: &InlineAsm<'_>) -> Option<Value> {
    if !matches!(arch, InlineAsmArch::AArch64 | InlineAsmArch::X86_64) || !empty_declaration(site) {
        return None;
    }
    let mut seen = HashSet::new();
    let mut names = Outputs::default();
    for (operand, _) in site.operands {
        let (reg, inferred) = discarded(arch, *operand)?;
        if conflicts(reg, &seen) || !seen.insert(reg) {
            return None;
        }
        if !names.insert(reg, inferred) {
            return None;
        }
    }
    let Outputs { implicit, explicit } = names;
    implicit
        .is_disjoint(&explicit)
        .then(|| json!({"implicit": implicit, "explicit": explicit}))
}

fn conflicts(reg: InlineAsmReg, seen: &HashSet<InlineAsmReg>) -> bool {
    let mut overlaps = false;
    reg.overlapping_regs(|other| overlaps |= seen.contains(&other));
    overlaps
}

fn discarded(arch: InlineAsmArch, operand: InlineAsmOperand<'_>) -> Option<(InlineAsmReg, bool)> {
    let InlineAsmOperand::Out {
        reg: InlineAsmRegOrRegClass::Reg { reg, source_name },
        late,
        expr: None,
    } = operand
    else {
        return None;
    };
    // Lowering only synthesizes late discarded register outputs. On x86,
    // explicit partial-register writes could alias different canonical names.
    let inferred = source_name.is_none();
    match (arch, reg) {
        (InlineAsmArch::AArch64, InlineAsmReg::AArch64(r))
            if !inferred && r.reg_class() == AArch64InlineAsmRegClass::reg =>
        {
            Some((reg, false))
        }
        (InlineAsmArch::AArch64, InlineAsmReg::AArch64(_))
        | (InlineAsmArch::X86_64, InlineAsmReg::X86(_))
            if inferred && late =>
        {
            Some((reg, true))
        }
        _ => None,
    }
}
