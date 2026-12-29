//! Exact numeric addresses through casts between unsigned integers and thin raw pointers.
//! Only the number is kept. Nothing here says a pointer is valid, aligned or dereferenceable,
//! that it points to an object or a function, or what provenance it has. A pointer is never a
//! result: its number reaches only a cast back to an integer.

use super::{Evaluator, Kind, Node, NodeKind, Scalar, narrow};
use crate::cpg::model::{Type, TypeKind};
use crate::runtime_bounds::Integer;
use crate::runtime_bounds::contracts::AddressTransfer;

impl Evaluator<'_, '_, '_> {
    /// The contract, if it holds for the target's pointer width.
    fn transfer(&self) -> Option<&AddressTransfer> {
        let contract = self.profile.address_transfer.as_ref()?;
        let width = u32::from(self.facts.pointer_bits);
        contract.pointer_widths.contains(&width).then_some(contract)
    }

    /// An unchecked pointer to a listed sized integer, which is its address alone.
    fn thin_pointer(&self, ty: &Type) -> bool {
        let Some(contract) = self.transfer() else {
            return false;
        };
        let pointee = ty.target.as_deref().and_then(|id| self.facts.type_of(id));
        ty.kind == TypeKind::Pointer
            && ty.mode.as_deref() == Some(contract.mode.as_str())
            && ty.definition.is_none()
            && ty.arguments.is_none()
            && pointee.is_some_and(|p| {
                p.kind == TypeKind::Integer
                    && p.key
                        .as_ref()
                        .is_some_and(|key| contract.pointees.contains(key))
                    && self.target_integer(p).is_some()
            })
    }

    /// An integer whose width agrees with the target if it is pointer-sized.
    fn target_integer(&self, ty: &Type) -> Option<Integer> {
        let integer = self.facts.integer(Some(ty))?;
        self.target_width(ty).then_some(integer)
    }

    /// A pointer-sized integer type must have the target's pointer width.
    fn target_width(&self, ty: &Type) -> bool {
        ty.pointer_sized != Some(true) || ty.bits == Some(u32::from(self.facts.pointer_bits))
    }

    /// `p as U` for a thin pointer `p` with a known address and an unsigned integer `U`.
    pub(super) fn address_cast(&self, node: &Node, kind: Kind, depth: usize) -> Option<Scalar> {
        let to = match kind {
            Kind::Int(to) if !to.signed => to,
            _ => return None,
        };
        // The kind already fixes the width; a 128-bit destination holds any address unchanged.
        if !self.target_width(self.facts.ty(node)?) {
            return None;
        }
        let operand = self.facts.body.child(node, 0).ok()?;
        let address = self.address(operand, depth)?;
        Some(Scalar::Int(if to.bits < 128 {
            narrow(address, to)
        } else {
            address
        }))
    }

    /// The exact address of a thin pointer operand: a direct integer cast or an immutable local.
    fn address(&self, node: &Node, depth: usize) -> Option<i128> {
        let depth = depth.checked_sub(1)?;
        let ty = self.facts.ty(node)?;
        if !self.thin_pointer(ty)
            || self.facts.adjusted_of(node)
            || node.synthetic
            || node.label.is_some()
            || node.definition.is_some()
            || !node.modifiers.is_empty()
        {
            return None;
        }
        match (node.kind, node.children.as_slice()) {
            (NodeKind::Cast, [_]) if self.plain(node) => {
                self.integer_address(self.facts.body.child(node, 0).ok()?, depth)
            }
            (NodeKind::Identifier, []) => match self.read(node)? {
                Scalar::ExactAddress(address) => Some(address),
                _ => None,
            },
            _ => None,
        }
    }

    /// `n as *const T`: an unsigned integer no wider than a pointer is the address unchanged.
    fn integer_address(&self, operand: &Node, depth: usize) -> Option<i128> {
        let Kind::Int(from) = self.kind(operand)? else {
            return None;
        };
        self.target_integer(self.facts.ty(operand)?)?;
        if from.signed || from.bits > self.facts.pointer_bits {
            return None;
        }
        match self.value(operand, depth)? {
            Scalar::Int(n) if n >= 0 => Some(n),
            _ => None,
        }
    }

    /// A plain declaration of a thin pointer local.
    pub(super) fn address_declaration(&self, node: &Node) -> bool {
        self.plain(node) && self.facts.ty(node).is_some_and(|ty| self.thin_pointer(ty))
    }

    /// `let p = <thin pointer>;` binds an immutable by-value local to the pointer's exact address.
    pub(super) fn declare_address(
        &mut self,
        pattern: &Node,
        init: &Node,
        depth: usize,
    ) -> Option<()> {
        if !pattern.children.is_empty() {
            return None;
        }
        let address = self.address(init, depth)?;
        if self.binding_symbol(&[pattern])?.mutable {
            return None;
        }
        self.locals
            .insert(pattern.id.clone(), Scalar::ExactAddress(address));
        Some(())
    }
}

#[cfg(test)]
mod tests;
