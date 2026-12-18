//! An additional primitive local may select a slot in a fixed local array.
//! Its updates execute in the same private state as the later index reads.

use super::{Cursor, Evaluator, Kind, Node, NodeKind, Symbol, TypeKind};

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn product_slot(&self) -> Option<&'a Symbol> {
        let symbols = &self.facts.body.function.symbols;
        if let [only] = symbols.as_slice() {
            return Some(only);
        }
        if !self.profile.projected_writes.as_ref()?.indexed_compound {
            return None;
        }
        symbols.iter().find(|s| {
            s.ty.as_deref()
                .and_then(|id| self.facts.type_of(id))
                .is_some_and(|ty| ty.kind == TypeKind::Sequence)
        })
    }

    pub(super) fn indexed_cursor(&self, array: &Symbol) -> Option<Cursor<'a>> {
        let function = self.facts.body.function;
        let offset = self.mutable_slot()?;
        let binding = self.facts.body.node(offset.node.as_deref()?).ok()?;
        if array.id == offset.id
            || array.node == offset.node
            || array.ty == offset.ty
            || !matches!(self.kind(binding)?, Kind::Int(n) if !n.signed)
        {
            return None;
        }
        self.index_sites(array, offset)?;
        Cursor::linear(
            function,
            |access| {
                let Ok(node) = self.facts.body.node(&access.node) else {
                    return false;
                };
                if node.kind == NodeKind::IndexAccess || node.ty == array.ty {
                    access.symbol == array.id
                } else {
                    node.ty == offset.ty && access.symbol == offset.id
                }
            },
            || self.projected_places(array, Some(offset)),
        )
    }

    fn index_sites(&self, array: &Symbol, offset: &Symbol) -> Option<()> {
        let function = self.facts.body.function;
        let mut identifiers = 0;
        let mut declarations = 0;
        for node in &function.nodes {
            match node.kind {
                NodeKind::Identifier => {
                    let symbol = if node.ty == array.ty { array } else { offset };
                    self.direct_reference(node, symbol)?;
                    identifiers += 1;
                }
                NodeKind::IndexAccess => {
                    let index = self.facts.body.child(node, 1).ok()?;
                    if index.ty != offset.ty || !matches!(self.kind(node)?, Kind::Int(_)) {
                        return None;
                    }
                }
                NodeKind::LocalDeclaration => declarations += 1,
                NodeKind::ItemDeclaration => return None,
                _ => {}
            }
        }
        (identifiers == function.refs.len() && declarations == 2).then_some(())
    }

    pub(super) fn declare_offset<'s>(
        &mut self,
        statements: &'s [&'a Node],
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<&'s [&'a Node]> {
        if self.facts.body.function.symbols.len() == 1 {
            return Some(statements);
        }
        let (&decl, writes) = statements.split_first()?;
        if decl.kind != NodeKind::LocalDeclaration || decl.children.len() != 2 || writes.is_empty()
        {
            return None;
        }
        self.initialize_local(decl, cursor, depth)?;
        Some(writes)
    }

    pub(super) fn store_kind(&self, update: &Node, target: &Node) -> bool {
        if self.locals.is_empty() {
            update.kind == NodeKind::Assignment
        } else {
            update.kind == NodeKind::CompoundAssignment && target.kind == NodeKind::IndexAccess
        }
    }
}
