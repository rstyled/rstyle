//! A discarded value still evaluates its operands. Execute every prefix
//! statement against the same primitive binding, including when a runtime
//! repetition produces no elements. Publish only the enclosing block result.

use super::{BTreeSet, Cursor, Evaluator, Kind, LIMIT, Node, NodeKind, Symbol, TypeKind};

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn discard_inputs(&self, root: &Node, symbol: &Symbol) -> Option<()> {
        let roles = self.profile.discarded_aggregates.as_ref()?;
        let function = self.facts.body.function;
        self.closed_aggregate(root, &roles.modifiers)?;
        if function.refs.len() > LIMIT {
            return None;
        }
        let mut places = BTreeSet::new();
        if !function.places.iter().all(|place| places.insert(&place.id)) {
            return None;
        }
        for node in &function.nodes {
            if node.members.is_some()
                || (node.kind != NodeKind::FieldAccess
                    && (node.member.is_some() || node.member_index.is_some()))
                || (node.kind == NodeKind::Operator && matches!(self.operator(node)?, "and" | "or"))
            {
                return None;
            }
        }
        self.symbol_sites(function, symbol)
    }

    pub(super) fn discard_aggregate(
        &mut self,
        declaration: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<()> {
        let pattern = self.facts.body.child(declaration, 0).ok()?;
        let initial = self.facts.body.child(declaration, 1).ok()?;
        if pattern.kind != NodeKind::PatternWildcard
            || !pattern.children.is_empty()
            || pattern.ty != declaration.ty
            || pattern.ty != initial.ty
        {
            return None;
        }
        self.aggregate_effect(initial, cursor, depth)?;
        cursor.visit(declaration, None)?;
        cursor.visit(pattern, None)
    }

    fn aggregate_effect(
        &mut self,
        initial: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<()> {
        let [id] = initial.children.as_slice() else {
            return None;
        };
        let block = self.facts.body.node(id).ok()?;
        let (last, statements) = block.children.split_last()?;
        let tail = self.facts.body.node(last).ok()?;
        if block.kind != NodeKind::Block || block.ty != tail.ty || statements.is_empty() {
            return None;
        }
        let depth = depth.checked_sub(1)?;
        for id in statements {
            let statement = self.facts.body.node(id).ok()?;
            if statement.kind != NodeKind::ExpressionStatement {
                return None;
            }
            self.run_statement(statement, cursor, depth)?;
        }
        self.discard_tail(initial, tail, cursor, depth)?;
        for step in [block, initial] {
            cursor.visit(step, None)?;
        }
        Some(())
    }

    fn discard_tail(
        &self,
        initial: &'a Node,
        tail: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<()> {
        match initial.kind {
            NodeKind::Array => {
                let roles = self.profile.discarded_aggregates.as_ref()?;
                let ty = self.facts.ty(initial)?;
                if !self.profile.projections.contains("array_repeat")
                    || roles.runtime_repeat.is_empty()
                    || initial.original_kind != roles.runtime_repeat
                    || ty.kind != TypeKind::Sequence
                    || !ty.modifiers.is_empty()
                    || ty.definition.is_some()
                    || ty.fixed != Some(true)
                    || ty.length.is_none()
                    || ty.element.as_ref()? != tail.ty.as_ref()?
                {
                    return None;
                }
                self.discard_operand(tail, cursor, depth)?;
            }
            NodeKind::FieldAccess if self.profile.projections.contains("tuple_field") => {
                self.discard_tuple(initial, tail, cursor, depth)?;
            }
            _ => return None,
        }
        Some(())
    }

    fn discard_tuple(
        &self,
        read: &'a Node,
        tuple: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<()> {
        let ty = self.facts.ty(tuple)?;
        let items = ty.items.as_deref()?;
        let index = read.member_index?;
        if tuple.kind != NodeKind::Tuple
            || ty.kind != TypeKind::Tuple
            || !ty.modifiers.is_empty()
            || ty.definition.is_some()
            || tuple.children.len() != items.len()
            || read.member.as_ref()? != &index.to_string()
            || items.get(usize::try_from(index).ok()?)? != read.ty.as_ref()?
        {
            return None;
        }
        for (id, expected) in tuple.children.iter().zip(items) {
            let part = self.facts.body.node(id).ok()?;
            if part.ty.as_ref()? != expected {
                return None;
            }
            self.discard_operand(part, cursor, depth)?;
        }
        cursor.visit(tuple, None)
    }

    fn discard_operand(&self, part: &'a Node, cursor: &mut Cursor<'a>, depth: usize) -> Option<()> {
        let ty = self.facts.ty(part)?;
        if !matches!(self.kind(part)?, Kind::Int(_) | Kind::Bool)
            || ty.definition.is_some()
            || !ty.modifiers.is_empty()
        {
            return None;
        }
        self.operand(part, cursor, depth)?;
        Some(())
    }
}
