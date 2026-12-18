//! Frontend facts for directional channels, communication choices and operand ordering.
//! Call and entry kinds distinguish source expressions from synthesized nodes.
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommunicationRoles {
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
