//! Which part of its argument each name of a destructuring parameter takes. The
//! parameter record lists the names its pattern binds but not where each comes from,
//! and two fields of one type can't be told apart by types alone.

use super::{Builder, HirId, Pat, PatKind};
use rustc_hir::{ByRef, DotDotPos};
use rustc_middle::ty;
use serde_json::{Value, json};

/// Field positions from the argument to the part a name takes.
type Path = Vec<usize>;

/// Each name of a pattern with the path to its part, in written order.
type Parts = Vec<(HirId, Path)>;

impl<'tcx> Builder<'_, 'tcx> {
    /// Attach positional evidence at a body node, because the signature's pattern
    /// IDs have no nodes of their own. The receiver is separate from the parameters.
    pub fn observe_parameters(
        &mut self,
        root: &str,
        body: &'tcx rustc_hir::Body<'tcx>,
        has_self: bool,
    ) {
        let params = &body.params[usize::from(has_self)..];
        let nested =
            |pat: &Pat<'_>| !matches!(pat.kind, PatKind::Wild | PatKind::Binding(_, _, _, None));
        if !params.iter().any(|p| nested(p.pat)) {
            return;
        }
        let each = params
            .iter()
            .map(|p| Some((self.id(p.pat.hir_id), self.parameter_parts(p.pat)?)));
        if let Some(all) = each.collect::<Option<serde_json::Map<String, Value>>>()
            && params
                .iter()
                .any(|p| nested(p.pat) && all[&self.id(p.pat.hir_id)] != json!([]))
        {
            self.observe(root.to_owned(), "parameter_parts", Value::Object(all));
        }
    }

    /// State every by-value binding, including simple names alongside
    /// destructuring patterns. Reject the whole group if a part is uncertain.
    fn parameter_parts(&self, pat: &'tcx Pat<'tcx>) -> Option<Value> {
        let parts = self.parts(pat, &[])?;
        let rows = parts
            .into_iter()
            .map(|(id, path)| json!({"symbol": self.symbol_id(id), "path": path}));
        Some(Value::Array(rows.collect()))
    }

    fn parts(&self, pat: &'tcx Pat<'tcx>, path: &[usize]) -> Option<Parts> {
        // Bound work for deeply nested source patterns, including nested binders.
        if path.len() > 32 {
            return None;
        }
        let adjusted = self
            .typeck
            .pat_adjustments()
            .get(pat.hir_id)
            .is_some_and(|adjustments| !adjustments.is_empty());
        if adjusted || pat.span.from_expansion() {
            return None;
        }
        match pat.kind {
            PatKind::Wild => Some(Parts::new()),
            PatKind::Binding(_, id, _, sub) => {
                let mode = self.typeck.pat_binding_modes().get(id)?;
                (mode.0 == ByRef::No).then_some(())?;
                let below = match sub {
                    Some(sub) if matches!(sub.kind, PatKind::Binding(..)) => return None,
                    Some(sub) => self.parts(sub, path)?,
                    None => Parts::new(),
                };
                Some(std::iter::once((id, path.to_vec())).chain(below).collect())
            }
            PatKind::Tuple(items, rest) => {
                let arity = self.typeck.pat_ty(pat).opt_tuple_fields()?.len();
                self.positional(items, (rest, arity), path)
            }
            PatKind::TupleStruct(_, items, rest) => {
                let arity = self.product(pat)?.fields.len();
                self.positional(items, (rest, arity), path)
            }
            PatKind::Struct(_, fields, _) => {
                self.product(pat)?;
                let each = fields.iter().map(|field| {
                    let index = self.typeck.opt_field_index(field.hir_id)?;
                    self.parts(field.pat, &[path, &[index.as_usize()]].concat())
                });
                each.collect::<Option<Vec<_>>>().map(|all| all.concat())
            }
            _ => None,
        }
    }

    /// The one variant of the struct a pattern matches.
    fn product(&self, pat: &Pat<'tcx>) -> Option<&'tcx ty::VariantDef> {
        let adt = self.typeck.pat_ty(pat).ty_adt_def()?;
        adt.is_struct().then(|| adt.non_enum_variant())
    }

    /// Items written before a `..` take the first positions, and those after it the last.
    fn positional(
        &self,
        items: &'tcx [Pat<'tcx>],
        (rest, arity): (DotDotPos, usize),
        path: &[usize],
    ) -> Option<Parts> {
        let (gap, skipped) = omitted(items.len(), arity, rest.as_opt_usize())?;
        let each = items.iter().enumerate().map(|(at, item)| {
            let index = if at < gap { at } else { at + skipped };
            self.parts(item, &[path, &[index]].concat())
        });
        each.collect::<Option<Vec<_>>>().map(|all| all.concat())
    }
}

/// The position and width of the omitted range. Without a rest pattern
/// every item must be accounted for.
fn omitted(written: usize, arity: usize, rest: Option<usize>) -> Option<(usize, usize)> {
    let skipped = arity.checked_sub(written)?;
    let gap = match rest {
        Some(at) if at <= written => at,
        None if skipped == 0 => written,
        _ => return None,
    };
    Some((gap, skipped))
}

#[cfg(test)]
mod tests {
    use super::omitted;

    #[test]
    fn only_a_rest_pattern_can_skip_parts_of_a_tuple() {
        assert_eq!(omitted(2, 2, None), Some((2, 0)));
        for at in 0..=2 {
            assert_eq!(omitted(2, 5, Some(at)), Some((at, 3)));
        }
        assert_eq!(omitted(2, 5, None), None);
        assert_eq!(omitted(2, 5, Some(3)), None);
        assert_eq!(omitted(2, 1, Some(1)), None);
    }
}
