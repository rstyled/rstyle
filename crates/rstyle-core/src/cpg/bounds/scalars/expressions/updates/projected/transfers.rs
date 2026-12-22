//! One flat positional assignment. Only the source tree executes. Its
//! generated temporary reads must independently account for each store.

mod indexed;
mod links;
mod sites;

use super::super::direct_writes;
use super::{
    AccessMode, BTreeSet, Cursor, Evaluator, LIMIT, Node, NodeKind, Scalar, TypeKind, Walk,
};
use crate::cpg::model::Symbol;

struct Frame<'a> {
    blocks: Vec<&'a Node>,
    declarations: Vec<&'a Node>,
    statement: &'a Node,
    assignment: &'a Node,
    tail: &'a Node,
}

/// Direct assignment binds a single destination from the pre-write values.
struct Snapshot<'a> {
    destination: &'a Symbol,
    values: Vec<Scalar>,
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
        let result = self.execute_transfers(
            &frame,
            &plan,
            &mut Walk {
                cursor: &mut cursor,
                depth,
            },
        )?;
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
                statement,
                assignment,
                tail,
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
        walk: &mut Walk<'_, 'a>,
    ) -> Option<Scalar> {
        if frame.tail.kind == NodeKind::IndexAccess {
            return self.sequence_transfers(frame, plan, walk);
        }
        self.direct_transfers(frame, plan, walk)
    }

    fn direct_transfers(
        &self,
        frame: &Frame<'a>,
        plan: &Plan<'a>,
        walk: &mut Walk<'_, 'a>,
    ) -> Option<Scalar> {
        let snapshot = self.transfer_snapshot(frame, plan, walk)?;
        let value = self.assigned_slot(plan, &snapshot, walk.cursor)?;
        plan.finish_direct(frame, walk.cursor)?;
        Some(value)
    }

    fn transfer_snapshot(
        &self,
        frame: &Frame<'a>,
        plan: &Plan<'a>,
        walk: &mut Walk<'_, 'a>,
    ) -> Option<Snapshot<'a>> {
        let destination = self.destination(frame)?;
        let binding = self.facts.body.node(destination.node.as_deref()?).ok()?;
        // A declaration access does not give an uninitialized local a value.
        walk.cursor
            .visit(frame.declarations.first().copied()?, None)?;
        walk.cursor.visit(binding, Some(AccessMode::Write))?;
        let values = self.initial_slots(plan.right, walk.cursor, walk.depth)?;
        Some(Snapshot {
            destination,
            values,
        })
    }

    fn assigned_slot(
        &self,
        plan: &Plan<'a>,
        snapshot: &Snapshot<'a>,
        cursor: &mut Cursor<'a>,
    ) -> Option<Scalar> {
        let mut value = None;
        for &(target, index) in &plan.steps {
            let Some(index) = index else {
                cursor.visit(target, None)?;
                continue;
            };
            self.direct_reference(target, snapshot.destination)?;
            if value.is_some() || !cursor.writes.remove(target.id.as_str()) {
                return None;
            }
            cursor.visit(target, Some(AccessMode::Write))?;
            value = Some(snapshot.values.get(index)?.clone());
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
