//! Resolved memory builtins within an existing, bounded allocation. A raw
//! conversion retains its element type. Reinterpretation and an unknown
//! allocation boundary do not yield a scalar fact.
use super::pointers::Address;
use super::storage::View;
use super::{Node, Scalar, ScalarRule, TypeKind, Walk};
use crate::cpg::model::Type;

impl<'a> Walk<'_, '_, 'a> {
    pub(super) fn raw_type(&self, ty: &Type) -> bool {
        self.profile.rules.contains(&ScalarRule::ByteAddressedViews)
            && ty.kind == TypeKind::Pointer
            && ty.mode.as_deref() == Some("raw")
            && ty
                .target
                .as_deref()
                .and_then(|id| self.facts.type_of(id))
                .and_then(|t| t.key.as_ref())
                == Some(&self.profile.arbitrary_pointee)
            && ty
                .definition
                .as_deref()
                .and_then(|id| self.facts.tables.definition(id).ok())
                .is_some_and(|d| d.standard && d.kind == super::DefinitionKind::Type)
    }

    pub(super) fn pointer_cast(&self, to: &Type, from: &Type, value: Scalar) -> Option<Scalar> {
        match value {
            Scalar::RawPointer(Some(addr), Some(origin)) if self.uintptr(to) => {
                self.address_word(&addr, &origin)
            }
            Scalar::Pointer(addr) if from.kind == TypeKind::Reference && self.raw_type(to) => {
                Some(Scalar::RawPointer(addr, Some(from.target.clone()?)))
            }
            Scalar::RawPointer(addr, orig)
                if to.kind == TypeKind::Reference
                    && (addr.is_none() || (orig.is_some() && orig == to.target)) =>
            {
                Some(Scalar::Pointer(addr))
            }
            Scalar::RawPointer(Some(addr), Some(origin)) if to.kind == TypeKind::Reference => {
                let array = self.facts.type_of(to.target.as_deref()?)?;
                if array.kind != TypeKind::Sequence
                    || array.fixed != Some(true)
                    || array.element.as_ref() != Some(&origin)
                {
                    return None;
                }
                let n = usize::try_from(array.length?).ok()?;
                self.memory_view(Some(addr), n)?.array_address(n)
            }
            v @ Scalar::RawPointer(_, _) if self.raw_type(to) && self.raw_type(from) => Some(v),
            _ => None,
        }
    }

    pub(super) fn read_string(&self, value: Scalar) -> Option<Scalar> {
        match value {
            v @ Scalar::Text(_) => Some(v),
            Scalar::StringView(view) => {
                let mut bytes = Vec::with_capacity(view.len);
                for i in 0..view.len {
                    let Scalar::Int(n) = self.element(view, i)? else {
                        return None;
                    };
                    bytes.push(u8::try_from(*n).ok()?);
                }
                Some(Scalar::Text(bytes))
            }
            _ => None,
        }
    }

    pub(super) fn element_width(&self, id: &str) -> Option<usize> {
        let ty = self.facts.type_of(id)?;
        let bits = match ty.kind {
            TypeKind::Integer => u32::from(self.facts.integer(Some(ty))?.bits),
            TypeKind::Float => ty.bits?,
            _ => return None,
        };
        matches!(bits, 8 | 16 | 32 | 64).then_some((bits / 8) as usize)
    }

    fn byte_pointer(&self, ty: &Type) -> bool {
        ty.kind == TypeKind::Reference
            && ty
                .target
                .as_deref()
                .and_then(|id| self.facts.type_of(id))
                .and_then(|elem| self.facts.integer(Some(elem)))
                .is_some_and(|integer| integer.bits == 8 && !integer.signed)
    }

    fn memory_view(&self, addr: Option<Address>, len: usize) -> Option<View> {
        match addr {
            None if len == 0 => Some(View::nil()),
            Some(Address::Cell(slot, first))
                if first.checked_add(len)? <= self.buffers.get(slot)?.len() =>
            {
                Some(View::window(slot, first, len))
            }
            _ => None,
        }
    }

    fn raw_add(&self, value: Scalar, delta: i128) -> Option<Scalar> {
        let Scalar::RawPointer(addr, origin) = value else {
            return None;
        };
        if delta == 0 {
            return Some(Scalar::RawPointer(addr, origin));
        }
        let Address::Cell(slot, index) = addr? else {
            return None;
        };
        let width = i128::try_from(self.element_width(origin.as_deref()?)?).ok()?;
        if delta % width != 0 {
            return None;
        }
        let next = usize::try_from((index as i128).checked_add(delta / width)?).ok()?;
        self.buffers.get(slot)?.get(next)?;
        Some(Scalar::RawPointer(Some(Address::Cell(slot, next)), origin))
    }

    pub(super) fn memory_call(&mut self, node: &'a Node, op: &str, depth: usize) -> Option<Scalar> {
        self.profile.require(ScalarRule::ByteAddressedViews)?;
        let arg = self.child(node, 1)?;
        let source = self.facts.ty(arg)?;
        let target = self.facts.ty(node)?;
        if op == self.profile.unsafe_add
            && node.children.len() == 3
            && self.raw_type(source)
            && self.raw_type(target)
        {
            return self.offset_pointer(node, arg, depth);
        }
        if (op == self.profile.unsafe_slice || op == self.profile.unsafe_string)
            && node.children.len() == 3
        {
            let is_slice = op == self.profile.unsafe_slice
                && target.fixed == Some(false)
                && target.kind == TypeKind::Sequence
                && source.kind == TypeKind::Reference
                && source.target.is_some()
                && source.target == target.element;
            let is_string = op == self.profile.unsafe_string
                && target.kind == TypeKind::String
                && self.byte_pointer(source);
            if !(is_slice || is_string) {
                return None;
            }
            return self.typed_view(node, is_slice, depth);
        }
        self.data_pointer(node, op, depth)
    }

    fn offset_pointer(&mut self, node: &'a Node, arg: &'a Node, depth: usize) -> Option<Scalar> {
        let ptr = self.value(arg, depth)?;
        let Scalar::Int(offset) = self.value(self.child(node, 2)?, depth)? else {
            return None;
        };
        self.raw_add(ptr, offset)
    }

    fn typed_view(&mut self, node: &'a Node, is_slice: bool, depth: usize) -> Option<Scalar> {
        let Scalar::Pointer(addr) = self.value(self.child(node, 1)?, depth)? else {
            return None;
        };
        let len = self.index(self.child(node, 2)?, depth)?;
        if !is_slice && len == 0 {
            return Some(Scalar::Text(Vec::new()));
        }
        let view = self.memory_view(addr, len)?;
        Some(if is_slice {
            Scalar::Slice(view)
        } else {
            Scalar::StringView(view)
        })
    }

    fn data_pointer(&mut self, node: &'a Node, op: &str, depth: usize) -> Option<Scalar> {
        let arg = self.child(node, 1)?;
        let source = self.facts.ty(arg)?;
        let target = self.facts.ty(node)?;
        if op == self.profile.unsafe_slice_data
            && node.children.len() == 2
            && source.kind == TypeKind::Sequence
            && source.fixed == Some(false)
            && target.kind == TypeKind::Reference
            && target.target.is_some()
            && target.target == source.element
        {
            let Scalar::Slice(view) = self.value(arg, depth)? else {
                return None;
            };
            return Some(Scalar::Pointer(
                view.data()?.map(|(slot, at)| Address::Cell(slot, at)),
            ));
        }
        if op == self.profile.unsafe_string_data
            && node.children.len() == 2
            && source.kind == TypeKind::String
            && self.byte_pointer(target)
        {
            let Scalar::StringView(view) = self.value(arg, depth)? else {
                return None;
            };
            let (slot, at) = view.position(0)?;
            return Some(Scalar::Pointer(Some(Address::Cell(slot, at))));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{node, with_document, with_walk};
    use super::{Address, Scalar, TypeKind, View};
    use crate::cpg::model::{Document, NodeKind};

    const MEMORY: &str = crate::cpg::test_captures::UNSAFE_MEMORY;

    #[test]
    fn raw_offsets_must_be_aligned_and_stay_within_the_same_allocation() {
        with_walk(MEMORY, "shifted", |walk| {
            for i in 0..2 {
                walk.statement(node(walk, NodeKind::LocalDeclaration, i), 0)
                    .unwrap();
            }
            let add = node(walk, NodeKind::Call, 0);
            let raw = walk.facts.ty(add).unwrap();
            let ptr = walk.value(walk.child(add, 1).unwrap(), 0).unwrap();
            let origin = node(walk, NodeKind::Literal, 0).ty.clone();
            assert_eq!(walk.pointer_cast(raw, raw, ptr.clone()), Some(ptr.clone()));
            assert_eq!(walk.pointer_cast(raw, raw, Scalar::Int(0)), None);
            assert_eq!(walk.element_width(&raw.id), None);
            assert_eq!(
                walk.raw_add(ptr.clone(), -4),
                Some(Scalar::RawPointer(
                    Some(Address::Cell(0, 1)),
                    origin.clone()
                ))
            );
            for offset in [-12, -1, 4] {
                assert_eq!(walk.raw_add(ptr.clone(), offset), None, "{offset}");
            }
            assert_eq!(walk.raw_add(Scalar::Int(0), 4), None);
            let local = Scalar::RawPointer(Some(Address::Local("x".into())), origin);
            assert_eq!(walk.raw_add(local, 4), None);
            assert_eq!(walk.memory_call(add, &walk.profile.unsafe_slice, 0), None);
            assert_eq!(walk.typed_view(add, true, 0), None);
        });
    }

    #[test]
    fn unsafe_add_cannot_interpret_a_boolean_constant_as_an_offset() {
        let mut doc: Document = serde_json::from_str(MEMORY).unwrap();
        let unit = doc.unit.as_mut().unwrap();
        let boolean = unit
            .types
            .iter()
            .find(|t| t.kind == TypeKind::Bool)
            .unwrap();
        let shifted = unit
            .functions
            .as_mut()
            .unwrap()
            .iter_mut()
            .find(|f| f.name == "shifted")
            .unwrap();
        let offset = &mut shifted.values[0];
        assert_eq!(offset.value.value.as_deref(), Some("-4"));
        offset.ty = Some(boolean.id.clone());
        offset.value.kind = "bool".into();
        offset.value.value = Some("true".into());
        shifted
            .nodes
            .iter_mut()
            .find(|n| Some(&n.id) == offset.node.as_ref())
            .unwrap()
            .ty = offset.ty.clone();
        with_document(&doc, "shifted", |walk| {
            for i in 0..2 {
                walk.statement(node(walk, NodeKind::LocalDeclaration, i), 0)
                    .unwrap();
            }
            let add = node(walk, NodeKind::Call, 0);
            assert_eq!(
                walk.value(walk.child(add, 2).unwrap(), 0),
                Some(Scalar::Bool(true))
            );
            assert_eq!(walk.call(add, 0), None);
        });
    }

    #[test]
    fn string_views_need_a_valid_window_of_byte_values() {
        with_walk(MEMORY, "text", |walk| {
            let slot = walk
                .allocate([Scalar::Int(255), Scalar::Bool(false), Scalar::Int(256)].into())
                .unwrap();
            let cell = Some(Address::Cell(slot, 1));
            assert_eq!(walk.memory_view(None, 0), Some(View::nil()));
            assert_eq!(walk.memory_view(None, 1), None);
            assert_eq!(
                walk.memory_view(cell.clone(), 2),
                Some(View::window(slot, 1, 2))
            );
            assert_eq!(walk.memory_view(cell.clone(), 3), None);
            assert_eq!(walk.memory_view(cell, usize::MAX), None);
            let at = |start| Scalar::StringView(View::window(slot, start, 1));
            assert_eq!(walk.read_string(at(0)), Some(Scalar::Text(vec![255])));
            assert_eq!(walk.read_string(at(1)), None);
            assert_eq!(walk.read_string(at(2)), None);
            assert_eq!(walk.read_string(Scalar::Int(255)), None);
        });
    }

    #[test]
    fn string_data_requires_a_known_backing_address_even_when_text_is_equal() {
        with_walk(MEMORY, "text", |walk| {
            for i in 0..2 {
                walk.statement(node(walk, NodeKind::LocalDeclaration, i), 0)
                    .unwrap();
            }
            let data = node(walk, NodeKind::Call, 1);
            let arg = walk.child(data, 1).unwrap();
            let symbol = walk.facts.local(arg).unwrap();
            let original = walk.value(arg, 0).unwrap();
            let bytes = walk.read_string(original).unwrap();
            assert_eq!(bytes, Scalar::Text(vec![5, 7]));
            assert_eq!(
                walk.call(data, 0),
                Some(Scalar::Pointer(Some(Address::Cell(0, 1))))
            );
            assert_eq!(
                walk.data_pointer(data, &walk.profile.unsafe_slice_data, 0),
                None
            );
            walk.store(symbol, bytes).unwrap();
            assert_eq!(walk.call(data, 0), None);
        });
    }

    #[test]
    fn slice_data_needs_a_slice_value_as_well_as_a_slice_type() {
        let mut doc: Document = serde_json::from_str(MEMORY).unwrap();
        let window = doc
            .unit
            .as_mut()
            .unwrap()
            .functions
            .as_mut()
            .unwrap()
            .iter_mut()
            .find(|f| f.name == "window")
            .unwrap();
        // Observe the original local instead of an empty view of that local.
        let at = window
            .nodes
            .iter()
            .position(|n| {
                n.extension.as_ref() == Some(&crate::cpg::test_captures::scalars().slice_expression)
            })
            .unwrap();
        let slice = window.nodes.remove(at);
        let data = window
            .nodes
            .iter_mut()
            .find(|n| n.children.contains(&slice.id))
            .unwrap();
        data.children[1] = slice.children[0].clone();
        with_document(&doc, "window", |walk| {
            for i in 0..2 {
                walk.statement(node(walk, NodeKind::LocalDeclaration, i), 0)
                    .unwrap();
            }
            let data = node(walk, NodeKind::Call, 1);
            let symbol = walk.facts.local(walk.child(data, 1).unwrap()).unwrap();
            assert_eq!(
                walk.call(data, 0),
                Some(Scalar::Pointer(Some(Address::Cell(0, 1))))
            );
            let array = Scalar::Sequence([Scalar::Int(3), Scalar::Int(7)].into());
            walk.store(symbol, array).unwrap();
            assert_eq!(walk.call(data, 0), None);
        });
    }
}
