//! The bytes of fixed-layout values and their reads as primitives, under the producer's
//! byte-state contract. A byte is initialized with a value, initialized as part of an address,
//! uninitialized, or unknown. Only an expression whose every part is recognized has a byte
//! vector; any other shape declines. Nothing here says a read is reached or an address valid.

mod calls;
mod reads;
mod sources;

use super::{Evaluator, Integer, Kind, Scalar, TypeKind};
use crate::cpg::model::Type;
use crate::runtime_bounds::contracts::{BitDomain, ByteStates};
use serde::{Deserialize, Serialize};

/// Larger values are left to other analyses.
const MAX_BYTES: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Byte {
    /// Initialized. Its value is unknown when it belongs to an address.
    Init {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provenance: Option<Fragment>,
    },
    Uninit,
    /// No fact establishes its state.
    Unknown,
}

/// One byte of the address of the storage named by `base`, a definition or a local symbol.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fragment {
    pub base: String,
    pub index: u32,
}

impl Byte {
    fn known(value: u8) -> Self {
        Byte::Init {
            value: Some(value),
            provenance: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Little,
    Big,
}

/// How a type's bytes are laid out.
enum Layout<'a> {
    Primitive(Kind, usize),
    Array(&'a Type, u64),
    Wrapper(&'a Type),
    Address,
}

impl<'a> Evaluator<'_, '_, 'a> {
    fn states(&self) -> Option<&ByteStates> {
        self.profile.byte_states.as_ref()
    }

    fn layout(&self, ty: &'a Type) -> Option<Layout<'a>> {
        let states = self.states()?;
        if ty.key.as_deref() == Some(states.wrapper.as_str()) {
            let [argument] = ty.arguments.as_deref()? else {
                return None;
            };
            if !self.facts.standard_definition(ty.definition.as_deref()) {
                return None;
            }
            return Some(Layout::Wrapper(self.facts.type_of(argument)?));
        }
        match ty.kind {
            TypeKind::Sequence if ty.fixed == Some(true) && ty.definition.is_none() => Some(
                Layout::Array(self.facts.type_of(ty.element.as_deref()?)?, ty.length?),
            ),
            TypeKind::Reference if ty.mode.as_deref() == Some(states.reference_mode.as_str()) => {
                let target = self.facts.type_of(ty.target.as_deref()?)?;
                self.primitive_width(target)?;
                Some(Layout::Address)
            }
            _ => self
                .primitive_width(ty)
                .map(|(kind, width)| Layout::Primitive(kind, width)),
        }
    }

    /// The number of bytes in a value of the type, bounded by `MAX_BYTES`.
    fn width(&self, ty: &'a Type, depth: usize) -> Option<usize> {
        let depth = depth.checked_sub(1)?;
        let width = match self.layout(ty)? {
            Layout::Primitive(_, width) => width,
            Layout::Array(element, length) => self
                .width(element, depth)?
                .checked_mul(usize::try_from(length).ok()?)?,
            Layout::Wrapper(inner) => self.width(inner, depth)?,
            Layout::Address => self.address_width()?,
        };
        (width <= MAX_BYTES).then_some(width)
    }

    fn address_width(&self) -> Option<usize> {
        matches!(self.facts.pointer_bits, 16 | 32 | 64)
            .then_some(usize::from(self.facts.pointer_bits / 8))
    }

    /// A primitive with no padding: an integer of its own width, or a contracted domain.
    fn primitive_width(&self, ty: &Type) -> Option<(Kind, usize)> {
        if ty.definition.is_some() || ty.normalized.is_some() {
            return None;
        }
        let kind = self.primitive(ty)?;
        let bits = match kind {
            Kind::Int(integer) if integer.bits <= 64 => {
                let declared = ty.bits?;
                (declared == u32::from(integer.bits)).then_some(declared)?
            }
            Kind::Bool | Kind::Char => self.domain(ty)?.bits,
            _ => return None,
        };
        Some((kind, usize::try_from(bits / 8).ok()?))
    }

    fn domain(&self, ty: &Type) -> Option<&BitDomain> {
        let contract = self.profile.reinterpretation.as_ref()?;
        let domain = contract.domains.get(ty.key.as_ref()?)?;
        (domain.kind == ty.kind && ty.bits.is_none_or(|bits| bits == domain.bits)).then_some(domain)
    }

    /// Exactly one of the contracted byte order tokens in the target's data layout.
    fn order(&self) -> Option<Order> {
        let states = self.states()?;
        let layout = self.facts.tables.data_layout()?;
        let mut found = layout.split('-').filter_map(|token| {
            if token == states.little_endian {
                Some(Order::Little)
            } else if token == states.big_endian {
                Some(Order::Big)
            } else {
                None
            }
        });
        let order = found.next()?;
        found.next().is_none().then_some(order)
    }

    /// The bytes of an exact primitive value, when the byte order is known or irrelevant.
    fn encode(&self, value: &Scalar, kind: Kind, width: usize) -> Option<Vec<Byte>> {
        let word = match (value, kind) {
            (Scalar::Bool(b), Kind::Bool) => u64::from(*b),
            (Scalar::Int(n), Kind::Int(_) | Kind::Char) => (*n as u64) & mask(width)?,
            _ => return None,
        };
        let mut values: Vec<u8> = (0..width).map(|i| (word >> (8 * i)) as u8).collect();
        if self.ordered(&values)? == Order::Big {
            values.reverse();
        }
        Some(values.into_iter().map(Byte::known).collect())
    }

    /// The unsigned word of initialized, value-carrying bytes.
    fn decode(&self, values: &[u8]) -> Option<u64> {
        let fold = |word: u64, byte: &u8| (word << 8) | u64::from(*byte);
        match self.ordered(values)? {
            Order::Little => Some(values.iter().rev().fold(0, fold)),
            Order::Big => Some(values.iter().fold(0, fold)),
        }
    }

    /// The target's byte order, which a palindrome doesn't need.
    fn ordered(&self, values: &[u8]) -> Option<Order> {
        if values.iter().eq(values.iter().rev()) {
            return Some(Order::Little);
        }
        self.order()
    }
}

fn mask(width: usize) -> Option<u64> {
    match width {
        8 => Some(u64::MAX),
        1..8 => Some((1u64 << (8 * width)) - 1),
        _ => None,
    }
}

/// A read word as the evaluator's value of the primitive.
fn scalar(kind: Kind, word: u64) -> Option<Scalar> {
    match kind {
        Kind::Bool => Some(Scalar::Bool(word == 1)),
        Kind::Char => Some(Scalar::Int(i128::from(word))),
        Kind::Int(integer @ Integer { bits, .. }) if bits <= 64 => {
            Some(Scalar::Int(super::narrow(i128::from(word), integer)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
