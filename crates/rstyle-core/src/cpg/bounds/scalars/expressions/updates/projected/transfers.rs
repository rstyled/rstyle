//! One flat positional assignment. Only the source tree executes. Its
//! generated temporary reads must independently account for each store.

mod indexed;
mod links;
mod sites;

use super::super::direct_writes;
use super::{AccessMode, BTreeSet, Cursor, Evaluator, LIMIT, Node, NodeKind, Scalar, TypeKind};
use crate::cpg::model::Symbol;

struct Frame<'a> {
    blocks: Vec<&'a Node>,
    declarations: Vec<&'a Node>,
    statement: &'a Node,
    assignment: &'a Node,
    tail: &'a Node,
}

struct Plan<'a> {
    left: &'a Node,
    right: &'a Node,
    // A wildcard or rest target consumes no store, even for a zero-width gap.
    steps: Vec<(&'a Node, Option<usize>)>,
}

impl<'a> Evaluator<'_, '_, 'a> {
    pub(in crate::cpg::bounds::scalars::expressions) fn transferred_result(
        &self,
        root: &'a Node,
        depth: usize,
    ) -> Option<Scalar> {
        let roles = self.profile.projected_writes.as_ref()?;
        self.profile
            .node_observations
            .as_ref()?
            .assignment_transfers
            .as_ref()?;
        let function = self.facts.body.function;
        if !self.profile.local_bindings
            || !self.locals.is_empty()
            || function.nodes.len() > LIMIT
            || function.refs.len() > LIMIT
            || function.symbols.len() > LIMIT
        {
            return None;
        }
        let frame = self.transfer_frame(root, depth)?;
        let hidden = self.transfer_sites()?;
        self.closed_sources(root, &roles.modifiers, hidden)?;
        let writes = self.transfer_writes(&frame)?;
        let mut cursor = Cursor::linear(
            function,
            |a| self.transfer_access(a).is_some(),
            || Some(writes),
        )?;
        let plan = self.transfer_plan(frame.assignment, &mut cursor, hidden)?;
        let result = self.execute_transfers(&frame, &plan, &mut cursor, depth)?;
        for block in frame.blocks.iter().rev() {
            cursor.visit(block, None)?;
        }
        (cursor.finished(function) && super::fits(&result, self.kind(root)?)).then_some(result)
    }

    fn transfer_frame(&self, root: &'a Node, depth: usize) -> Option<Frame<'a>> {
        let mut block = root;
        let mut blocks = Vec::new();
        for _ in 0..depth {
            if block.kind != NodeKind::Block || block.ty != root.ty {
                return None;
            }
            blocks.push(block);
            let parts = self.facts.body.children(block).ok()?;
            if let [inner] = parts.as_slice() {
                block = *inner;
                continue;
            }
            let [declarations @ .., statement, tail] = parts.as_slice() else {
                return None;
            };
            let (NodeKind::ExpressionStatement, [id], None) =
                (statement.kind, statement.children.as_slice(), &statement.ty)
            else {
                return None;
            };
            let assignment = self.facts.body.node(id).ok()?;
            if assignment.kind != NodeKind::Assignment
                || self.facts.ty(assignment)?.kind != TypeKind::Unit
                || tail.ty != root.ty
            {
                return None;
            }
            return Some(Frame {
                blocks,
                declarations: declarations.to_vec(),
                statement: *statement,
                assignment,
                tail: *tail,
            });
        }
        None
    }

    fn transfer_writes(&self, frame: &Frame<'a>) -> Option<BTreeSet<&'a str>> {
        if frame.tail.kind == NodeKind::IndexAccess {
            return self.sequence_writes(frame);
        }
        let destination = self.destination(frame)?;
        direct_writes(self.facts.body.function, destination)
    }

    fn destination(&self, frame: &Frame<'a>) -> Option<&'a Symbol> {
        let [decl] = frame.declarations.as_slice() else {
            return None;
        };
        let (NodeKind::LocalDeclaration, [binding]) = (decl.kind, decl.children.as_slice()) else {
            return None;
        };
        let symbol = self.facts.body.symbol(self.facts.local(frame.tail)?).ok()?;
        self.direct_reference(frame.tail, symbol)?;
        (!symbol.mutable && symbol.node.as_ref()? == binding && decl.ty == symbol.ty)
            .then_some(symbol)
    }

    fn execute_transfers(
        &self,
        frame: &Frame<'a>,
        plan: &Plan<'a>,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<Scalar> {
        if frame.tail.kind == NodeKind::IndexAccess {
            return self.sequence_transfers(frame, plan, cursor, depth);
        }
        self.direct_transfers(frame, plan, cursor, depth)
    }

    fn direct_transfers(
        &self,
        frame: &Frame<'a>,
        plan: &Plan<'a>,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<Scalar> {
        let (destination, snapshot) = self.transfer_snapshot(frame, plan, cursor, depth)?;
        let value = self.assigned_slot(plan, destination, &snapshot, cursor)?;
        plan.finish_direct(frame, cursor)?;
        Some(value)
    }

    fn transfer_snapshot(
        &self,
        frame: &Frame<'a>,
        plan: &Plan<'a>,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<(&'a Symbol, Vec<Scalar>)> {
        let destination = self.destination(frame)?;
        let binding = self.facts.body.node(destination.node.as_deref()?).ok()?;
        // A declaration access does not give an uninitialized local a value.
        cursor.visit(*frame.declarations.first()?, None)?;
        cursor.visit(binding, Some(AccessMode::Write))?;
        let snapshot = self.initial_slots(plan.right, cursor, depth)?;
        Some((destination, snapshot))
    }

    fn assigned_slot(
        &self,
        plan: &Plan<'a>,
        destination: &'a Symbol,
        snapshot: &[Scalar],
        cursor: &mut Cursor<'a>,
    ) -> Option<Scalar> {
        let mut value = None;
        for &(target, index) in &plan.steps {
            let Some(index) = index else {
                cursor.visit(target, None)?;
                continue;
            };
            self.direct_reference(target, destination)?;
            if value.is_some() || !cursor.writes.remove(target.id.as_str()) {
                return None;
            }
            cursor.visit(target, Some(AccessMode::Write))?;
            value = Some(snapshot.get(index)?.clone());
        }
        value
    }
}

impl<'a> Plan<'a> {
    fn finish_direct(&self, frame: &Frame<'a>, cursor: &mut Cursor<'a>) -> Option<()> {
        self.finish(frame, cursor)?;
        cursor.visit(frame.tail, Some(AccessMode::Read))
    }

    fn finish(&self, frame: &Frame<'a>, cursor: &mut Cursor<'a>) -> Option<()> {
        cursor.visit(self.left, None)?;
        cursor.visit(frame.assignment, None)?;
        cursor.visit(frame.statement, None)
    }
}
