//! Built-in declarative Datalog defect rules over Rstyle's Layer 4 flow/defect facts.
//!
//! Rule sources live in [`rstyle_datalog_defs`] so the native CLI and Cloudflare Worker
//! share a single source of truth.

pub use rstyle_datalog_defs::{DEAD_STORE_DL, IGNORED_RESULT_DL, TAINT_FLOW_DL};

/// Look up a built-in Datalog rule pack by name.
pub fn builtin_rule(name: &str) -> Option<&'static str> {
    match name {
        "taint_flow" | "taint" => Some(TAINT_FLOW_DL),
        "ignored_result" => Some(IGNORED_RESULT_DL),
        "dead_store" => Some(DEAD_STORE_DL),
        _ => None,
    }
}
