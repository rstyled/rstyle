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

        const STDLIB_LAYERS: &[(&str, u16)] = &[
            $( ($name, $layer), )*
        ];

        pub(crate) fn layer_of(name: &str) -> Option<u16> {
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
}

/// Standard derived Datalog rules over Rstyle CPG facts.
pub const STDLIB_DL: &str = r#"
% Direct inter-procedural edge: workspace call OR resolved higher-order callback.
calls_direct(Caller, Callee) :- call(Caller, Callee, _, _).
calls_direct(Caller, Callee) :- callback_edge(Caller, _, Callee, _).

% Transitive call + callback closure.
reaches(A, B) :- calls_direct(A, B).
reaches(A, C) :- calls_direct(A, B), reaches(B, C).

% Direct or transitive reachability to an external library call.
reaches_ext(Fn, ExtCallee) :-
    ext_call(Fn, ExtCallee, _, _, _).
reaches_ext(Caller, ExtCallee) :-
    reaches(Caller, Fn),
    ext_call(Fn, ExtCallee, _, _, _).

% Direct or transitive reachability to any compiler/library-classified effect.
reaches_effect(Fn, Kind, Fn, Detail, Line) :-
    effect(Fn, Kind, Detail, Line).
reaches_effect(Caller, Kind, Origin, Detail, Line) :-
    reaches(Caller, Origin),
    effect(Origin, Kind, Detail, Line).

% Direct or transitive reachability to an escaping mutation.
reaches_mutation(Fn, Fn, Root, FieldPath, Line) :-
    mutation(Fn, Root, FieldPath, Line, 1, 0).
reaches_mutation(Caller, Origin, Root, FieldPath, Line) :-
    reaches(Caller, Origin),
    mutation(Origin, Root, FieldPath, Line, 1, 0).

% Intra-procedural PDG data-dependence closure.
pdg_data_reaches(Fn, A, B) :-
    pdg_edge(Fn, A, B, "data", _).
pdg_data_reaches(Fn, A, C) :-
    pdg_edge(Fn, A, B, "data", _),
    pdg_data_reaches(Fn, B, C).

% Intra-procedural PDG full dependence (data + control) closure.
pdg_dep_reaches(Fn, A, B) :-
    pdg_edge(Fn, A, B, _, _).
pdg_dep_reaches(Fn, A, C) :-
    pdg_edge(Fn, A, B, _, _),
    pdg_dep_reaches(Fn, B, C).

% Parameter flows via data dependence into a call site.
param_flows_to_call(Fn, ParamIdx, Callee, CallLine) :-
    pdg_node(Fn, ParamIdx, "param", _, _, _),
    pdg_data_reaches(Fn, ParamIdx, CallIdx),
    pdg_node(Fn, CallIdx, "call", Callee, _, CallLine).

% Call is control-dependent on a branch/match/case/loop node.
call_under_branch(Fn, BranchLine, Callee, CallLine) :-
    pdg_edge(Fn, BranchIdx, CallIdx, "ctrl", _),
    pdg_node(Fn, BranchIdx, _, _, _, BranchLine),
    pdg_node(Fn, CallIdx, "call", Callee, _, CallLine).

% Intra-procedural CFG reachability.
cfg_reaches(Fn, A, B) :-
    cfg_edge(Fn, A, B, _, _).
cfg_reaches(Fn, A, C) :-
    cfg_edge(Fn, A, B, _, _),
    cfg_reaches(Fn, B, C).

% Natural-loop membership anchored at CFG back_edges (avoids O(V^2) all-pairs cfg_reaches).
cfg_loop_fn(Fn) :-
    cfg_edge(Fn, _, _, _, "back_edge").
cfg_loop_edge(Fn, A, B) :-
    cfg_loop_fn(Fn),
    cfg_edge(Fn, A, B, _, _).
cfg_loop_bwd(Fn, Head, Head) :-
    cfg_edge(Fn, _, Head, _, "back_edge").
cfg_loop_bwd(Fn, Head, Tail) :-
    cfg_edge(Fn, Tail, Head, _, "back_edge").
cfg_loop_bwd(Fn, Head, Prev) :-
    cfg_loop_bwd(Fn, Head, Node),
    Node != Head,
    cfg_loop_edge(Fn, Prev, Node).
cfg_loop_fwd(Fn, Head, Head) :-
    cfg_edge(Fn, _, Head, _, "back_edge").
cfg_loop_fwd(Fn, Head, Next) :-
    cfg_loop_fwd(Fn, Head, Node),
    cfg_loop_edge(Fn, Node, Next),
    cfg_loop_bwd(Fn, Head, Next).

cfg_in_loop(Fn, Node) :-
    cfg_loop_fwd(Fn, _, Node).
"#;
