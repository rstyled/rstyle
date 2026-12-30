//! Recover the compiler's flat, positional destructuring assignments. Each
//! generated statement must read the temporary for this exact source slot.

use super::{
    Block, Builder, Expr, ExprKind, HirId, Pat, PatKind, Span, Stmt, StmtKind, assigned_place,
};
use serde_json::{Value, json};

enum Slot<'a> {
    Single(&'a Pat<'a>, &'a Expr<'a>),
    Rest(Option<&'a Pat<'a>>, &'a [Expr<'a>]),
}

// The tuple gap has no pattern node. A slice gap has its own wildcard,
// including when no input is omitted. Ordinary underscores consume one.
fn slots<'a>(pat: &'a Pat<'a>, rhs: &'a Expr<'a>) -> Option<Vec<Slot<'a>>> {
    let (prefix, gap, suffix, values) = match (pat.kind, rhs.kind) {
        (PatKind::Tuple(items, rest), ExprKind::Tup(values)) => {
            let index = rest.as_opt_usize();
            let i = index.unwrap_or(items.len());
            (
                items.get(..i)?,
                index.map(|_| None),
                items.get(i..)?,
                values,
            )
        }
        (PatKind::Slice(before, middle, after), ExprKind::Array(values)) => {
            if middle.is_some_and(|p| !matches!(p.kind, PatKind::Wild)) {
                return None;
            }
            (before, middle.map(Some), after, values)
        }
        _ => return None,
    };
    let end = values.len().checked_sub(suffix.len())?;
    let skipped = values.get(prefix.len()..end)?;
    let mut parts = Vec::new();
    for (pat, value) in prefix.iter().zip(values) {
        parts.push(Slot::Single(pat, value));
    }
    if let Some(marker) = gap {
        parts.push(Slot::Rest(marker, skipped));
    } else if !skipped.is_empty() {
        return None;
    }
    for (pat, value) in suffix.iter().zip(values.get(end..)?) {
        parts.push(Slot::Single(pat, value));
    }
    Some(parts)
}

impl<'tcx> Builder<'_, 'tcx> {
    fn linked_id(&self, hir_id: HirId, span: Span) -> Option<String> {
        (hir_id.owner.def_id == self.owner
            && self.emitted.contains(&hir_id)
            && !span.is_dummy()
            && !span.from_expansion())
        .then(|| self.id(hir_id))
    }

    pub(super) fn assignment_links(&self, block: &'tcx Block<'tcx>) -> Option<Value> {
        let (first, rest) = block.stmts.split_first()?;
        let StmtKind::Let(local) = first.kind else {
            return None;
        };
        if self.lowering.is_some() || block.expr.is_some() || rest.is_empty() {
            return None;
        }
        let rhs = local.init?;
        self.linked_id(local.hir_id, local.span)?;
        self.linked_id(local.pat.hir_id, local.pat.span)?;
        self.linked_id(rhs.hir_id, rhs.span)?;
        let mut statements = rest.iter();
        let mut links = Vec::new();
        for slot in slots(local.pat, rhs)? {
            links.push(match slot {
                Slot::Rest(marker, values) => self.omitted_inputs(marker, values)?,
                Slot::Single(pat, value) => {
                    let input = self.linked_id(value.hir_id, value.span)?;
                    if matches!(pat.kind, PatKind::Wild) {
                        let discard = self.linked_id(pat.hir_id, pat.span)?;
                        json!({"input":input, "discard":discard})
                    } else {
                        self.transfer(input, pat, statements.next()?)?
                    }
                }
            });
        }
        statements.next().is_none().then_some(Value::Array(links))
    }

    fn omitted_inputs(&self, pat: Option<&Pat<'_>>, values: &[Expr<'_>]) -> Option<Value> {
        let marker = match pat {
            Some(p) => Some(self.linked_id(p.hir_id, p.span)?),
            None => None,
        };
        let inputs: Option<Vec<_>> = values
            .iter()
            .map(|v| self.linked_id(v.hir_id, v.span))
            .collect();
        Some(json!({"rest":marker, "omitted":inputs?}))
    }

    fn transfer(&self, input: String, pat: &Pat<'_>, stmt: &'tcx Stmt<'tcx>) -> Option<Value> {
        let PatKind::Binding(_, binding, _, None) = pat.kind else {
            return None;
        };
        let (resolved, place) = assigned_place(stmt)?;
        if pat.hir_id != binding || resolved != binding {
            return None;
        }
        let (StmtKind::Semi(assign) | StmtKind::Expr(assign)) = stmt.kind else {
            return None;
        };
        let ExprKind::Assign(_, read, _) = assign.kind else {
            return None;
        };
        let target = self.linked_id(place.hir_id, place.span)?;
        let binding = self.linked_id(binding, pat.span)?;
        let read = self.linked_id(read.hir_id, read.span)?;
        let assignment = self.linked_id(assign.hir_id, assign.span)?;
        let statement = self.linked_id(stmt.hir_id, stmt.span)?;
        Some(json!({"input":input, "target":target, "binding":binding,
                    "read":read, "assignment":assignment, "statement":statement}))
    }
}
