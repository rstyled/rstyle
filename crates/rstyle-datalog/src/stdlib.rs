//! Built-in derived Datalog relations over Rstyle's CPG fact layers.
//!
//! Because datafox evaluates library relations on demand, relations in [`STDLIB_DL`]
//! that a user query does not mention cost zero time.

use crate::emit::EmitLayers;

macro_rules! define_stdlib {
    ( $( ($name:literal, $sig:literal, $layer:expr) ),* $(,)? ) => {
        /// Documentation for derived stdlib relations.
        pub const STDLIB_SCHEMA: &[(&str, &str)] = &[
            $( ($name, $sig), )*
        ];

        const STDLIB_LAYERS: &[(&str, u32)] = &[
            $( ($name, $layer), )*
        ];

        pub(crate) fn layer_of(name: &str) -> Option<u32> {
            STDLIB_LAYERS
                .iter()
                .find(|(n, _)| *n == name)
                .map(|&(_, mask)| mask)
        }
    };
}

define_stdlib! {
    ("calls_direct", "(Caller, Callee) — direct workspace call or resolved higher-order callback", EmitLayers::FN_DETAILS | EmitLayers::CALLBACKS),
    ("reaches", "(Caller, Callee) — transitive call + callback reachability", EmitLayers::FN_DETAILS | EmitLayers::CALLBACKS),
    ("reaches_ext", "(Fn, ExtCallee) — transitive reachability to an external library call", EmitLayers::FN_DETAILS | EmitLayers::CALLBACKS),
    ("reaches_effect", "(Fn, Kind, OriginFn, Detail, Line) — direct or transitive reachability to an effect", EmitLayers::FN_DETAILS | EmitLayers::CALLBACKS),
    ("reaches_mutation", "(Fn, OriginFn, Root, FieldPath, Line) — direct or transitive reachability to an escaping mutation", EmitLayers::FN_DETAILS | EmitLayers::CALLBACKS),
    ("pdg_data_reaches", "(Fn, FromIdx, ToIdx) — transitive intra-procedural PDG data dependence", EmitLayers::PDG),
    ("pdg_dep_reaches", "(Fn, FromIdx, ToIdx) — transitive intra-procedural PDG data + control dependence", EmitLayers::PDG),
    ("param_flows_to_call", "(Fn, ParamIdx, Callee, CallLine) — parameter flows via PDG data edges into a call", EmitLayers::PDG),
    ("call_under_branch", "(Fn, BranchLine, Callee, CallLine) — call is control-dependent on a branch/match/loop", EmitLayers::PDG),
    ("cfg_reaches", "(Fn, FromNode, ToNode) — intra-procedural CFG reachability", EmitLayers::CFG),
    ("cfg_in_loop", "(Fn, Node) — CFG node on a cycle (reachable from itself)", EmitLayers::CFG),
    ("path_candidate", "(Fn, Entry, First, Then) — input facts or rules selecting ordered sites", 0),
    ("path_feasibility", "(Fn, Entry, First, Then, Status, Reason) — feasible, infeasible or unknown", EmitLayers::PATHS),
    ("path_trace", "(Fn, Entry, First, Then, Step, From, To, Kind) — ordered witness edges", EmitLayers::PATHS),
    ("path_witness", "(Fn, Entry, First, Then, Symbol, Value) — satisfying caller inputs as decimal strings", EmitLayers::PATHS),
    ("summary_path_candidate", "(Fn, Entry, First, FirstCase, Then, ThenCase) — use -1 for a plain site", 0),
    ("summary_path_feasibility", "(Fn, Entry, First, FirstCase, Then, ThenCase, Status, Reason) — check ordered sites with applied summary guards", EmitLayers::SUMMARY_PATHS),
    ("summary_path_trace", "(Fn, Entry, First, FirstCase, Then, ThenCase, Step, From, To, Kind) — ordered caller edges with summary constraints", EmitLayers::SUMMARY_PATHS),
    ("summary_path_witness", "(Fn, Entry, First, FirstCase, Then, ThenCase, Symbol, Value) — satisfying caller inputs as decimal strings", EmitLayers::SUMMARY_PATHS),
    ("summary_path_frame", "(Fn, Entry, First, FirstCase, Then, ThenCase, Endpoint, Depth, Owner, Body, Site, Kind) — application chain to the effect", EmitLayers::SUMMARY_PATHS),
    ("summary_origin", "(Fn, Node, Pos) — read of an incoming formal", EmitLayers::VALUES),
    ("value_field_source", "(Fn, Source, Read) — matching store or initializer", EmitLayers::VALUES | EmitLayers::CLOSURES),
    ("summary_closure", "(Fn, Call, Entry, Mode) — possible closure invocation", EmitLayers::VALUES | EmitLayers::CLOSURES),
    ("function_summary", "(Fn, Entry, Pos, Kind, Detail, Case) — possible effect on a formal", EmitLayers::SUMMARIES),
    ("call_summary", "(Fn, Call, Pos, Kind, Detail, Case) — applied effect on an argument", EmitLayers::SUMMARIES),
    ("summary_condition", "(Fn, Entry, Case, TestFn, Test, Truth) — conjunct of this case", EmitLayers::SUMMARIES),
    ("summary_condition_param", "(Fn, Entry, Case, Pos, Truth) — required value of a boolean formal", EmitLayers::SUMMARIES),
    ("summary_precision", "(Fn, Entry, Case, Precision, Reason) — exact/none or widened/alternative_budget", EmitLayers::SUMMARIES),
    ("summary_evidence", "(Fn, Entry, Case, Site, OriginFn, OriginSite) — application and source", EmitLayers::SUMMARIES),
    ("value_at", "(Fn, Kind, Origin, Node) — value may reach this node", EmitLayers::VALUES | EmitLayers::CLOSURES),
    ("value_pass", "(Fn, Call, Pos, Kind, Origin, Mode) — value passed to an argument or receiver", EmitLayers::VALUES | EmitLayers::CLOSURES),
    ("value_result", "(Fn, Entry, Kind, Origin) — value returned by this body", EmitLayers::VALUES | EmitLayers::CLOSURES),
    ("value_bind", "(Fn, Call, Pos, Callee, Symbol, Argument) — actual to formal", EmitLayers::VALUES),
    ("value_forward", "(Fn, Pos) — may return the value of this parameter", EmitLayers::VALUES | EmitLayers::CLOSURES),
    ("object_field", "(Fn, Kind, Origin, Member, Field) — field access by base origin", EmitLayers::VALUES | EmitLayers::CLOSURES),
    ("dominates", "(Fn, A, B) — A strictly dominates B, excluding the entry", EmitLayers::FLOW_ORDER),
    ("post_dominates", "(Fn, A, B) — A strictly post-dominates B, excluding the virtual exit", EmitLayers::FLOW_ORDER),
    ("must_precede", "(Fn, A, B) — operation A must run before B, excluding entry and exits", EmitLayers::FLOW_ORDER),
}

/// Standard derived Datalog rules over Rstyle CPG facts.
pub const STDLIB_DL: &str = rstyle_datalog_defs::STDLIB_FULL_DL;
