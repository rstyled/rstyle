//! Bounded exact evaluation for structured transfers. Derive a small program
//! from the statement tree, check its reachable transfers against the recorded
//! graph, then execute only the selected path in a private local environment.

mod graph;
mod guards;
mod inputs;
mod retry;
mod returning;
mod stored;
mod structure;

#[cfg(test)]
mod tests;

use super::{Evaluator, Kind, LIMIT, Node, NodeKind, Scalar, TypeKind, fits};
use graph::{Action, Edge, Execution, Program};
use stored::Frame;

/// Each subtree shares the program but spends only its own recursion budget.
struct Lowering<'p, 'a> {
    plan: &'p mut Program<'a>,
    depth: usize,
}

impl<'a> Lowering<'_, 'a> {
    fn descend(&mut self, levels: usize) -> Option<Lowering<'_, 'a>> {
        Some(Lowering {
            plan: self.plan,
            depth: self.depth.checked_sub(levels)?,
        })
    }
}

impl<'a> Evaluator<'_, '_, 'a> {
    pub(in crate::cpg::bounds::scalars::expressions) fn controlled_result(
        &self,
        root: &'a Node,
        depth: usize,
    ) -> Option<Scalar> {
        let mut program = Program::default();
        let exit = self.control_inputs(root, &mut program)?;
        let mut lower = Lowering {
            plan: &mut program,
            depth,
        };
        let first = self.control_block(root, Edge::normal(exit), &mut lower)?;
        let execution = program.verify(self.facts.body.function, first, exit)?;
        let output = self.clone().execute_control(execution, depth)?;
        fits(&output, self.kind(root)?).then_some(output)
    }

    /// Enter once, charge each subsequent edge including the normal exit, and
    /// never renew the budget when entering or restarting an inner loop.
    fn execute_control(&mut self, execution: Execution<'_, 'a>, depth: usize) -> Option<Scalar> {
        let mut frame = Frame::default();
        let mut at = execution.first;
        for _ in 1..LIMIT {
            let (action, next) = execution.program.instruction(at)?;
            let edge = self.execute_action((action, next), &mut frame, depth)?;
            if matches!(action, Action::EndGuard)
                || matches!(edge.kind, "false" | "default" | "break" | "continue")
                || edge.role == Some("back_edge")
            {
                self.leave_guards();
            }
            at = execution.program.target(edge)?;
            if at == execution.exit {
                return frame.result;
            }
        }
        None
    }

    fn execute_action(
        &mut self,
        (action, next): (Action<'a>, Edge<'a>),
        frame: &mut Frame,
        depth: usize,
    ) -> Option<Edge<'a>> {
        Some(match action {
            Action::Join => next,
            _ if frame.result.is_some() => return None,
            Action::StoreSum(input, initial) => {
                frame.store(input, initial, |arg| self.value(arg, depth))?;
                next
            }
            Action::Pattern(_, _, _)
            | Action::ReadSum(_, _)
            | Action::Tuple(_, _, _)
            | Action::StartPair(_)
            | Action::RetryPair(_, _) => self.execute_pattern((action, next), frame, depth)?,
            Action::EndGuard => next,
            Action::Branch(test, yes) => match self.value(test, depth)? {
                Scalar::Bool(true) => yes,
                Scalar::Bool(false) => next,
                _ => return None,
            },
            Action::Output(value) => {
                frame.result = Some(self.value(value, depth)?);
                next
            }
            Action::Declare(binding, initial) if self.locals.is_empty() => {
                let value = self.value(initial, depth)?;
                self.locals.insert(binding.id.clone(), value);
                next
            }
            Action::Assign(operation, place, rhs) => {
                let key = self.mutable_slot()?.node.as_ref()?;
                let value = self.value(rhs, depth)?;
                let updated = self.updated_value(operation, (key, self.kind(place)?), value)?;
                *self.locals.get_mut(key)? = updated;
                next
            }
            _ => return None,
        })
    }
}
