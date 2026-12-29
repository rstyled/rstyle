//! Byte vectors of recognized expressions. A primitive operand the evaluator can't reduce has
//! unknown bytes. Any other shape it doesn't recognize has no vector at all.

use super::super::{Evaluator, Kind, Node, NodeKind};
use super::{Byte, Fragment, Layout};
use crate::cpg::model::{AccessMode, DefinitionKind, RefStatus, Symbol, TargetKind, Type};

const MAX_ACCESSES: usize = 256;

impl<'a> Evaluator<'_, '_, 'a> {
    /// The bytes of the node's value, each in its state.
    pub(super) fn bytes(&self, node: &Node, depth: usize) -> Option<Vec<Byte>> {
        let depth = depth.checked_sub(1)?;
        let ty = self.facts.ty(node)?;
        let width = self.width(ty, depth)?;
        if width == 0 || node.synthetic || node.label.is_some() || node.definition.is_some() {
            return None;
        }
        let bytes = match (self.layout(ty)?, node.kind) {
            (Layout::Address, NodeKind::Reference) => self.address_bytes(node, width)?,
            _ if self.facts.adjusted_of(node) => return None,
            (Layout::Primitive(kind, _), _) => self.primitive_bytes(node, (kind, width), depth),
            (_, NodeKind::Array) => self.elements(node, ty, depth)?,
            (_, NodeKind::Call) => self.call_bytes(node, depth)?,
            (Layout::Array(..) | Layout::Wrapper(_), NodeKind::Identifier) => {
                self.bytes(self.initializer(node)?, depth)?
            }
            _ => return None,
        };
        (bytes.len() == width).then_some(bytes)
    }

    /// A primitive value is initialized, but its bytes are only known once it is exact.
    fn primitive_bytes(
        &self,
        node: &Node,
        (kind, width): (Kind, usize),
        depth: usize,
    ) -> Vec<Byte> {
        self.value(node, depth)
            .and_then(|value| self.encode(&value, kind, width))
            .unwrap_or_else(|| vec![Byte::Unknown; width])
    }

    /// Listed elements in order, or a single repeated one.
    fn elements(&self, node: &Node, ty: &'a Type, depth: usize) -> Option<Vec<Byte>> {
        let Layout::Array(element, length) = self.layout(ty)? else {
            return None;
        };
        if !self.plain(node) {
            return None;
        }
        // A zero-sized element never supplies a byte. Bound iteration independently
        // of the array's byte count even for a very large repeat of empty arrays.
        if length > super::MAX_BYTES as u64 || self.width(element, depth)? == 0 {
            return None;
        }
        let count = u64::try_from(node.children.len()).ok()?;
        let copies = if count == length {
            1
        } else if count == 1 && self.profile.projections.contains("array_repeat") {
            usize::try_from(length).ok()?
        } else {
            return None;
        };
        let mut bytes = Vec::new();
        for id in &node.children {
            let child = self.facts.body.node(id).ok()?;
            if child.ty.as_deref() != Some(element.id.as_str()) {
                return None;
            }
            bytes.extend(self.bytes(child, depth)?);
        }
        Some(std::iter::repeat_n(bytes, copies).flatten().collect())
    }

    fn call_bytes(&self, node: &Node, depth: usize) -> Option<Vec<Byte>> {
        if let Some(operand) = self.transmuted(node) {
            // Only an identity transfer of the any-byte wrapper is transparent.
            // A typed intermediate needs its own validity and provenance proof.
            if operand.ty != node.ty
                || !matches!(self.layout(self.facts.ty(node)?)?, Layout::Wrapper(_))
            {
                return None;
            }
            return self.bytes(operand, depth);
        }
        let (operation, inner) = self.constructed(node)?;
        let states = self.states()?;
        let width = self.width(inner, depth)?;
        match node.children.as_slice() {
            [_] if operation == states.uninit => Some(vec![Byte::Uninit; width]),
            [_] if operation == states.zeroed => Some(vec![Byte::known(0); width]),
            [_, value] if operation == states.new => {
                self.bytes(self.facts.body.node(value).ok()?, depth)
            }
            _ => None,
        }
    }

    /// The pointer bytes of a shared reference to a named static or local.
    fn address_bytes(&self, node: &Node, width: usize) -> Option<Vec<Byte>> {
        let [place] = node.children.as_slice() else {
            return None;
        };
        let place = self.facts.body.node(place).ok()?;
        let target = if node.has_adjustments() {
            self.reborrowed_target(node)?
        } else {
            self.facts
                .type_of(self.facts.ty(node)?.target.as_deref()?)?
        };
        if node.value.is_some()
            || !node.modifiers.is_empty()
            || self.facts.reference(node).is_some()
            || place.ty.as_deref() != Some(target.id.as_str())
            || !place.children.is_empty()
            || !place.modifiers.is_empty()
            || place.synthetic
            || self.facts.adjusted_of(place)
        {
            return None;
        }
        let base = self.storage(place)?;
        (0..width)
            .map(|index| {
                let index = u32::try_from(index).ok()?;
                let base = base.to_owned();
                Some(Byte::Init {
                    value: None,
                    provenance: Some(Fragment { base, index }),
                })
            })
            .collect()
    }

    /// The identity of the storage a place names: a static definition or a local symbol.
    fn storage(&self, place: &Node) -> Option<&'a str> {
        let reference = self.facts.reference(place)?;
        let target = reference.target.as_ref()?;
        let id = target.id.as_deref()?;
        if place.kind != NodeKind::Identifier
            || place.value.is_some()
            || reference.status != RefStatus::Resolved
            || reference.dispatch.is_some()
            || reference.selected.is_some()
            || reference.via.is_some()
            || reference.instance_arguments.is_some()
        {
            return None;
        }
        let named = match target.kind {
            TargetKind::Symbol => self.facts.body.symbol(id).ok()?.kind == "local",
            TargetKind::Definition => {
                self.facts.tables.definition(id).ok()?.kind == DefinitionKind::Static
            }
            _ => false,
        };
        named.then_some(id)
    }

    /// The initializer of the immutable local an identifier reads, which only its own
    /// declaration writes.
    fn initializer(&self, node: &Node) -> Option<&'a Node> {
        let symbol = self.read_symbol(node)?;
        let pattern = self.facts.body.node(symbol.node.as_deref()?).ok()?;
        if pattern.kind != NodeKind::PatternBinding
            || pattern.binding_mode.as_deref() != Some("value")
            || !pattern.children.is_empty()
            || !pattern.modifiers.is_empty()
            || pattern.ty != node.ty
            || !self.single_write(node, pattern, &symbol.id)
        {
            return None;
        }
        let mut declarations = self.facts.body.function.nodes.iter().filter(|candidate| {
            candidate.kind == NodeKind::LocalDeclaration && candidate.children.contains(&pattern.id)
        });
        let declaration = declarations.next()?;
        let [binding, init] = declaration.children.as_slice() else {
            return None;
        };
        let init = self.facts.body.node(init).ok()?;
        (declarations.next().is_none()
            && binding == &pattern.id
            && declaration.modifiers.is_empty()
            && declaration.ty == node.ty
            && init.ty == node.ty)
            .then_some(init)
    }

    fn read_symbol(&self, node: &Node) -> Option<&'a Symbol> {
        let reference = self.facts.reference(node)?;
        let symbol = self.facts.body.symbol(self.facts.local(node)?).ok()?;
        let direct = reference.status == RefStatus::Resolved
            && reference.dispatch.is_none()
            && reference.selected.is_none()
            && reference.via.is_none()
            && reference.closure.is_none()
            && reference.instance.is_none();
        (direct
            && node.children.is_empty()
            && node.modifiers.is_empty()
            && node.value.is_none()
            && symbol.kind == "local"
            && !symbol.mutable
            && symbol.ty == node.ty)
            .then_some(symbol)
    }

    /// The binding and this one read must account for every access to the symbol.
    fn single_write(&self, read: &Node, pattern: &Node, symbol: &str) -> bool {
        let accesses = &self.facts.body.function.accesses;
        if accesses.len() > MAX_ACCESSES {
            return false;
        }
        let of = || accesses.iter().filter(|access| access.symbol == symbol);
        let writes: Vec<_> = of()
            .filter(|access| access.mode != AccessMode::Read)
            .collect();
        let at_read: Vec<_> = accesses
            .iter()
            .filter(|access| access.node == read.id)
            .collect();
        of().count() == 2
            && matches!(writes.as_slice(), [w] if w.node == pattern.id && w.mode == AccessMode::Write)
            && matches!(at_read.as_slice(), [r] if r.symbol == symbol && r.mode == AccessMode::Read)
    }
}
