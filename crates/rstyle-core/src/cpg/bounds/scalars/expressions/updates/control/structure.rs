//! Lower from each known continuation back to the first evaluated operand.
//! A scalar loop is accepted only as the tail result, so its escaping payload
//! can never become the result of a different, still-running expression.

use super::{Action, Edge, Evaluator, Kind, Lowering, Node, NodeKind, Program, TypeKind};

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn control_block(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        parent: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        let lower = &mut parent.descend(1)?;
        let output = self.returns_scalar(node);
        if node.kind != NodeKind::Block || node.synthetic || (output && node.label.is_some()) {
            return None;
        }
        if !output && !self.effect_type(node) {
            return None;
        }
        if node.label.is_some() {
            lower.plan.scopes.push(node);
        }
        let entry = self.block_contents(node, next, lower)?;
        if node.label.is_some() {
            lower.plan.scopes.pop()?;
        }
        Some(entry)
    }

    fn block_contents(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        let output = self.returns_scalar(node);
        let join = self.join_control(node, next, lower.plan)?;
        let children = self.facts.body.children(node).ok()?;
        let (&tail, statements) = children.split_last()?;
        let mut entry = self.block_tail(tail, (output, Edge::normal(join)), lower)?;
        for (index, &part) in statements.iter().enumerate().rev() {
            let after = Edge::normal(entry);
            let prefix = index == 0
                || (index == 1
                    && lower.plan.local_sum.is_some()
                    && statements.first()?.kind == NodeKind::LocalDeclaration);
            entry = self.block_statement(part, (after, output && prefix), lower)?;
        }
        Some(entry)
    }

    fn block_statement(
        &self,
        part: &'a Node,
        (after, can_declare): (Edge<'a>, bool),
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        match part.kind {
            NodeKind::ExpressionStatement => self.control_effect(part, after, lower),
            NodeKind::LocalDeclaration if can_declare => self.control_declare(part, after, lower),
            _ => None,
        }
    }

    fn block_tail(
        &self,
        tail: &'a Node,
        (output, next): (bool, Edge<'a>),
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        if output {
            self.typed_control(tail, (true, next), lower)
        } else {
            self.control_effect(tail, next, lower)
        }
    }

    fn returns_scalar(&self, node: &Node) -> bool {
        node.ty.as_ref() == Some(&self.facts.body.function.signature.result)
    }

    fn effect_type(&self, node: &Node) -> bool {
        self.facts
            .ty(node)
            .is_some_and(|ty| matches!(ty.kind, TypeKind::Unit | TypeKind::Bottom))
    }

    fn join_control(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
    ) -> Option<&'a str> {
        let action = if self.facts.ty(node)?.kind == TypeKind::Bottom {
            Action::Divergent
        } else {
            Action::Join
        };
        plan.put(node, action, next)
    }

    fn typed_control(
        &self,
        node: &'a Node,
        (output, next): (bool, Edge<'a>),
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        if output {
            if !self.returns_scalar(node) || node.synthetic {
                return None;
            }
        } else if !self.effect_type(node) {
            return None;
        }
        match node.kind {
            NodeKind::Block => self.control_block(node, next, lower),
            _ if output => self.output_value(node, next, lower),
            _ => self.typed_effect(node, next, lower),
        }
    }

    fn output_value(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        if node.kind == NodeKind::Loop {
            self.repetition(node, next, lower)
        } else if node.kind == NodeKind::Match && self.guards_enabled() {
            self.guarded_match(node, next, lower)
        } else {
            self.eager(node, (Action::Output(node), next), lower)
        }
    }

    fn control_effect(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        parent: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        let lower = &mut parent.descend(1)?;
        if node.synthetic {
            return None;
        }
        if node.kind == NodeKind::ExpressionStatement && node.ty.is_none() {
            return self.effect_statement(node, next, lower);
        }
        if node.kind == NodeKind::Return {
            return self.return_binding(node, lower);
        }
        self.typed_control(node, (false, next), lower)
    }

    fn typed_effect(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        if node.kind == NodeKind::If {
            self.one_arm(node, next, lower)
        } else {
            self.transfer_or_write(node, next, lower)
        }
    }

    fn effect_statement(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        let [id] = node.children.as_slice() else {
            return None;
        };
        let child = self.facts.body.node(id).ok()?;
        if !self.effect_type(child) {
            return None;
        }
        let statement = lower.plan.put(node, Action::Join, next)?;
        self.control_effect(child, Edge::normal(statement), lower)
    }

    fn transfer_or_write(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        match node.kind {
            NodeKind::While | NodeKind::Loop => self.repetition(node, next, lower),
            NodeKind::Break | NodeKind::Continue => self.jump(node, lower),
            NodeKind::Assignment | NodeKind::CompoundAssignment => {
                self.control_write(node, next, lower)
            }
            _ => None,
        }
    }

    fn one_arm(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        let [guard, yes] = node.children.as_slice() else {
            return None;
        };
        let guard = self.facts.body.node(guard).ok()?;
        let yes = self.facts.body.node(yes).ok()?;
        if self.facts.ty(node)?.kind != TypeKind::Unit || !self.effect_type(yes) {
            return None;
        }
        let join = lower.plan.put(node, Action::EndGuard, next)?;
        let body = self.branch_body(yes, Edge::normal(join), lower)?;
        self.guard_edges(guard, (body, node), lower)
    }

    /// A test can perform the only write and leave an empty unit body.
    fn branch_body(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        if !node.children.is_empty() {
            return self.control_block(node, next, lower);
        }
        lower.depth.checked_sub(1)?;
        if node.kind != NodeKind::Block
            || node.synthetic
            || node.label.is_some()
            || !self.guarded_control()
            || self.facts.ty(node)?.kind != TypeKind::Unit
        {
            return None;
        }
        self.join_control(node, next, lower.plan)
    }

    fn repetition(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        parent: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        let lower = &mut parent.descend(1)?;
        let (guard, body) = self.repetition_parts(node, next, lower.plan)?;
        let first = self.loop_body(node, body, lower)?;
        self.loop_head(node, (guard, first), lower)
    }

    fn repetition_parts(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
    ) -> Option<(Option<&'a Node>, &'a Node)> {
        let children = self.facts.body.children(node).ok()?;
        let (guard, body) = match (node.kind, children.as_slice()) {
            (NodeKind::Loop, [body]) => (None, *body),
            (NodeKind::While, [guard, body]) => (Some(*guard), *body),
            (NodeKind::While, [guard, body, suffix]) => {
                plan.omitted += self.while_suffix(&suffix.id)?;
                (Some(*guard), *body)
            }
            _ => return None,
        };
        if !self.effect_type(body)
            || (guard.is_some() && self.facts.ty(node)?.kind != TypeKind::Unit)
        {
            return None;
        }
        self.join_control(node, next, plan)?;
        Some((guard, body))
    }

    fn loop_body(
        &self,
        node: &'a Node,
        body: &'a Node,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        lower.plan.scopes.push(node);
        let repeat = Edge::repeat(node, "normal");
        let first = self.branch_body(body, repeat, lower)?;
        lower.plan.scopes.pop()?;
        Some(first)
    }

    fn loop_head(
        &self,
        node: &'a Node,
        (guard, first): (Option<&'a Node>, &'a str),
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        let head = match guard {
            Some(test) => self.guard_edges(test, (first, node), lower)?,
            None => first,
        };
        lower.plan.heads.insert(&node.id, head);
        Some(head)
    }

    fn guard_edges(
        &self,
        guard: &'a Node,
        (body, owner): (&'a str, &'a Node),
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        if self.kind(guard)? != Kind::Bool {
            return None;
        }
        let yes = Edge {
            target: body,
            kind: "true",
            role: None,
        };
        let no = Edge {
            target: &owner.id,
            kind: "false",
            role: (owner.kind == NodeKind::While).then_some("loop_exit"),
        };
        if lower.plan.tuple_return.is_some() {
            self.tuple_test(guard, (yes, no), lower)
        } else if self.guarded_control() {
            self.guard_chain(guard, (yes, no), lower)
        } else {
            self.eager(guard, (Action::Branch(guard, yes), no), lower)
        }
    }

    fn jump(&self, node: &'a Node, lower: &mut Lowering<'_, 'a>) -> Option<&'a str> {
        if self.facts.ty(node)?.kind != TypeKind::Bottom {
            return None;
        }
        let (owner, edge) = lower.plan.transfer(node)?;
        let jump = lower.plan.put(node, Action::Join, edge)?;
        match (node.kind, node.children.as_slice()) {
            (NodeKind::Continue, []) => Some(jump),
            (NodeKind::Break, []) if self.facts.ty(owner)?.kind == TypeKind::Unit => Some(jump),
            (NodeKind::Break, [id]) if self.returns_scalar(owner) => {
                let value = self.facts.body.node(id).ok()?;
                if value.ty != owner.ty {
                    return None;
                }
                self.eager(value, (Action::Output(value), Edge::normal(jump)), lower)
            }
            _ => None,
        }
    }

    fn control_declare(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        if node.synthetic || !lower.plan.scopes.is_empty() {
            return None;
        }
        if self.conditional_binding(node) {
            return self.branch_declaration(node, next, lower);
        }
        if node.children.len() != 2 {
            return None;
        }
        if lower
            .plan
            .local_sum
            .is_some_and(|slot| slot.declaration.id == node.id)
        {
            return self.sum_declaration(node, next, lower);
        }
        self.primitive_declaration(node, next, lower)
    }

    fn primitive_declaration(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        let (binding, initial) = self.local_inputs(node)?;
        let bind = lower
            .plan
            .put(binding, Action::Declare(binding, initial), next)?;
        let declare = lower.plan.put(node, Action::Join, Edge::normal(bind))?;
        self.eager(initial, (Action::Join, Edge::normal(declare)), lower)
    }

    pub(super) fn control_write(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        if let Some(slot) = lower.plan.local_sum
            && self.facts.local(self.facts.body.child(node, 0).ok()?)? == slot.symbol.id
        {
            return self.sum_replacement(node, next, lower);
        }
        self.primitive_write(node, next, lower)
    }

    fn primitive_write(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        let (place, rhs, _) = self.write_inputs(node)?;
        if place.synthetic || !matches!(self.kind(place)?, Kind::Int(_) | Kind::Bool) {
            return None;
        }
        if node.kind == NodeKind::CompoundAssignment
            && !matches!(self.operator(node)?, "add" | "sub" | "mul")
        {
            return None;
        }
        let store = lower
            .plan
            .put(node, Action::Assign(node, place, rhs), next)?;
        let write = lower.plan.put(place, Action::Join, Edge::normal(store))?;
        self.eager(rhs, (Action::Join, Edge::normal(write)), lower)
    }

    /// Each operand tree is effect free and eager, so its exact value can be
    /// computed at completion without retaining any per-visit intermediates.
    pub(super) fn eager(
        &self,
        node: &'a Node,
        action: (Action<'a>, Edge<'a>),
        parent: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        let lower = &mut parent.descend(1)?;
        if !matches!(self.kind(node)?, Kind::Int(_) | Kind::Bool) {
            return None;
        }
        let mut entry = lower.plan.put(node, action.0, action.1)?;
        match (node.kind, node.children.len()) {
            (NodeKind::Literal | NodeKind::Identifier, 0) => {}
            (NodeKind::Operator, 2)
                if matches!(
                    self.operator(node)?,
                    "add" | "sub" | "mul" | "eq" | "ne" | "lt" | "le" | "gt" | "ge"
                ) =>
            {
                for id in node.children.iter().rev() {
                    let arg = self.facts.body.node(id).ok()?;
                    entry = self.eager(arg, (Action::Join, Edge::normal(entry)), lower)?;
                }
            }
            _ => return None,
        }
        Some(entry)
    }
}
