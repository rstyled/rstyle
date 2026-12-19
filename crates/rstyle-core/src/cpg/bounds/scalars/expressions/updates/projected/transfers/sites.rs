use super::{Evaluator, NodeKind};
use crate::cpg::model::Access;
use std::collections::BTreeSet;

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn transfer_access(&self, access: &Access) -> Option<()> {
        let node = self.facts.body.node(&access.node).ok()?;
        let symbol = self.facts.body.symbol(&access.symbol).ok()?;
        match node.kind {
            NodeKind::PatternBinding => (symbol.node.as_ref()? == &node.id).then_some(()),
            NodeKind::Identifier => self.direct_reference(node, symbol),
            NodeKind::IndexAccess => {
                let base = self.facts.body.child(node, 0).ok()?;
                self.direct_reference(base, symbol)
            }
            _ => None,
        }
    }

    pub(super) fn transfer_sites(&self) -> Option<usize> {
        let f = self.facts.body.function;
        let mut bindings = BTreeSet::new();
        for symbol in &f.symbols {
            let pat = self.facts.body.node(symbol.node.as_deref()?).ok()?;
            if symbol.kind != "local"
                || symbol.scope.is_empty()
                || symbol.scope != f.symbols.first()?.scope
                || (pat.synthetic && symbol.mutable)
                || (pat.synthetic && symbol.declared.is_some() && pat.span != symbol.declared)
                || pat.kind != NodeKind::PatternBinding
                || !pat.children.is_empty()
                || pat.binding_mode.as_deref()? != "value"
                || pat.ty.as_ref()? != symbol.ty.as_ref()?
                || !bindings.insert(&pat.id)
            {
                return None;
            }
        }
        self.source_sites(bindings)
    }

    fn source_sites(&self, mut bindings: BTreeSet<&'a String>) -> Option<usize> {
        let f = self.facts.body.function;
        let [exit] = f.cfg.exits.as_slice() else {
            return None;
        };
        let mut hidden = BTreeSet::new();
        let mut refs = 0;
        for node in &f.nodes {
            let span = node.span.as_ref()?;
            self.facts.sources.between(span, span).ok()?;
            if node.id == f.cfg.entry
                || node.id == exit.id
                || span.start >= span.end
                || node.kind == NodeKind::ItemDeclaration
                || !self.plain_node(node)
                || node.member.is_some()
                || node.members.is_some()
                || node.member_index.is_some()
            {
                return None;
            }
            if node.synthetic {
                hidden.insert(&node.id);
            }
            if node.kind == NodeKind::Identifier {
                let symbol = self.facts.body.symbol(self.facts.local(node)?).ok()?;
                self.direct_reference(node, symbol)?;
                refs += 1;
            }
            if node.kind == NodeKind::PatternBinding && !bindings.remove(&node.id) {
                return None;
            }
        }
        let live = f
            .cfg
            .edges
            .iter()
            .all(|e| !hidden.contains(&e.source) && !hidden.contains(&e.target));
        (live && bindings.is_empty() && refs == f.refs.len()).then_some(hidden.len())
    }
}
