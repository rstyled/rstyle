//! Frontend roles for iteration, dynamic type cases, and equality.
//! The producer distinguishes synthetic patterns from explicit discards and
//! specifies how to spell the concrete identities used in case selection.
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IterationRoles {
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
    pub ignored_field: String,
    pub conversion: String,
    pub statement_wrapper: String,
    pub equal: String,
    pub unequal: String,
}
