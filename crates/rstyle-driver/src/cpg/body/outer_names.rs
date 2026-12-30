//! Names of the enclosing function in the body of a closure.

use super::{Builder, HirId};

impl Builder<'_, '_> {
    /// Whether the name is a binding from outside its closure that the closure doesn't
    /// capture. The body has nothing of such a binding, so the name reads nothing. A
    /// pattern that takes no value from a place leaves it out, as `let _ = x.0` does.
    pub(super) fn uncaptured(&self, name: HirId, binding: HirId) -> bool {
        let closure = self.tcx.hir_enclosing_body_owner(name);
        let outer = self
            .tcx
            .upvars_mentioned(closure)
            .is_some_and(|names| names.contains_key(&binding));
        outer
            && self
                .tcx
                .closure_captures(closure)
                .iter()
                .all(|capture| capture.get_root_variable() != binding)
    }
}
