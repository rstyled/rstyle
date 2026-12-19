//! The source place is a whole local and the only write crosses one
//! reference boundary. The producer's escape flag is required at that write.
//! Actual ownership follows independently from the binding and use sites.

use super::{Evaluator, ExclusiveAlias, Kind, Loan, Node, NodeKind, Place, Symbol, TypeKind};
use crate::cpg::model::{Access, AccessMode, PlaceMode, Step};

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn alias_node(&self, node: &Node, roles: &ExclusiveAlias) -> bool {
        if node.member.is_some() || node.member_index.is_some() || node.members.is_some() {
            return false;
        }
        if node.kind != NodeKind::Reference {
            return self.direct_node(node);
        }
        !node.synthetic
            && node.label.is_none()
            && node.definition.is_none()
            && node.modifiers.as_slice() == std::slice::from_ref(&roles.borrow_modifier)
            && !self.facts.adjusted_of(node)
            && node.value.is_none()
            && node.operator.is_none()
            && self.facts.reference(node).is_none()
    }

    pub(super) fn alias_access(&self, access: &Access, loan: Loan<'a>) -> bool {
        let Ok(node) = self.facts.body.node(&access.node) else {
            return false;
        };
        match node.kind {
            NodeKind::PatternBinding => [loan.owner, loan.alias]
                .iter()
                .any(|s| s.node.as_ref() == Some(&node.id) && s.id == access.symbol),
            NodeKind::Identifier => self.facts.local(node) == Some(access.symbol.as_str()),
            NodeKind::Operator => node.id == loan.write.node && access.symbol == loan.alias.id,
            _ => false,
        }
    }

    pub(super) fn exclusive_loan(&self, root: &Node, roles: &ExclusiveAlias) -> Option<Loan<'a>> {
        let function = self.facts.body.function;
        let [a, b] = function.symbols.as_slice() else {
            return None;
        };
        let (owner, alias) = match (a.mutable, b.mutable) {
            (true, false) => (a, b),
            (false, true) => (b, a),
            _ => return None,
        };
        if owner.id == alias.id
            || owner.node.as_ref()? == alias.node.as_ref()?
            || owner.scope.is_empty()
            || owner.scope != alias.scope
            || owner.kind != "local"
            || alias.kind != "local"
            || owner.ty != root.ty
            || !matches!(self.kind(root)?, Kind::Int(_) | Kind::Bool)
        {
            return None;
        }
        self.exclusive_type(owner, alias, roles)?;
        let [one, two] = function.places.as_slice() else {
            return None;
        };
        let (source, write) = match (one.mode, two.mode) {
            (PlaceMode::Exclusive, PlaceMode::Value) => (one, two),
            (PlaceMode::Value, PlaceMode::Exclusive) => (two, one),
            _ => return None,
        };
        if !whole_borrow(source, owner)
            || !indirect_store(write, owner, alias)
            || source.id == write.id
            || source.node == write.node
        {
            return None;
        }
        Some(Loan {
            owner,
            alias,
            source,
            write,
        })
    }

    fn exclusive_type(&self, owner: &Symbol, alias: &Symbol, roles: &ExclusiveAlias) -> Option<()> {
        let reference = self.facts.type_of(alias.ty.as_deref()?)?;
        let target = self.facts.type_of(owner.ty.as_deref()?)?;
        if roles.borrow_modifier.is_empty()
            || roles.reference_mode.is_empty()
            || roles.dereference.is_empty()
            || reference.kind != TypeKind::Reference
            || reference.mode.as_ref()? != &roles.reference_mode
            || reference.target.as_ref()? != &target.id
            || reference.region.is_some()
            || [reference, target].iter().any(|ty| {
                ty.definition.is_some() || ty.normalized.is_some() || !ty.modifiers.is_empty()
            })
        {
            return None;
        }
        Some(())
    }
}

fn rooted(place: &Place, symbol: &Symbol) -> bool {
    place.root.symbol.as_ref() == Some(&symbol.id)
        && place.root.definition.is_none()
        && place.region.is_none()
        && place.adjustments.as_ref().is_none_or(|a| a.is_empty())
}

fn whole_borrow(place: &Place, owner: &Symbol) -> bool {
    rooted(place, owner)
        && place.path.is_empty()
        && place.access == AccessMode::Read
        && place.ty == owner.ty
        && place.escapes == Some(false)
}

fn indirect_store(place: &Place, owner: &Symbol, alias: &Symbol) -> bool {
    rooted(place, alias)
        && matches!(place.path.as_slice(),[Step::Deref(step)] if step.deref)
        && place.access == AccessMode::Write
        && place.ty == owner.ty
        && place.escapes == Some(true)
}
