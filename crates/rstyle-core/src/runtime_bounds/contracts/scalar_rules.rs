//! Semantic guarantees supplied by a trusted frontend. A matching operation key
//! alone does not establish these rules for a graph with the same shape.
use super::ScalarProfile;
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScalarRule {
    /// Omitted initializers and aggregate members recursively take their type's zero value.
    ZeroInitialization,
    /// Assignment shares storage. Missing keys yield a zero and a false presence
    /// flag. Null maps read as empty and accept deletions but reject writes.
    SharedMapsWithZeroDefault,
    /// Values box their dynamic type even for null pointers. Method sets are
    /// structural, primitives have no methods and failed probes return zero and false.
    BoxedMethodSets,
    /// A method call may implicitly obtain a receiver's address or dereference it.
    ImplicitReceiverAdjustment,
    /// A bare return can read the frame's named result variable.
    ImplicitSlotReturns,
    /// Closing preserves queued values. Receiving after draining yields zero and false.
    ClosableFifoChannels,
    /// Fixed arrays copy on assignment. Variable sequences share a backing
    /// allocation and append reuses it exactly when there is sufficient capacity.
    ArrayCopiesAndSliceViews,
    /// Pointer casts retain allocation identity. Scalar elements are packed by
    /// byte width, and raw sequence and string constructors alias their source.
    ByteAddressedViews,
    /// Text converts to independent unsigned-byte or signed 32-bit code point
    /// sequences. Invalid code points and each malformed byte map to U+FFFD.
    Utf8TextConversions,
    /// Different raw field annotations distinguish record type identities.
    FieldTagsAffectIdentity,
    /// A compiler constant for a length or capacity query skips the operand.
    UnevaluatedConstantExtents,
    /// A compiler constant for a layout query skips the operand.
    UnevaluatedConstantLayouts,
}

impl ScalarProfile {
    pub(crate) fn require(&self, rule: ScalarRule) -> Option<()> {
        self.rules.contains(&rule).then_some(())
    }
}

/// An ordered list of named, quoted attributes. The first matching value wins,
/// absent keys return empty text, and escaped values require producer decoding.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotedAttributes {
    pub separator: char,
    pub assignment: char,
    pub quote: char,
    pub escape: char,
}
