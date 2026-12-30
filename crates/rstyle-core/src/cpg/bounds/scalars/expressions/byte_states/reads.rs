//! Reads of a byte vector as a primitive with no padding, conditional on reaching them.
//! An uninitialized byte makes the read invalid. Only bytes that are all initialized, with
//! values and without an address, give a word. Anything else stays unknown.

use super::super::representations::{Representation, Validity};
use super::super::{Evaluator, Kind, Node, Scalar};
use super::{Byte, Layout, scalar};

/// Expression depth of a byte vector, as for the evaluator's own values.
const DEPTH: usize = 32;

struct Reading<'a> {
    operand: &'a Node,
    kind: Kind,
    status: Validity,
    word: Option<u64>,
    bytes: Vec<Byte>,
}

impl<'a> Evaluator<'_, '_, 'a> {
    /// The value of a valid read of known bytes.
    pub(in super::super) fn read_value(&self, call: &Node, depth: usize) -> Option<Scalar> {
        let reading = self.reading(call, depth)?;
        if reading.status != Validity::Valid {
            return None;
        }
        scalar(reading.kind, reading.word?)
    }

    /// The classification of a read, with the states of the bytes it reads.
    pub(in super::super) fn byte_representation(&self, call: &Node) -> Option<Representation> {
        let reading = self.reading(call, DEPTH)?;
        Some(Representation {
            argument: reading.operand.id.clone(),
            status: reading.status,
            word: reading.word.map(|word| word.to_string()),
            bytes: Some(reading.bytes),
        })
    }

    /// A conversion or wrapper read of a source that isn't itself a primitive: a primitive
    /// source keeps the word classification.
    fn reading(&self, call: &Node, depth: usize) -> Option<Reading<'a>> {
        let operand = self.transmuted(call).or_else(|| self.assumed(call))?;
        if matches!(self.layout(self.facts.ty(operand)?)?, Layout::Primitive(..)) {
            return None;
        }
        let result = self.facts.ty(call)?;
        let Layout::Primitive(kind, _) = self.layout(result)? else {
            return None;
        };
        // Both operations preserve width. The source reader checks the final byte count.
        let bytes = self.bytes(operand, depth)?;
        let word = self.word(&bytes);
        let status = if bytes.contains(&Byte::Uninit) {
            Validity::Invalid
        } else {
            let valid = match (kind, word) {
                (_, None) => None,
                (Kind::Int(_), Some(_)) => Some(true),
                (_, Some(word)) => self.domain(result).map(|domain| domain.contains(word)),
            };
            match valid {
                Some(true) => Validity::Valid,
                Some(false) => Validity::Invalid,
                None => Validity::Unknown,
            }
        };
        let word = word.filter(|_| status != Validity::Unknown);
        Some(Reading {
            operand,
            kind,
            status,
            word,
            bytes,
        })
    }

    fn word(&self, bytes: &[Byte]) -> Option<u64> {
        let values = bytes
            .iter()
            .map(|byte| match byte {
                Byte::Init {
                    value: Some(value),
                    provenance: None,
                } => Some(*value),
                _ => None,
            })
            .collect::<Option<Vec<u8>>>()?;
        self.decode(&values)
    }

    /// An immutable array or wrapper local with no unknown byte. A read finds its
    /// initializer again, so nothing is stored.
    pub(in super::super) fn byte_declaration(
        &self,
        node: &Node,
        (pattern, init): (&Node, &Node),
        depth: usize,
    ) -> Option<()> {
        let layout = self.layout(self.facts.ty(node)?)?;
        if !matches!(layout, Layout::Array(..) | Layout::Wrapper(_)) {
            return None;
        }
        let symbol = self.binding_symbol(&[pattern])?;
        let bytes = self.bytes(init, depth)?;
        (!symbol.mutable && pattern.children.is_empty() && !bytes.contains(&Byte::Unknown))
            .then_some(())
    }
}
