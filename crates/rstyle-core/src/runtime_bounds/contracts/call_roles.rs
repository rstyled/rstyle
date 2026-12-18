//! Frontend roles for function boundaries, registration, and unwinding.
//! Operation keys and source kinds are local to the declaring frontend.
use crate::cpg::model::TypeKind;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

/// Each rule authorizes one inference beyond the operations and edges in a capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallRule {
    /// Evaluate all operands now and discard a later invocation's result.
    SaveOperandsAtRegistration,
    /// The return type is a list of results, rather than a single tuple.
    SplitTupleResults,
    /// A return with no expression reads the frame's named result bindings.
    ImplicitSlotReturns,
    /// A handler can intercept an unwind only from the directly invoked cleanup.
    DirectCleanupHandlers,
    /// An escaping failure in an independent task terminates the process.
    FatalDetachedFailure,
    /// An unhandled failure at the program boundary reports its original value.
    ReportUnhandledPayload,
    /// Start the earliest declared initializer whose prerequisites are satisfied.
    EarliestReadyInitializer,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallRoles {
    #[serde(default)]
    pub rules: BTreeSet<CallRule>,
    pub synchronous_calls: BTreeSet<String>,
    pub detached: ScheduledCall,
    pub cleanup: ScheduledCall,
    pub results: Results,
    pub initialization: Initialization,
    pub entry: Entry,
    pub unwind: Unwind,
    pub outputs: BTreeMap<String, Output>,
}

impl CallRoles {
    pub fn scheduled_mode(&self, extension: Option<&str>) -> Option<&str> {
        let extension = extension?;
        [&self.detached, &self.cleanup]
            .into_iter()
            .find(|role| role.extension == extension)
            .map(|role| role.mode.as_str())
    }
}

/// A registration node and the mode reported for its saved invocation.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduledCall {
    pub extension: String,
    pub mode: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Results {
    pub named_slots: String,
    pub return_statement: String,
    pub expression_list: String,
    /// Omit a type when its slot has no guaranteed initial value.
    #[serde(default)]
    pub defaults: BTreeMap<TypeKind, String>,
    pub dynamic_sequence_default: Option<String>,
    pub channel_default: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Initialization {
    pub modifier: String,
    pub groups: String,
    pub assignment: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub function: String,
    pub package: String,
    pub package_declarations: String,
    pub package_name_field: String,
    pub normal_return: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unwind {
    pub causes: String,
    pub recovery_sites: String,
    pub cause_field: String,
    pub argument_field: String,
    pub null_marker: String,
    pub explicit_cause: String,
    pub argument_payload: String,
    pub null_payload: String,
    pub runtime_payload: String,
    /// Builtins guaranteed to let the same payload keep propagating.
    pub transparent_operations: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Output {
    pub separator: Option<String>,
    pub terminator: Option<String>,
}
