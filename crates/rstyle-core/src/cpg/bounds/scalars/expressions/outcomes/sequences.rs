//! What is known of a sequence an expression gives, or of a borrow of one, and the steps on a
//! sequence of primitives that always complete.
use super::{DEPTH, Node, NodeKind, Survey};
use crate::cpg::bounds::facts::{is_shared_reference, referent};
use crate::cpg::model::{Type, TypeKind};

pub(super) struct Held<'a> {
    /// The type after the expression's adjustments.
    pub ty: &'a Type,
    /// The length of the sequence the type is, or borrows. Borrowing doesn't change it.
    pub length: Option<u64>,
}

impl<'a> Survey<'_, '_, 'a> {
    pub(super) fn held(&self, node: &Node) -> Option<Held<'a>> {
        let facts = self.eval.facts;
        let mut ty = facts.ty(node)?;
        let sequence = referent(facts, ty)?;
        let length = match (sequence.kind, sequence.fixed) {
            (TypeKind::Sequence, Some(true)) => sequence.length,
            (TypeKind::Sequence, _) => self.viewed(node),
            _ => return None,
        };
        for step in node.adjustments.iter().flatten() {
            let to = facts.type_of(step.target.as_deref()?)?;
            let kept = match (step.kind.as_str(), step.mode.as_deref()) {
                ("auto_deref", None) => borrows(ty, to),
                ("auto_ref", Some("shared")) => is_shared_reference(Some(to)) && borrows(to, ty),
                ("unsize", None) => self.forgets_the_length(ty, to)?,
                _ => false,
            };
            if !kept {
                return None;
            }
            ty = to;
        }
        Some(Held { ty, length })
    }

    /// The length a local's only value has, when the local's own type doesn't give it.
    fn viewed(&self, node: &Node) -> Option<u64> {
        let symbol = self.eval.facts.local(node)?;
        let symbol = self.eval.facts.body.symbol(symbol).ok()?;
        let length = self.views.get(symbol.node.as_deref()?)?;
        (symbol.ty == node.ty).then_some(*length)
    }

    /// Whether a shared borrow of a sequence with a fixed length becomes one of a view of it.
    fn forgets_the_length(&self, from: &Type, to: &Type) -> Option<bool> {
        let facts = self.eval.facts;
        let fixed = facts.type_of(from.target.as_deref()?)?;
        let view = facts.type_of(to.target.as_deref()?)?;
        Some(
            is_shared_reference(Some(from))
                && is_shared_reference(Some(to))
                && fixed.kind == TypeKind::Sequence
                && fixed.fixed == Some(true)
                && self.is_view(view)
                && fixed.element.as_ref()? == view.element.as_ref()?,
        )
    }

    pub(super) fn is_view(&self, ty: &Type) -> bool {
        let view = self.part.elements.map(|rules| &rules.view);
        ty.kind == TypeKind::Sequence
            && view.is_some()
            && ty.key.as_ref() == view
            && ty.fixed.is_none()
            && ty.length.is_none()
    }

    pub(super) fn unmarked(&self, node: &Node) -> bool {
        !node.synthetic
            && node.value.is_none()
            && node.definition.is_none()
            && node.label.is_none()
            && node.modifiers.is_empty()
    }

    /// Whether a step makes, names, borrows or binds a sequence of primitives, or binds a
    /// primitive with a written type. Those complete, and leaving their scope runs nothing.
    pub(super) fn holds(&mut self, node: &'a Node) -> bool {
        if self.part.elements.is_none() || !self.leaves_quietly(node) {
            return false;
        }
        match node.kind {
            NodeKind::Array => self.lists(node),
            NodeKind::Reference => self.borrows_all(node),
            NodeKind::Identifier => self.settled(node) && self.held(node).is_some(),
            NodeKind::PatternBinding => self.held(node).is_some(),
            NodeKind::LocalDeclaration => self.declares(node),
            _ => false,
        }
    }

    fn leaves_quietly(&self, node: &Node) -> bool {
        let facts = self.eval.facts;
        let Some(ty) = facts.ty(node) else {
            return false;
        };
        match ty.kind {
            TypeKind::Reference => true,
            TypeKind::Sequence => {
                let element = ty.element.as_deref().and_then(|id| facts.type_of(id));
                ty.fixed == Some(true)
                    && element.is_some_and(|element| self.eval.primitive(element).is_some())
            }
            _ => self.eval.primitive(ty).is_some(),
        }
    }

    /// A construction that spells out each element.
    fn lists(&self, node: &Node) -> bool {
        let facts = self.eval.facts;
        let (Some(ty), Ok(elements)) = (facts.ty(node), facts.body.children(node)) else {
            return false;
        };
        self.unmarked(node)
            && self.held(node).is_some()
            && ty.length == u64::try_from(elements.len()).ok()
            && elements
                .iter()
                .all(|child| child.ty == ty.element && self.eval.kind(child).is_some())
    }

    /// A shared borrow of all of a sequence.
    fn borrows_all(&self, node: &Node) -> bool {
        let facts = self.eval.facts;
        let [place] = node.children.as_slice() else {
            return false;
        };
        let place = facts.body.node(place).ok();
        self.unmarked(node)
            && is_shared_reference(facts.ty(node))
            && self.held(node).is_some()
            && place.is_some_and(|place| {
                !facts.adjusted_of(place)
                    && place.ty.is_some()
                    && facts.ty(node).is_some_and(|ty| ty.target == place.ty)
            })
    }

    /// Binds a declaration's local. One whose value isn't known or might change still completes:
    /// its reads stay unknown.
    fn declares(&mut self, node: &'a Node) -> bool {
        let Some((pattern, init)) = self.binding(node) else {
            return false;
        };
        if !self.unmarked(node) || pattern.ty != node.ty || !pattern.children.is_empty() {
            return false;
        }
        if self.eval.kind(node).is_some() {
            if init.ty == pattern.ty
                && self.keeps(&pattern.id)
                && let Some(value) = self.eval.value(init, DEPTH)
            {
                self.eval.bind(pattern, value);
            }
            return true;
        }
        let held = self.held(init);
        let held = held.filter(|held| pattern.ty.as_ref() == Some(&held.ty.id));
        let symbol = self.eval.binding_symbol(&[pattern]);
        if let Some(length) = held.and_then(|held| held.length)
            && symbol.is_some_and(|symbol| !symbol.mutable)
        {
            self.views.insert(&pattern.id, length);
        }
        true
    }

    /// The pattern and the initializer of a declaration, with or without a written type.
    fn binding(&self, node: &Node) -> Option<(&'a Node, &'a Node)> {
        let children = self.eval.facts.body.children(node).ok()?;
        match *children.as_slice() {
            [pattern, init] if !written_type(init) => Some((pattern, init)),
            [pattern, ty, init] if written_type(ty) && !written_type(init) => Some((pattern, init)),
            _ => None,
        }
    }
}

/// A written type isn't evaluated, so the flow leaves it out.
pub(super) fn written_type(node: &Node) -> bool {
    node.kind == NodeKind::TypeAnnotation
}

fn borrows(borrow: &Type, of: &Type) -> bool {
    borrow.kind == TypeKind::Reference && borrow.target.as_ref() == Some(&of.id)
}
