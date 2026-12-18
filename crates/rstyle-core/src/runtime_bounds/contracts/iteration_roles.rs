//! Frontend roles for iteration, dynamic type cases, and equality.
//! The producer distinguishes synthetic patterns from explicit discards and
//! specifies how to spell the concrete identities used in case selection.
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

/// Each optional rule commits the producer to one transfer function.
/// Merely recognizing the syntax never enables these semantics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IterationRule {
    /// Iterate from zero up to the exclusive bound. Negative bounds are empty.
    ZeroBasedCount,
    /// Byte offset and scalar value, replacing invalid bytes one at a time.
    Utf8ByteOffsets,
    /// Zero-based index, then an optional element. A discarded value is not loaded.
    IndexedSequences,
    /// A reference to a fixed sequence iterates its underlying elements.
    FixedSequenceReferences,
    UnorderedMapPairs,
    /// New keys may be visited. Deleting an unvisited key suppresses that visit.
    LiveMapUpdates,
    NullCollectionsAreEmpty,
    ChannelReceives,
    /// The producer describes binding reuse, fresh items and copy-before-post.
    BindingLifetimes,
    /// A boolean callback returns false to stop. Calling it again then faults.
    StopOnFalseWithReentryPanic,
    /// Distinct dynamic types compare unequal. Comparing two values of the
    /// same map, function or variable-length sequence type faults.
    BoxedTypeEquality,
    /// Select the first matching concrete type after parameter substitution.
    ConcreteTypeCases,
    /// References and pointers with the same target have one case identity.
    ReferenceIsPointer,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IterationRoles {
    #[serde(default)]
    pub rules: BTreeSet<IterationRule>,
    pub range_statement: String,
    pub omitted_pattern: String,
    pub max_yield_arity: usize,
    pub logical_not: String,

    /// Binding policies keyed by the declaring loop and symbol.
    pub iteration_bindings: String,
    pub reuse_binding: String,
    pub copy_binding: String,
    pub item_binding: String,

    pub stable_map_ranges: String,
    pub remove_entry: String,
    pub byte_constants: String,
    pub index_type: String,
    pub code_point_type: String,
    /// Resolved standard constant and the spelling used in literal patterns.
    pub null_operation: String,
    pub null_literal: String,

    pub type_switch: String,
    pub type_arguments_open: String,
    pub sequence_open: String,
    pub sequence_close: String,
    pub pointer_prefix: String,
    pub primitive_aliases: BTreeMap<String, String>,

    pub aggregate_comparisons: String,
    /// Map observed relation tags to facts about one pair of operands.
    pub member_relations: BTreeMap<String, MemberRelation>,
    pub ignored_field: String,
    pub conversion: String,
    pub statement_wrapper: String,
    pub equal: String,
    pub unequal: String,
}

/// An incomparable pair faults when reached. An unknown pair yields no
/// conclusion about whether a later member will be evaluated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberRelation {
    Equal,
    Unequal,
    Incomparable,
    Unknown,
}
