//! Built-in derived Datalog relations over Rstyle's CPG fact layers.
//!
//! Because datafox evaluates library relations on demand, relations in [`STDLIB_DL`]
//! that a user query does not mention cost zero time.

/// Documentation for derived stdlib relations.
pub const STDLIB_SCHEMA: &[(&str, &str)] = &[
    (
        "calls_direct",
        "(Caller, Callee) — direct workspace call or resolved higher-order callback",
    ),
    (
        "reaches",
        "(Caller, Callee) — transitive call + callback reachability",
    ),
    (
        "reaches_effect",
        "(Fn, Kind, OriginFn, Detail, Line) — direct or transitive reachability to an effect",
    ),
    (
        "reaches_mutation",
        "(Fn, OriginFn, Root, FieldPath, Line) — direct or transitive reachability to an escaping mutation",
    ),
    (
        "pdg_data_reaches",
        "(Fn, FromIdx, ToIdx) — transitive intra-procedural PDG data dependence",
    ),
    (
        "pdg_dep_reaches",
        "(Fn, FromIdx, ToIdx) — transitive intra-procedural PDG data + control dependence",
    ),
    (
        "param_flows_to_call",
        "(Fn, ParamIdx, Callee, CallLine) — parameter flows via PDG data edges into a call",
    ),
    (
        "call_under_branch",
        "(Fn, BranchLine, Callee, CallLine) — call is control-dependent on a branch/match/loop",
    ),
    (
        "cfg_reaches",
        "(Fn, FromNode, ToNode) — intra-procedural CFG reachability",
    ),
    (
        "cfg_in_loop",
        "(Fn, Node) — CFG node on a cycle (reachable from itself)",
    ),
];

/// Standard derived Datalog rules over Rstyle CPG facts.
pub const STDLIB_DL: &str = r#"
% Direct inter-procedural edge: workspace call OR resolved higher-order callback.
calls_direct(Caller, Callee) :- call(Caller, Callee, _, _).
calls_direct(Caller, Callee) :- callback_edge(Caller, _, Callee, _).

% Transitive call + callback closure.
reaches(A, B) :- calls_direct(A, B).
reaches(A, C) :- calls_direct(A, B), reaches(B, C).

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

% Intra-procedural CFG reachability and loop detection.
cfg_reaches(Fn, A, B) :-
    cfg_edge(Fn, A, B, _, _).
cfg_reaches(Fn, A, C) :-
    cfg_edge(Fn, A, B, _, _),
    cfg_reaches(Fn, B, C).

cfg_in_loop(Fn, Node) :-
    cfg_reaches(Fn, Node, Node).
"#;
