//! A fresh record supplies two disjoint scalar fields. The shared binding
//! cannot outlive this expression or observe a write to the copied field.
//! Never install its referent as an ordinary local or fold a general load.

use super::super::{Access, LIMIT, direct_writes};
use super::{
    AccessMode, Cursor, Evaluator, Kind, Node, NodeKind, Scalar, Storage, Symbol, TypeKind,
};

struct Bindings<'a> {
    shared: &'a Symbol,
    slot: &'a Symbol,
}

impl<'a> Evaluator<'_, '_, 'a> {
    pub(in super::super) fn borrowed_field_result(
        &self,
        root: &'a Node,
        depth: usize,
    ) -> Option<Scalar> {
        let function = self.facts.body.function;
        let roles = self.profile.projected_writes.as_ref()?;
        let load = roles.shared_field_read.as_deref()?;
        let scalar = self.facts.ty(root)?;
        if load.trim().is_empty()
            || function.nodes.len() > LIMIT
            || scalar.definition.is_some()
            || !scalar.modifiers.is_empty()
            || !self.profile.local_bindings
            || !self.profile.mutable_locals
            || !self.profile.ordered_patterns
            || !self.locals.is_empty()
            || root.kind != NodeKind::Block
            || !matches!(self.kind(root)?, Kind::Int(_))
        {
            return None;
        }
        self.closed_update(root, &roles.modifiers)?;
        let [declaration, statement, tail] = self.borrowed_steps(root)?;
        let bindings = self.field_bindings(root)?;
        let mut cursor = Cursor::linear(
            function,
            |a| self.field_access(a),
            || direct_writes(function, bindings.slot),
        )?;
        let (initial, borrowed) = self.split_record(declaration, &bindings, &mut cursor, depth)?;
        let update = self.shared_update(statement, &bindings, load, &mut cursor)?;
        self.field_result_path(tail, root, bindings.slot, cursor)?;
        let key = bindings.slot.node.as_ref()?;
        let mut scope = self.clone();
        scope.locals.insert(key.clone(), initial);
        scope.updated_value(update, self.kind(root)?, key, borrowed)
    }

    fn borrowed_steps(&self, root: &'a Node) -> Option<[&'a Node; 3]> {
        let function = self.facts.body.function;
        let children = self.facts.body.children(root).ok()?;
        let steps = match children.as_slice() {
            &[a, b, c] => [a, b, c],
            &[item, a, b, c] if item.kind == NodeKind::ItemDeclaration && self.inert_item(item) => {
                [a, b, c]
            }
            _ => return None,
        };
        let items = function
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::ItemDeclaration)
            .count();
        if items + 3 != children.len() {
            return None;
        }
        Some(steps)
    }

    fn field_result_path(
        &self,
        tail: &'a Node,
        root: &'a Node,
        slot: &Symbol,
        mut cursor: Cursor<'a>,
    ) -> Option<()> {
        self.direct_reference(tail, slot)?;
        cursor.visit(tail, Some(AccessMode::Read))?;
        cursor.visit(root, None)?;
        cursor.finished(self.facts.body.function).then_some(())
    }

    fn field_bindings(&self, root: &Node) -> Option<Bindings<'a>> {
        let f = self.facts.body.function;
        let [a, b] = f.symbols.as_slice() else {
            return None;
        };
        let [exit] = f.cfg.exits.as_slice() else {
            return None;
        };
        let (shared, slot) = if a.mutable { (b, a) } else { (a, b) };
        if shared.mutable
            || !slot.mutable
            || slot.ty != root.ty
            || a.id == b.id
            || a.node == b.node
            || a.kind != "local"
            || b.kind != "local"
            || a.scope != b.scope
            || f.refs.len() != 4
            || !f.values.is_empty()
            || f.nodes.iter().any(|node| {
                node.id == f.cfg.entry
                    || node.id == exit.id
                    || node.member.is_some()
                    || node.member_index.is_some()
                    || node.members.is_some() && node.kind != NodeKind::RecordConstruction
                    || node.kind != NodeKind::PatternConstructor && !self.direct_node(node)
            })
        {
            return None;
        }
        let reference = self.facts.type_of(shared.ty.as_deref()?)?;
        (reference.kind == TypeKind::Reference
            && reference.mode.as_deref()? == "shared"
            && reference.target == slot.ty
            && reference.modifiers.is_empty()
            && reference.definition.is_none()
            && reference.normalized.is_none())
        .then_some(Bindings { shared, slot })
    }

    fn field_access(&self, access: &Access) -> bool {
        let Ok(node) = self.facts.body.node(&access.node) else {
            return false;
        };
        if node.kind == NodeKind::PatternBinding {
            return self
                .facts
                .body
                .symbol(&access.symbol)
                .is_ok_and(|s| s.node.as_ref() == Some(&node.id) && s.ty == node.ty);
        }
        self.facts.local(node) == Some(access.symbol.as_str())
    }

    fn split_record(
        &self,
        declaration: &'a Node,
        bindings: &Bindings<'a>,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<(Scalar, Scalar)> {
        let parts = self.facts.body.children(declaration).ok()?;
        let &[pattern, initial] = parts.as_slice() else {
            return None;
        };
        if declaration.kind != NodeKind::LocalDeclaration
            || declaration.ty != initial.ty
            || pattern.ty != initial.ty
            || pattern.operator.is_some()
            || initial.kind != NodeKind::RecordConstruction
            || initial.children.len() != 2
            || self.field_observation(pattern)?.get("rest")?.as_bool()?
        {
            return None;
        }
        // No preexisting object, implicit conversion, alias or user code
        // can produce either component. Check all operands before binding.
        for id in &initial.children {
            let field = self.facts.body.node(id).ok()?;
            if field.kind != NodeKind::Literal || field.ty != bindings.slot.ty {
                return None;
            }
        }
        let slots = self.initial_slots(initial, cursor, depth)?;
        cursor.visit(declaration, None)?;
        self.bind_fields(pattern, Storage { initial, slots }, bindings, cursor)
    }

    fn bind_fields(
        &self,
        pattern: &'a Node,
        Storage { initial, slots }: Storage<'a>,
        bindings: &Bindings<'a>,
        cursor: &mut Cursor<'a>,
    ) -> Option<(Scalar, Scalar)> {
        let roles = self.profile.node_observations.as_ref()?;
        let extensions = self.facts.body.function.extensions.as_ref()?;
        if extensions.get(&roles.extension)?.as_object()?.len() != 1 {
            return None;
        }
        self.direct_link(pattern)?;
        let members = self.record_members(pattern, initial, 2)?;
        let [first, second] = members else {
            return None;
        };
        if first == second {
            return None;
        }
        let mut owned = None;
        let mut borrowed = None;
        for (id, member) in pattern.children.iter().zip(members) {
            let binding = self.facts.body.node(id).ok()?;
            let name = member.as_str()?;
            let index = initial.members.as_ref()?.iter().position(|s| s == name)?;
            let value = slots.get(index)?.clone();
            if binding.kind != NodeKind::PatternBinding || !binding.children.is_empty() {
                return None;
            }
            match binding.binding_mode.as_deref()? {
                "shared" if id == bindings.shared.node.as_ref()? => borrowed = Some(value),
                "value" if id == bindings.slot.node.as_ref()? => owned = Some(value),
                _ => return None,
            }
            cursor.visit(binding, Some(AccessMode::Write))?;
        }
        cursor.visit(pattern, None)?;
        Some((owned?, borrowed?))
    }

    fn shared_update(
        &self,
        statement: &'a Node,
        bindings: &Bindings<'a>,
        load: &str,
        cursor: &mut Cursor<'a>,
    ) -> Option<&'a Node> {
        let [child] = statement.children.as_slice() else {
            return None;
        };
        let update = self.facts.body.node(child).ok()?;
        let (place, rhs, mode) = self.write_inputs(update)?;
        if statement.kind != NodeKind::ExpressionStatement
            || statement.ty.is_some()
            || update.kind != NodeKind::CompoundAssignment
        {
            return None;
        }
        self.direct_reference(place, bindings.slot)?;
        self.shared_load(rhs, bindings.shared, load, cursor)?;
        cursor.write(place, mode, update)?;
        cursor.visit(statement, None)?;
        Some(update)
    }

    fn shared_load(
        &self,
        rhs: &'a Node,
        shared: &Symbol,
        load: &str,
        cursor: &mut Cursor<'a>,
    ) -> Option<()> {
        let [source] = rhs.children.as_slice() else {
            return None;
        };
        if rhs.kind != NodeKind::Operator || rhs.operator.as_deref()? != load {
            return None;
        }
        let read = self.facts.body.node(source).ok()?;
        self.direct_reference(read, shared)?;
        cursor.visit(read, Some(AccessMode::Read))?;
        cursor.visit(rhs, None)
    }
}
