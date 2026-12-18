//! Bounded exact evaluation for structured transfers. Derive a small program
//! from the statement tree, check its reachable transfers against the recorded
//! graph, then execute only the selected path in a private local environment.

mod graph;
mod inputs;
mod structure;

#[cfg(test)]
mod tests;

use super::{Evaluator, Kind, LIMIT, Node, NodeKind, Scalar, TypeKind, fits};
use graph::{Action, Edge, Program};

impl<'a> Evaluator<'_, '_, 'a> {
    pub(in crate::cpg::bounds::scalars::expressions) fn controlled_result(
        &self,
        root: &'a Node,
        depth: usize,
    ) -> Option<Scalar> {
        let exit = self.control_inputs(root)?;
        let mut program = Program::default();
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
        let mut result = None;
        for _ in 1..LIMIT {
            let (action, next) = program.instruction(at)?;
            let edge = match action {
                Action::Join => next,
                _ if result.is_some() => return None,
                Action::Branch(test, yes) => match self.value(test, depth)? {
                    Scalar::Bool(true) => yes,
                    Scalar::Bool(false) => next,
                    _ => return None,
                },
                Action::Output(value) => {
                    result = Some(self.value(value, depth)?);
                    next
                }
                Action::Declare(binding, initial) if self.locals.is_empty() => {
                    let value = self.value(initial, depth)?;
                    self.locals.insert(binding.id.clone(), value);
                    next
                }
                Action::Assign(operation, place, rhs) => {
                    let key = self.facts.body.function.symbols.first()?.node.as_ref()?;
                    let value = self.value(rhs, depth)?;
                    let updated = self.updated_value(operation, self.kind(place)?, key, value)?;
                    *self.locals.get_mut(key)? = updated;
                    next
                }
                _ => return None,
            };
            at = program.target(edge)?;
            if at == exit {
                return result;
            }
        }
        None
    }
}
