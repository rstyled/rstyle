//! Lower from each known continuation back to the first evaluated operand.
//! A scalar loop is accepted only as the tail result, so its escaping payload
//! can never become the result of a different, still-running expression.

use super::{Action, Edge, Evaluator, Kind, Node, NodeKind, Program, TypeKind};

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn control_block(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let depth = depth.checked_sub(1)?;
        let output = self.returns_scalar(node);
        if node.kind != NodeKind::Block || node.synthetic || (output && node.label.is_some()) {
            return None;
        }
        if !output && !self.effect_type(node) {
            return None;
        }
        if node.label.is_some() {
            plan.scopes.push(node);
        }
        let entry = self.block_contents(node, next, plan, depth)?;
        if node.label.is_some() {
            plan.scopes.pop()?;
        }
        Some(entry)
    }

    fn block_contents(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let output = self.returns_scalar(node);
        let join = self.join_control(node, next, plan)?;
        let children = self.facts.body.children(node).ok()?;
        let (&tail, statements) = children.split_last()?;
        let mut entry = self.block_tail(tail, (output, Edge::normal(join)), plan, depth)?;
        for (index, &part) in statements.iter().enumerate().rev() {
            let after = Edge::normal(entry);
            let prefix = index == 0
                || (index == 1
                    && plan.local_sum.is_some()
                    && statements.first()?.kind == NodeKind::LocalDeclaration);
            entry = self.block_statement(part, (after, output && prefix), plan, depth)?;
        }
        Some(entry)
    }

    fn block_statement(
        &self,
        part: &'a Node,
        (after, can_declare): (Edge<'a>, bool),
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        match part.kind {
            NodeKind::ExpressionStatement => self.control_effect(part, after, plan, depth),
            NodeKind::LocalDeclaration if can_declare => {
                self.control_declare(part, after, plan, depth)
            }
            _ => None,
        }
    }

    fn block_tail(
        &self,
        tail: &'a Node,
        (output, next): (bool, Edge<'a>),
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        if output {
            self.output_tail(tail, next, plan, depth)
        } else {
            self.control_effect(tail, next, plan, depth)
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

    fn output_tail(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        if !self.returns_scalar(node) || node.synthetic {
            return None;
        }
        match node.kind {
            NodeKind::Block => self.control_block(node, next, plan, depth),
            NodeKind::Loop => self.repetition(node, next, plan, depth),
            _ => self.output_value(node, next, plan, depth),
        }
    }

    fn output_value(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        if node.kind == NodeKind::Match && self.guards_enabled() {
            self.guarded_match(node, next, plan, depth)
        } else {
            self.eager(node, (Action::Output(node), next), plan, depth)
        }
    }

    fn control_effect(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let depth = depth.checked_sub(1)?;
        if node.synthetic {
            return None;
        }
        if node.kind == NodeKind::ExpressionStatement && node.ty.is_none() {
            return self.effect_statement(node, next, plan, depth);
        }
        if node.kind == NodeKind::Return {
            return self.return_binding(node, plan, depth);
        }
        self.typed_effect(node, next, plan, depth)
    }

    fn typed_effect(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        if !self.effect_type(node) {
            return None;
        }
        match node.kind {
            NodeKind::Block => self.control_block(node, next, plan, depth),
            NodeKind::If => self.one_arm(node, next, plan, depth),
            _ => self.transfer_or_write(node, next, plan, depth),
        }
    }

    fn effect_statement(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let [id] = node.children.as_slice() else {
            return None;
        };
        let child = self.facts.body.node(id).ok()?;
        if !self.effect_type(child) {
            return None;
        }
        let statement = plan.put(node, Action::Join, next)?;
        self.control_effect(child, Edge::normal(statement), plan, depth)
    }

    fn transfer_or_write(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        match node.kind {
            NodeKind::While | NodeKind::Loop => self.repetition(node, next, plan, depth),
            NodeKind::Break | NodeKind::Continue => self.jump(node, plan, depth),
            NodeKind::Assignment | NodeKind::CompoundAssignment => {
                self.control_write(node, next, plan, depth)
            }
            _ => None,
        }
    }

    fn one_arm(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let [guard, yes] = node.children.as_slice() else {
            return None;
        };
        let guard = self.facts.body.node(guard).ok()?;
        let yes = self.facts.body.node(yes).ok()?;
        if self.facts.ty(node)?.kind != TypeKind::Unit || !self.effect_type(yes) {
            return None;
        }
        let join = plan.put(node, Action::EndGuard, next)?;
        let body = self.branch_body(yes, Edge::normal(join), plan, depth)?;
        self.guard_edges(guard, (body, node), plan, depth)
    }

    /// A test can perform the only write and leave an empty unit body.
    fn branch_body(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        if !node.children.is_empty() {
            return self.control_block(node, next, plan, depth);
        }
        depth.checked_sub(1)?;
        if node.kind != NodeKind::Block
            || node.synthetic
            || node.label.is_some()
            || !self.guarded_control()
            || self.facts.ty(node)?.kind != TypeKind::Unit
        {
            return None;
        }
        self.join_control(node, next, plan)
    }

    fn repetition(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let depth = depth.checked_sub(1)?;
        let (guard, body) = self.repetition_parts(node, next, plan)?;
        let first = self.loop_body(node, body, plan, depth)?;
        self.loop_head(node, (guard, first), plan, depth)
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
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        plan.scopes.push(node);
        let repeat = Edge::repeat(node, "normal");
        let first = self.branch_body(body, repeat, plan, depth)?;
        plan.scopes.pop()?;
        Some(first)
    }

    fn loop_head(
        &self,
        node: &'a Node,
        (guard, first): (Option<&'a Node>, &'a str),
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let head = match guard {
            Some(test) => self.guard_edges(test, (first, node), plan, depth)?,
            None => first,
        };
        plan.heads.insert(&node.id, head);
        Some(head)
    }

    fn guard_edges(
        &self,
        guard: &'a Node,
        (body, owner): (&'a str, &'a Node),
        plan: &mut Program<'a>,
        depth: usize,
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
        if plan.tuple_return.is_some() {
            self.tuple_test(guard, (yes, no), plan, depth)
        } else if self.guarded_control() {
            self.guard_chain(guard, (yes, no), plan, depth)
        } else {
            self.eager(guard, (Action::Branch(guard, yes), no), plan, depth)
        }
    }

    fn jump(&self, node: &'a Node, plan: &mut Program<'a>, depth: usize) -> Option<&'a str> {
        if self.facts.ty(node)?.kind != TypeKind::Bottom {
            return None;
        }
        let (owner, edge) = plan.transfer(node)?;
        let jump = plan.put(node, Action::Join, edge)?;
        match (node.kind, node.children.as_slice()) {
            (NodeKind::Continue, []) => Some(jump),
            (NodeKind::Break, []) if self.facts.ty(owner)?.kind == TypeKind::Unit => Some(jump),
            (NodeKind::Break, [id]) if self.returns_scalar(owner) => {
                let value = self.facts.body.node(id).ok()?;
                if value.ty != owner.ty {
                    return None;
                }
                self.eager(
                    value,
                    (Action::Output(value), Edge::normal(jump)),
                    plan,
                    depth,
                )
            }
            _ => None,
        }
    }

    fn control_declare(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        if node.synthetic || !plan.scopes.is_empty() {
            return None;
        }
        if self.conditional_binding(node) {
            return self.branch_declaration(node, next, plan, depth);
        }
        if node.children.len() != 2 {
            return None;
        }
        if plan
            .local_sum
            .is_some_and(|slot| slot.declaration.id == node.id)
        {
            return self.sum_declaration(node, next, plan, depth);
        }
        self.primitive_declaration(node, next, plan, depth)
    }

    fn primitive_declaration(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let (binding, initial) = self.local_inputs(node)?;
        let bind = plan.put(binding, Action::Declare(binding, initial), next)?;
        let declare = plan.put(node, Action::Join, Edge::normal(bind))?;
        self.eager(initial, (Action::Join, Edge::normal(declare)), plan, depth)
    }

    pub(super) fn control_write(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        if let Some(slot) = plan.local_sum
            && self.facts.local(self.facts.body.child(node, 0).ok()?)? == slot.symbol.id
        {
            return self.sum_replacement(node, next, plan, depth);
        }
        self.primitive_write(node, next, plan, depth)
    }

    fn primitive_write(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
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
        let store = plan.put(node, Action::Assign(node, place, rhs), next)?;
        let write = plan.put(place, Action::Join, Edge::normal(store))?;
        self.eager(rhs, (Action::Join, Edge::normal(write)), plan, depth)
    }

    /// Each operand tree is effect free and eager, so its exact value can be
    /// computed at completion without retaining any per-visit intermediates.
    pub(super) fn eager(
        &self,
        node: &'a Node,
        action: (Action<'a>, Edge<'a>),
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let depth = depth.checked_sub(1)?;
        if !matches!(self.kind(node)?, Kind::Int(_) | Kind::Bool) {
            return None;
        }
        let mut entry = plan.put(node, action.0, action.1)?;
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
                    entry = self.eager(arg, (Action::Join, Edge::normal(entry)), plan, depth)?;
                }
            }
            _ => return None,
        }
        Some(entry)
    }
}
