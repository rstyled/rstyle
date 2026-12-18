//! Guarded bindings are transient. A false edge forgets them but preserves any
//! earlier write to the enclosing primitive local. A new iteration rebinds.
mod arms;
mod storage;

use super::{Action, Edge, Evaluator, Kind, Node, NodeKind, Program};

type Outcomes<'a> = (Edge<'a>, Edge<'a>);

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn guards_enabled(&self) -> bool {
        self.profile.ordered_patterns
            && self.profile.local_bindings
            && self.profile.constructors.is_some()
            && self
                .profile
                .structured_control
                .as_ref()
                .is_some_and(|c| c.guarded_patterns)
    }

    pub(super) fn guarded_control(&self) -> bool {
        self.guards_enabled()
            && self
                .facts
                .body
                .function
                .nodes
                .iter()
                .any(|n| matches!(n.kind, NodeKind::MatchGuard | NodeKind::PatternCondition))
    }

    pub(super) fn leave_guards(&mut self) {
        for symbol in &self.facts.body.function.symbols {
            if !symbol.mutable
                && let Some(site) = &symbol.node
            {
                self.locals.remove(site);
            }
        }
    }

    /// A conjunction branches at its operands. It has no extra CFG vertex.
    pub(super) fn guard_chain(
        &self,
        node: &'a Node,
        (yes, no): Outcomes<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let depth = depth.checked_sub(1)?;
        if self.kind(node)? != Kind::Bool {
            return None;
        }
        match (node.kind, node.children.as_slice()) {
            (NodeKind::Operator, [left, right]) if self.operator(node)? == "and" => {
                self.conjunction((left, right), (yes, no), plan, depth)
            }
            (NodeKind::PatternCondition, [_, _]) => {
                self.guard_condition(node, (yes, no), plan, depth)
            }
            _ => self.guard_test(node, (yes, no), plan, depth),
        }
    }

    fn conjunction(
        &self,
        (left, right): (&str, &str),
        (yes, no): Outcomes<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let left = self.facts.body.node(left).ok()?;
        let right = self.facts.body.node(right).ok()?;
        if left.ty != right.ty {
            return None;
        }
        plan.omitted += 1;
        let target = self.guard_chain(right, (yes, no), plan, depth)?;
        self.guard_chain(left, (Edge { target, ..yes }, no), plan, depth)
    }

    fn guard_condition(
        &self,
        node: &'a Node,
        (yes, no): Outcomes<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let pattern = self.facts.body.child(node, 0).ok()?;
        let subject = self.facts.body.child(node, 1).ok()?;
        let stored = plan.local_sum.filter(|slot| slot.condition.id == node.id);
        let (binding, value) = match stored {
            Some(slot) => (slot.binding, None),
            None => self.constructor_inputs(pattern, subject)?,
        };
        let target = self.binding_entry(pattern, binding, yes.target, plan)?;
        let yes = Edge { target, ..yes };
        let action = match stored {
            Some(_) => Action::ReadSum(binding, yes),
            None => Action::Pattern(binding, value, yes),
        };
        let test = plan.put(node, action, no)?;
        self.sum_input(subject, (Action::Join, Edge::normal(test)), plan, depth)
    }

    fn guard_test(
        &self,
        node: &'a Node,
        (yes, no): Outcomes<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        if node.kind == NodeKind::Block {
            self.guard_block(node, (yes, no), plan, depth)
        } else {
            self.eager(node, (Action::Branch(node, yes), no), plan, depth)
        }
    }

    fn guard_block(
        &self,
        node: &'a Node,
        (yes, no): Outcomes<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let [statement, tail] = node.children.as_slice() else {
            return None;
        };
        let statement = self.facts.body.node(statement).ok()?;
        let tail = self.facts.body.node(tail).ok()?;
        if statement.kind != NodeKind::ExpressionStatement
            || statement.synthetic
            || statement.ty.is_some()
            || statement.children.len() != 1
            || tail.ty != node.ty
        {
            return None;
        }
        let branch = plan.put(node, Action::Branch(tail, yes), no)?;
        let tail = self.eager(tail, (Action::Join, Edge::normal(branch)), plan, depth)?;
        self.guard_write(statement, Edge::normal(tail), plan, depth)
    }

    fn guard_write(
        &self,
        statement: &'a Node,
        next: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let update = self.facts.body.child(statement, 0).ok()?;
        if update.synthetic {
            return None;
        }
        let finish = plan.put(statement, Action::Join, next)?;
        self.control_write(update, Edge::normal(finish), plan, depth)
    }

    /// The compiler has certified the constructor identity, payload and arity.
    /// Visit its operand even when the binding's value is unused in the body.
    pub(super) fn sum_input(
        &self,
        subject: &'a Node,
        operation: (Action<'a>, Edge<'a>),
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let done = plan.put(subject, operation.0, operation.1)?;
        match (subject.kind, subject.children.as_slice()) {
            (NodeKind::Identifier, []) => Some(done),
            (NodeKind::Call, [name, input]) => {
                let name = self.facts.body.node(name).ok()?;
                let input = self.facts.body.node(input).ok()?;
                let arg = self.eager(input, (Action::Join, Edge::normal(done)), plan, depth)?;
                plan.put(name, Action::Join, Edge::normal(arg))
            }
            _ => None,
        }
    }

    fn binding_entry(
        &self,
        pattern: &'a Node,
        binding: &'a Node,
        after: &'a str,
        plan: &mut Program<'a>,
    ) -> Option<&'a str> {
        if binding.kind != NodeKind::PatternBinding
            || binding.binding_mode.as_deref()? != "value"
            || !binding.children.is_empty()
            || !matches!(self.kind(binding)?, Kind::Int(_) | Kind::Bool)
        {
            return None;
        }
        let join = if pattern.id == binding.id {
            after
        } else {
            plan.put(pattern, Action::Join, Edge::normal(after))?
        };
        plan.put(binding, Action::Join, Edge::normal(join))
    }
}
