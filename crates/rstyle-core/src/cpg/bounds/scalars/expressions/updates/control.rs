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
use graph::{Action, Edge, Program};
use stored::Frame;

impl<'a> Evaluator<'_, '_, 'a> {
    pub(in crate::cpg::bounds::scalars::expressions) fn controlled_result(
        &self,
        root: &'a Node,
        depth: usize,
    ) -> Option<Scalar> {
        let mut program = Program::default();
        let exit = self.control_inputs(root, &mut program)?;
        let first = self.control_block(root, Edge::normal(exit), &mut program, depth)?;
        program.verify(self.facts.body.function, first, exit)?;
        let output = self.clone().execute_control(&program, first, exit, depth)?;
        fits(&output, self.kind(root)?).then_some(output)
    }

    /// Enter once, charge each subsequent edge including the normal exit, and
    /// never renew the budget when entering or restarting an inner loop.
    fn execute_control(
        &mut self,
        program: &Program<'a>,
        mut at: &'a str,
        exit: &str,
        depth: usize,
    ) -> Option<Scalar> {
        let mut frame = Frame::default();
        for _ in 1..LIMIT {
            let (action, next) = program.instruction(at)?;
            let edge = self.execute_action((action, next), &mut frame, depth)?;
            if matches!(action, Action::EndGuard)
                || matches!(edge.kind, "false" | "default" | "break" | "continue")
                || edge.role == Some("back_edge")
            {
                self.leave_guards();
            }
            at = program.target(edge)?;
            if at == exit {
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
                frame.store(self, input, initial, depth)?;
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
                self.execute_write(operation, place, rhs, depth)?;
                next
            }
            _ => return None,
        })
    }

    fn execute_write(
        &mut self,
        operation: &Node,
        place: &Node,
        rhs: &Node,
        depth: usize,
    ) -> Option<()> {
        let key = self.mutable_slot()?.node.as_ref()?;
        let value = self.value(rhs, depth)?;
        let updated = self.updated_value(operation, self.kind(place)?, key, value)?;
        *self.locals.get_mut(key)? = updated;
        Some(())
    }
}
