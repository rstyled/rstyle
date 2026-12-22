//! Rebuild the relation from the two source products and the compiler's
//! temporary chain. Every observed ID and every omitted position must agree.

use super::{AccessMode, Cursor, Evaluator, Node, NodeKind, Plan, TypeKind};
use serde_json::{Value, json};

/// A source destination paired with the compiler's transfer record for it.
struct Component<'a> {
    target: &'a Node,
    link: &'a Value,
}

struct Inputs<'a> {
    items: &'a [String],
    element: Option<&'a String>,
    bindings: &'a [String],
    statements: &'a [String],
    next: usize,
    gap: bool,
}

impl<'a> Inputs<'a> {
    fn new(
        right: &'a Node,
        decl: &'a Node,
        statements: &'a [String],
        element: Option<&'a String>,
    ) -> Self {
        Self {
            items: &right.children,
            element: if right.kind == NodeKind::Array {
                element
            } else {
                None
            },
            bindings: &decl.children,
            statements,
            next: 0,
            gap: false,
        }
    }
}

impl<'a> Evaluator<'_, '_, 'a> {
    fn transfer_links(&self, node: &Node) -> Option<&'a [Value]> {
        let roles = self.profile.node_observations.as_ref()?;
        let role = roles.assignment_transfers.as_deref()?;
        if role.trim().is_empty() || roles.extension.trim().is_empty() {
            return None;
        }
        let extensions = self.facts.body.function.extensions.as_ref()?;
        let table = extensions.get(&roles.extension)?.as_object()?;
        let row = table.get(&node.id)?.as_object()?;
        if row.len() != 1 || table.len() != 1 {
            return None;
        }
        Some(row.get(role)?.as_array()?.as_slice())
    }

    fn ordered_operands(&self, product: &Node) -> Option<()> {
        let parent = product.span.as_ref()?;
        let mut next = parent.start;
        for key in &product.children {
            let item = self.facts.body.node(key).ok()?;
            let span = item.span.as_ref()?;
            if item.synthetic
                || span.file != parent.file
                || span.start < next
                || span.end > parent.end
            {
                return None;
            }
            next = span.end;
        }
        Some(())
    }

    fn source_products(&self, owner: &Node, left: &Node, right: &'a Node) -> Option<()> {
        self.ordered_operands(left)?;
        self.ordered_operands(right)?;
        let container = owner.span.as_ref()?;
        let a = left.span.as_ref()?;
        let b = right.span.as_ref()?;
        if a.file != container.file
            || b.file != container.file
            || a.start < container.start
            || a.end > b.start
            || b.end > container.end
        {
            return None;
        }
        self.product_types(right)?;
        for key in &right.children {
            let n = self.facts.body.node(key).ok()?;
            if n.kind != NodeKind::Literal || !n.children.is_empty() {
                return None;
            }
        }
        Some(())
    }

    pub(super) fn transfer_plan(
        &self,
        node: &'a Node,
        cursor: &mut Cursor<'a>,
        hidden: usize,
    ) -> Option<Plan<'a>> {
        let [lhs, rhs, decl, writes @ ..] = node.children.as_slice() else {
            return None;
        };
        let left = self.facts.body.node(lhs).ok()?;
        let right = self.facts.body.node(rhs).ok()?;
        let decl = self.facts.body.node(decl).ok()?;
        let links = self.transfer_links(node)?;
        if !matches!(right.kind, NodeKind::Array | NodeKind::Tuple)
            || left.kind != right.kind
            || left.ty != right.ty
            || decl.ty != right.ty
            || decl.kind != NodeKind::LocalDeclaration
            || !decl.synthetic
            || decl.span != node.span
            || writes.is_empty()
            || decl.children.len() != writes.len()
            || hidden != 1 + 4 * writes.len()
            || left.children.len() != links.len()
        {
            return None;
        }
        self.source_products(node, left, right)?;
        let mut inputs = Inputs::new(right, decl, writes, self.facts.ty(right)?.element.as_ref());
        let mut steps = Vec::new();
        for (key, link) in left.children.iter().zip(links) {
            let target = self.facts.body.node(key).ok()?;
            let index = self.transfer_slot(Component { target, link }, &mut inputs, cursor)?;
            steps.push((target, index));
        }
        if inputs.next != right.children.len() || !inputs.bindings.is_empty() {
            return None;
        }
        Some(Plan { left, right, steps })
    }

    fn transfer_slot(
        &self,
        Component { target, link }: Component<'a>,
        inputs: &mut Inputs<'a>,
        cursor: &mut Cursor<'a>,
    ) -> Option<Option<usize>> {
        let index = inputs.next;
        if target.kind == NodeKind::PatternWildcard {
            if !target.children.is_empty() {
                return None;
            }
            if self.facts.ty(target)?.kind == TypeKind::Sequence {
                self.transfer_gap(target, inputs, link)?;
                return Some(None);
            }
        }
        let key = inputs.items.get(index)?;
        let value = self.facts.body.node(key).ok()?;
        if value.ty != target.ty {
            return None;
        }
        inputs.next += 1;
        if target.kind == NodeKind::PatternWildcard {
            return (link == &json!({"input":key,"discard":target.id})).then_some(None);
        }
        let expected = self.transfer_store(target, inputs, cursor)?;
        (link == &expected).then_some(Some(index))
    }

    fn transfer_gap(&self, target: &Node, inputs: &mut Inputs<'a>, link: &Value) -> Option<()> {
        let ty = self.facts.ty(target)?;
        if inputs.gap
            || ty.element.as_ref()? != inputs.element?
            || ty.fixed != Some(true)
            || ty.definition.is_some()
            || !ty.modifiers.is_empty()
            || !self.facts.tables.no_own_destructor(ty)
        {
            return None;
        }
        let end = inputs.next.checked_add(usize::try_from(ty.length?).ok()?)?;
        let omitted = inputs.items.get(inputs.next..end)?;
        for key in omitted {
            let part = self.facts.body.node(key).ok()?;
            if part.ty.as_ref()? != ty.element.as_ref()? {
                return None;
            }
        }
        inputs.next = end;
        inputs.gap = true;
        (link == &json!({"rest":target.id,"omitted":omitted})).then_some(())
    }

    fn transfer_store(
        &self,
        target: &Node,
        inputs: &mut Inputs<'a>,
        cursor: &mut Cursor<'a>,
    ) -> Option<Value> {
        let (binding, remaining) = inputs.bindings.split_first()?;
        let (statement, tail) = inputs.statements.split_first()?;
        let slot = self.facts.body.node(binding).ok()?;
        let stmt = self.facts.body.node(statement).ok()?;
        let [write] = stmt.children.as_slice() else {
            return None;
        };
        let store = self.facts.body.node(write).ok()?;
        let [read] = store.children.as_slice() else {
            return None;
        };
        let use_site = self.facts.body.node(read).ok()?;
        let temp = self.facts.body.symbol(self.facts.local(use_site)?).ok()?;
        if ![slot, stmt, store, use_site]
            .iter()
            .all(|n| n.synthetic && n.span == target.span)
            || stmt.kind != NodeKind::ExpressionStatement
            || stmt.ty.is_some()
            || store.kind != NodeKind::Assignment
            || self.facts.ty(store)?.kind != TypeKind::Unit
            || temp.node.as_ref()? != binding
            || slot.ty != target.ty
            || use_site.ty != target.ty
            || cursor.accesses.remove(binding.as_str())? != AccessMode::Write
            || cursor.accesses.remove(read.as_str())? != AccessMode::Read
        {
            return None;
        }
        inputs.bindings = remaining;
        inputs.statements = tail;
        let input = inputs.items.get(inputs.next.checked_sub(1)?)?;
        Some(json!({"input":input,"target":target.id,"binding":binding,
                    "read":read,"assignment":write,"statement":statement}))
    }
}
