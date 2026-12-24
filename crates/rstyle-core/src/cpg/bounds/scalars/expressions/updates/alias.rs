//! A direct, exclusive local alias can prove one indirect write. The borrowed
//! binding remains in the private scalar environment. Nothing other than the
//! store and final read can observe it, and the reference is never returned.

mod evidence;

use super::{
    AccessMode, Cursor, Evaluator, Kind, LIMIT, Node, NodeKind, Place, Scalar, Symbol, TypeKind,
};
use crate::runtime_bounds::contracts::ExclusiveAlias;

#[derive(Clone, Copy)]
struct Loan<'a> {
    owner: &'a Symbol,
    alias: &'a Symbol,
    source: &'a Place,
    write: &'a Place,
}

struct LoanTrace<'a> {
    loan: Loan<'a>,
    cursor: Cursor<'a>,
}

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn alias_result(&self, root: &'a Node, depth: usize) -> Option<Scalar> {
        let roles = self.profile.exclusive_alias.as_ref()?;
        let function = self.facts.body.function;
        let [exit] = function.cfg.exits.as_slice() else {
            return None;
        };
        if !self.profile.local_bindings
            || !self.profile.mutable_locals
            || !self.locals.is_empty()
            || function.nodes.len() > LIMIT
            || function.refs.len() != 3
            || function.accesses.len() != 6
            || function.nodes.iter().any(|n| {
                n.id == function.cfg.entry || n.id == exit.id || !self.alias_node(n, roles)
            })
        {
            return None;
        }
        self.closed_update(root, &roles.modifiers)?;
        let loan = self.exclusive_loan(root, roles)?;
        let cursor = Cursor::linear(
            function,
            |a| self.alias_access(a, loan),
            || Some([loan.write.node.as_str()].into()),
        )?;
        let mut trace = LoanTrace { loan, cursor };
        let value = self.clone().alias_block(root, &mut trace, depth)?;
        trace.cursor.finished(function).then_some(value)
    }

    fn alias_block(
        &mut self,
        block: &'a Node,
        trace: &mut LoanTrace<'a>,
        depth: usize,
    ) -> Option<Scalar> {
        let depth = depth.checked_sub(1)?;
        if block.kind != NodeKind::Block || block.ty != trace.loan.owner.ty {
            return None;
        }
        let children = self.facts.body.children(block).ok()?;
        let value = match children.as_slice() {
            [inner] => self.alias_block(inner, trace, depth)?,
            parts => self.alias_body(parts.try_into().ok()?, trace, depth)?,
        };
        trace.cursor.visit(block, None)?;
        Some(value)
    }

    fn alias_body(
        &mut self,
        [local, borrow, statement, read]: [&'a Node; 4],
        trace: &mut LoanTrace<'a>,
        depth: usize,
    ) -> Option<Scalar> {
        if local.kind != NodeKind::LocalDeclaration
            || local.children.len() != 2
            || self.facts.body.child(local, 1).ok()?.kind != NodeKind::Literal
            || self.facts.local(read)? != trace.loan.owner.id
        {
            return None;
        }
        self.initialize_local(local, &mut trace.cursor, depth)?;
        self.borrow_local(borrow, trace)?;
        self.assign_and_read((statement, read), trace, depth)
    }

    fn borrow_local(&self, declaration: &'a Node, trace: &mut LoanTrace<'a>) -> Option<()> {
        let binding = self.facts.body.child(declaration, 0).ok()?;
        let reference = self.facts.body.child(declaration, 1).ok()?;
        let source = self.facts.body.child(reference, 0).ok()?;
        if declaration.kind != NodeKind::LocalDeclaration
            || declaration.children.len() != 2
            || declaration.ty != trace.loan.alias.ty
            || binding.kind != NodeKind::PatternBinding
            || binding.binding_mode.as_deref()? != "value"
            || !binding.children.is_empty()
            || binding.ty != trace.loan.alias.ty
            || trace.loan.alias.node.as_ref()? != &binding.id
            || reference.kind != NodeKind::Reference
            || reference.children.len() != 1
            || reference.ty != trace.loan.alias.ty
            || source.id != trace.loan.source.node
            || self.facts.local(source)? != trace.loan.owner.id
        {
            return None;
        }
        self.plain_reference(source, trace.loan.owner)?;
        trace.cursor.visit(source, Some(AccessMode::ReadWrite))?;
        for node in [reference, declaration] {
            trace.cursor.visit(node, None)?;
        }
        trace.cursor.visit(binding, Some(AccessMode::Write))
    }

    fn store_indirect(
        &mut self,
        statement: &'a Node,
        trace: &mut LoanTrace<'a>,
        depth: usize,
    ) -> Option<()> {
        let update = self.facts.body.child(statement, 0).ok()?;
        let target = self.facts.body.child(update, 0).ok()?;
        let rhs = self.facts.body.child(update, 1).ok()?;
        let holder = self.facts.body.child(target, 0).ok()?;
        let roles = self.profile.exclusive_alias.as_ref()?;
        if statement.kind != NodeKind::ExpressionStatement
            || statement.ty.is_some()
            || statement.children.len() != 1
            || update.kind != NodeKind::Assignment
            || self.facts.ty(update)?.kind != TypeKind::Unit
            || update.children.len() != 2
            || target.id != trace.loan.write.node
            || target.kind != NodeKind::Operator
            || target.operator.as_ref()? != &roles.dereference
            || target.children.len() != 1
            || target.ty != trace.loan.owner.ty
            || self.facts.local(holder)? != trace.loan.alias.id
            || rhs.kind != NodeKind::Literal
            || rhs.ty != target.ty
        {
            return None;
        }
        self.plain_reference(holder, trace.loan.alias)?;
        let value = self.operand(rhs, &mut trace.cursor, depth)?;
        trace.cursor.visit(holder, Some(AccessMode::Read))?;
        trace.cursor.write(target, AccessMode::ReadWrite, update)?;
        *self.locals.get_mut(trace.loan.owner.node.as_ref()?)? = value;
        Some(())
    }

    fn assign_and_read(
        &mut self,
        (statement, read): (&'a Node, &'a Node),
        trace: &mut LoanTrace<'a>,
        depth: usize,
    ) -> Option<Scalar> {
        self.store_indirect(statement, trace, depth)?;
        trace.cursor.visit(statement, None)?;
        self.plain_reference(read, trace.loan.owner)?;
        self.operand(read, &mut trace.cursor, depth)
    }
}
