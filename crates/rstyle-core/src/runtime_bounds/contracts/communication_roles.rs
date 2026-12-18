//! Frontend facts for directional channels, communication choices and operand ordering.
//! Call and entry kinds distinguish source expressions from synthesized nodes.
use serde::Deserialize;
use std::collections::BTreeSet;

/// Operator names identify events. Only these guarantees license conclusions
/// about their ordering, completion, or transferred values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommunicationRule {
    /// Fixed-capacity channels block when empty/full and rendezvous at zero.
    BlockingChannels,
    ClosedSendPanics,
    ClosedReceiveDrainsThenZero,
    /// A private buffer delivers pending sends in insertion order.
    FifoDelivery,
    /// An enabled arm precludes default. Without either, the caller waits.
    BlockingSelection,
    /// Calls, receives and short-circuit operations are lexically ordered.
    /// Other sibling operations require only their own operands to complete.
    LexicalEffects,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommunicationRoles {
    #[serde(default)]
    pub rules: BTreeSet<CommunicationRule>,
    pub channel_types: String,
    pub channel_operands: String,
    pub channel_availability: String,
    pub send: String,
    pub receive: String,
    pub bidirectional: String,
    pub send_only: String,
    pub receive_only: String,
    pub length: String,
    pub capacity: String,
    pub ready_buffered_send: String,
    pub disabled_channels: Vec<String>,
    pub closed_send_cause: String,
    pub select_statement: String,
    pub select_header: String,
    pub implicit_pattern: String,
    pub default_pattern: String,
    pub operand_modes: String,
    pub call_expression: String,
    pub unary_expression: String,
    pub map_entry: String,
    pub logical_and: String,
    pub logical_or: String,
    pub dereference: String,
}
