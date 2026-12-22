//! Zero-dependency Datalog stdlib rules, built-in defect rules, and Rust effect paths
//! shared by both the native `rstyle-datalog` CLI and the `wasm32` Cloudflare Worker.

macro_rules! stdlib_rsfact {
    () => {
        r#"
% Direct inter-procedural edge: workspace call.
calls_direct(Caller, Callee) :- call(Caller, Callee, _, _).

% Transitive call closure.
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
"#
    };
}

/// Standard derived Datalog rules over `RSFACT` derived function facts (shared by CLI and Worker).
pub const STDLIB_RSFACT_DL: &str = stdlib_rsfact!();

/// Full standard derived Datalog rules over `compat.cpg` documents (extends [`STDLIB_RSFACT_DL`]
/// with callbacks, control-flow reachability, loops and execution order).
pub const STDLIB_FULL_DL: &str = concat!(
    stdlib_rsfact!(),
    r#"
% Resolved higher-order callback edges (document-level).
calls_direct(Caller, Callee) :- callback_edge(Caller, _, Callee, _).

% Strict transitive closures. The core stores each tree as node -> parent.
% The public relations put the dominator or earlier operation first.
dominates(Fn, A, B) :- flow_idom(Fn, A, B).
dominates(Fn, A, C) :- flow_idom(Fn, A, B), dominates(Fn, B, C).

post_dominates(Fn, A, B) :- flow_ipdom(Fn, A, B).
post_dominates(Fn, A, C) :- flow_ipdom(Fn, A, B), post_dominates(Fn, B, C).

must_precede(Fn, A, B) :- flow_execution(Fn, A, B).
must_precede(Fn, A, C) :- flow_execution(Fn, A, B), must_precede(Fn, B, C).

% Generic provenance is separate from the text and sanitizer policy of flow_hop.
value_at(F, K, O, N) :- value_seed(F, K, O, N).
value_at(F, "component", Slot, Slot) :- value_component(F, _, _, Slot).
value_at(F, K, O, N) :- value_step(F, Prev, N, _), value_at(F, K, O, Prev).

% Only join stores to loads of the same member on a common base object.
object_field(F, K, O, M, N) :-
    value_field(F, N, Base, M), M != "", value_at(F, K, O, Base).
% A projected input is a distinct value. Its base alone is not its origin.
value_at(F, "field", N, N) :-
    value_initial(F, N), object_field(F, BK, _, _, N), BK != "record".
value_field_source(F, Init, N) :-
    value_initial(F, N), object_field(F, "record", Record, M, N),
    value_member(F, Record, M, Init).
value_field_source(F, W, N) :-
    value_field_flow(F, W, N), object_field(F, BK, B, M, W),
    object_field(F, BK, B, M, N).
value_at(F, K, O, N) :- value_field_source(F, W, N), value_at(F, K, O, W).

value_pass(F, Call, Pos, K, O, Mode) :-
    value_argument(F, Call, Pos, A), value_mode(F, A, Mode), value_at(F, K, O, A).
value_result(F, Entry, K, O) :-
    value_return(F, Entry, R), value_at(F, K, O, R).
value_bind(F, Call, Pos, Callee, Sym, A) :-
    value_call(F, Call, Callee), Callee != "", value_argument(F, Call, Pos, A),
    value_param(Callee, Pos, Sym, _).

% Reapply a returned formal only to the actual at the matching call. A closure
% returning a captured value cannot make its enclosing function forward it.
value_forward(F, Pos) :-
    value_entry(F, E), value_result(F, E, "param", Sym), value_param(F, Pos, Sym, _).
value_at(F, K, O, Call) :-
    value_bind(F, Call, Pos, Callee, _, A), value_forward(Callee, Pos), value_at(F, K, O, A).

% A direct invocation evaluates to the closure result. A callback result
% need not be the result of the library function that invokes it.
value_at(F, K, O, Call) :-
    closure_invoke(F, Call, Closure, "direct"), closure_entry(F, Closure, Entry),
    value_result(F, Entry, K, O).

value_at(F, K, O, Call) :-
    value_callee(F, Call, Head), value_at(F, "closure", Closure, Head),
    closure_entry(F, Closure, Entry), value_result(F, Entry, K, O).

% Formal roots and known invocations for conditional summaries. In particular,
% returning a closure value does not execute its body.
summary_origin(F, N, P) :-
    value_seed(F, "param", Sym, N), value_param(F, P, Sym, _).
summary_closure(F, Call, Entry, Mode) :-
    closure_invoke(F, Call, Closure, Mode), closure_entry(F, Closure, Entry).
summary_closure(F, Call, Entry, "direct") :-
    value_callee(F, Call, Head), value_at(F, "closure", Closure, Head),
    closure_entry(F, Closure, Entry).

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
"#
);

/// Stdlib relations that require whole-repository evaluation (cannot be evaluated per-function).
pub const CROSS_FN_STDLIB: &[&str] = &[
    "reaches",
    "reaches_ext",
    "reaches_effect",
    "reaches_mutation",
    "value_at",
    "value_pass",
    "value_result",
    "value_bind",
    "value_forward",
    "object_field",
    "value_field_source",
    "summary_closure",
];

/// Declarative statistical `ignored_result` rule (defaults: `min_calls = 5`, `min_used_percent = 90`).
pub const IGNORED_RESULT_DL: &str = r#"
callee_total(Callee, count(Site)) :-
    result_use(Site, _, Callee, _, _, _).

callee_used(Callee, count(Site)) :-
    result_use(Site, _, Callee, _, _, 0).

ignored_result(Fn, Callee, Name, Line, Used, Total) :-
    result_use(_, Fn, Callee, Name, Line, 1),
    callee_total(Callee, Total),
    callee_used(Callee, Used),
    Total >= 5,
    (Used * 100) >= (Total * 90).

ignored_result(Fn, Callee, Name, Line, Used, Total)
"#;

/// Declarative flow-sensitive `dead_store` rule over raw CPG `flow_write`, `flow_def_use`,
/// and `flow_unreliable_sym`.
pub const DEAD_STORE_DL: &str = r#"
has_live_read(Fn, WriteNode, SymId) :-
    flow_def_use(Fn, WriteNode, _, SymId, _).

dead_store(Fn, SymName, Line) :-
    flow_write(Fn, WriteNode, SymId, SymName, Line),
    !has_live_read(Fn, WriteNode, SymId),
    !flow_unreliable_sym(Fn, SymId),
    notMatchesRegex(SymName, "^_").

dead_store(Fn, SymName, Line)
"#;

/// Declarative `dead_store` rule over pre-computed `RSFACT` `defect` records.
pub const RSFACT_DEAD_STORE_DL: &str = r#"
dead_store(Fn, Line, Message) :-
    defect(Fn, "dead_store", _, Line, Message).

dead_store(Fn, Line, Message)
"#;

/// Declarative flow-sensitive, inter-procedural `taint_flow` rule over taint contract facts
/// (`taint_source`, `taint_sanitizer`, `taint_input_param`, `taint_sink_*`).
pub const TAINT_FLOW_DL: &str = r#"
% --- Flow-sensitive + demand-driven context-sensitive inter-procedural propagation ---
is_workspace_fn(Fn) :-
    fn_def(Fn, _, _, _, _, _, _, _).

is_sanitizer_call(Fn, CallIdx) :-
    taint_sanitizer(Ns, Key),
    flow_call_key(Fn, CallIdx, Key),
    flow_call(Fn, CallIdx, Ns, _, _, _, _).

source_call(Fn, CallIdx, SrcOp) :-
    taint_source(Ns, SrcOp),
    flow_call_key(Fn, CallIdx, SrcOp),
    flow_call(Fn, CallIdx, Ns, _, _, _, _).

input_param(Fn, ParamPos, TypeOp) :-
    taint_input_param(Ns, TypeOp, WithOp),
    flow_typed_param(Fn, Ns, ParamPos, TypeOp, _),
    flow_typed_param(Fn, Ns, _, WithOp, _).

% Demand set: compute backward return summaries only for functions reachable from taint.
need_ret(Fn) :-
    source_call(Fn, _, _).

need_ret(Fn) :-
    input_param(Fn, _, _).

need_ret(Fn) :-
    fn_returns_own_taint(Selected, _),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx).

need_ret(Selected) :-
    tainted_any_arg(Caller, CallIdx, _, _),
    flow_call(Caller, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Caller, CallIdx),
    is_workspace_fn(Selected).

need_ret(Selected) :-
    tainted_unplaced(Caller, CallIdx, _),
    flow_call(Caller, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Caller, CallIdx),
    is_workspace_fn(Selected).

need_ret(Selected) :-
    reaches_ret(Fn, CallIdx),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    is_workspace_fn(Selected).

% 1. Demand-driven backward reachability from "return":
%    reaches_ret(Fn, CallIdx) and fn_passes_param(Fn, ParamPos).
fn_passes_param(Fn, ParamPos) :-
    need_ret(Fn),
    flow_hop(Fn, "param", ParamPos, "return", _, _).

reaches_ret(Fn, CallIdx) :-
    need_ret(Fn),
    flow_hop(Fn, "result", CallIdx, "return", _, _).

ret_ext_call(Fn, ToCall) :-
    reaches_ret(Fn, ToCall),
    flow_call(Fn, ToCall, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, ToCall),
    !is_workspace_fn(Selected).

ret_ws_arg(Fn, ToCall, ToPos) :-
    reaches_ret(Fn, ToCall),
    flow_call(Fn, ToCall, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, ToCall),
    fn_passes_param(Selected, ToPos).

ret_ws_any(Fn, ToCall) :-
    reaches_ret(Fn, ToCall),
    flow_call(Fn, ToCall, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, ToCall),
    fn_passes_param(Selected, _).

reaches_ret(Fn, FromCall) :-
    ret_ext_call(Fn, ToCall),
    flow_hop(Fn, "result", FromCall, "arg", ToCall, _).

reaches_ret(Fn, FromCall) :-
    ret_ext_call(Fn, ToCall),
    flow_hop_elem(Fn, "result", FromCall, ToCall, _, _).

reaches_ret(Fn, FromCall) :-
    ret_ext_call(Fn, ToCall),
    flow_hop(Fn, "result", FromCall, "unplaced", ToCall, _).

reaches_ret(Fn, FromCall) :-
    ret_ws_arg(Fn, ToCall, ToPos),
    flow_hop(Fn, "result", FromCall, "arg", ToCall, ToPos).

reaches_ret(Fn, FromCall) :-
    ret_ws_arg(Fn, ToCall, ToPos),
    flow_hop_elem(Fn, "result", FromCall, ToCall, ToPos, _).

reaches_ret(Fn, FromCall) :-
    ret_ws_any(Fn, ToCall),
    flow_hop(Fn, "result", FromCall, "unplaced", ToCall, _).

fn_passes_param(Fn, ParamPos) :-
    ret_ext_call(Fn, ToCall),
    flow_hop(Fn, "param", ParamPos, "arg", ToCall, _).

fn_passes_param(Fn, ParamPos) :-
    ret_ext_call(Fn, ToCall),
    flow_hop_elem(Fn, "param", ParamPos, ToCall, _, _).

fn_passes_param(Fn, ParamPos) :-
    ret_ext_call(Fn, ToCall),
    flow_hop(Fn, "param", ParamPos, "unplaced", ToCall, _).

fn_passes_param(Fn, ParamPos) :-
    ret_ws_arg(Fn, ToCall, ToPos),
    flow_hop(Fn, "param", ParamPos, "arg", ToCall, ToPos).

fn_passes_param(Fn, ParamPos) :-
    ret_ws_arg(Fn, ToCall, ToPos),
    flow_hop_elem(Fn, "param", ParamPos, ToCall, ToPos, _).

fn_passes_param(Fn, ParamPos) :-
    ret_ws_any(Fn, ToCall),
    flow_hop(Fn, "param", ParamPos, "unplaced", ToCall, _).

% 2. Own-origin return summaries: never polluted by arbitrary callers' arguments.
fn_returns_own_taint(Fn, SrcOp) :-
    source_call(Fn, CallIdx, SrcOp),
    reaches_ret(Fn, CallIdx).

fn_returns_own_taint(Fn, TypeOp) :-
    input_param(Fn, ParamPos, TypeOp),
    fn_passes_param(Fn, ParamPos).

fn_returns_own_taint(Fn, SrcOp) :-
    fn_returns_own_taint(Selected, SrcOp),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    reaches_ret(Fn, CallIdx).

% 3. Forward taint propagation from actual origins + context-sensitive returns.
tainted_result(Fn, CallIdx, SrcOp) :-
    source_call(Fn, CallIdx, SrcOp).

tainted_result(Fn, CallIdx, SrcOp) :-
    fn_returns_own_taint(Selected, SrcOp),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx).

tainted_param(Fn, ParamPos, TypeOp) :-
    input_param(Fn, ParamPos, TypeOp).

tainted_param(Callee, ArgPos, SrcOp) :-
    tainted_any_arg(Caller, CallIdx, ArgPos, SrcOp),
    flow_call(Caller, CallIdx, _, _, Callee, _, _),
    is_workspace_fn(Callee).

tainted_arg(Fn, ToCall, ToPos, SrcOp) :-
    tainted_result(Fn, FromCall, SrcOp),
    flow_hop(Fn, "result", FromCall, "arg", ToCall, ToPos).

tainted_arg(Fn, ToCall, ToPos, SrcOp) :-
    tainted_param(Fn, ParamPos, SrcOp),
    flow_hop(Fn, "param", ParamPos, "arg", ToCall, ToPos).

tainted_elem(Fn, ToCall, ToPos, ElemIdx, SrcOp) :-
    tainted_result(Fn, FromCall, SrcOp),
    flow_hop_elem(Fn, "result", FromCall, ToCall, ToPos, ElemIdx).

tainted_elem(Fn, ToCall, ToPos, ElemIdx, SrcOp) :-
    tainted_param(Fn, ParamPos, SrcOp),
    flow_hop_elem(Fn, "param", ParamPos, ToCall, ToPos, ElemIdx).

tainted_unplaced(Fn, ToCall, SrcOp) :-
    tainted_result(Fn, FromCall, SrcOp),
    flow_hop(Fn, "result", FromCall, "unplaced", ToCall, _).

tainted_unplaced(Fn, ToCall, SrcOp) :-
    tainted_param(Fn, ParamPos, SrcOp),
    flow_hop(Fn, "param", ParamPos, "unplaced", ToCall, _).

tainted_any_arg(Fn, CallIdx, ArgPos, SrcOp) :-
    tainted_arg(Fn, CallIdx, ArgPos, SrcOp).

tainted_any_arg(Fn, CallIdx, ArgPos, SrcOp) :-
    tainted_elem(Fn, CallIdx, ArgPos, _, SrcOp).

tainted_result(Fn, CallIdx, SrcOp) :-
    tainted_any_arg(Fn, CallIdx, _, SrcOp),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    !is_workspace_fn(Selected).

tainted_result(Fn, CallIdx, SrcOp) :-
    tainted_unplaced(Fn, CallIdx, SrcOp),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    !is_workspace_fn(Selected).

tainted_result(Fn, CallIdx, SrcOp) :-
    tainted_any_arg(Fn, CallIdx, ArgPos, SrcOp),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    fn_passes_param(Selected, ArgPos).

tainted_result(Fn, CallIdx, SrcOp) :-
    tainted_unplaced(Fn, CallIdx, SrcOp),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    fn_passes_param(Selected, _).

% 4. Sink matching (general, source-restricted, `when` parameter, `argv`, and shell `-c`).
taint_finding(Fn, Key, Line, Risk, Cwe) :-
    tainted_any_arg(Fn, CallIdx, ArgPos, _),
    flow_call(Fn, CallIdx, Ns, _, _, _, Line),
    flow_call_key(Fn, CallIdx, Key),
    taint_sink_any(Ns, Key, ArgPos, Risk, Cwe).

taint_finding(Fn, Key, Line, Risk, Cwe) :-
    tainted_any_arg(Fn, CallIdx, ArgPos, SrcOp),
    flow_call(Fn, CallIdx, Ns, _, _, _, Line),
    flow_call_key(Fn, CallIdx, Key),
    taint_sink_only(Ns, Key, ArgPos, SrcOp, Risk, Cwe).

taint_finding(Fn, Key, Line, Risk, Cwe) :-
    tainted_any_arg(Fn, CallIdx, ArgPos, _),
    flow_call(Fn, CallIdx, Ns, _, _, _, Line),
    flow_call_key(Fn, CallIdx, Key),
    taint_sink_when(Ns, Key, ArgPos, Param, Lit, Risk, Cwe),
    flow_named(Fn, CallIdx, Param, Lit).

% `argv` sinks: element 0 of a written list OR a string argument.
taint_finding(Fn, Key, Line, Risk, Cwe) :-
    tainted_elem(Fn, CallIdx, ArgPos, 0, _),
    flow_call(Fn, CallIdx, Ns, _, _, _, Line),
    flow_call_key(Fn, CallIdx, Key),
    taint_sink_argv(Ns, Key, ArgPos, Risk, Cwe).

taint_finding(Fn, Key, Line, Risk, Cwe) :-
    tainted_arg(Fn, CallIdx, ArgPos, _),
    flow_string_arg(Fn, CallIdx, ArgPos),
    flow_call(Fn, CallIdx, Ns, _, _, _, Line),
    flow_call_key(Fn, CallIdx, Key),
    taint_sink_argv(Ns, Key, ArgPos, Risk, Cwe).

% Shell `-c` sinks: separate args (NameAt, FlagAt="-c", CodeAt=tainted)
% OR list elements (elem 0=shell, elem 1="-c", elem 2=tainted) at NameAt.
taint_finding(Fn, Key, Line, "command injection", "CWE-78") :-
    tainted_arg(Fn, CallIdx, CodeAt, _),
    flow_call(Fn, CallIdx, Ns, _, _, _, Line),
    flow_call_key(Fn, CallIdx, Key),
    taint_sink_shell(Ns, Key, NameAt, FlagAt, CodeAt),
    flow_literal(Fn, CallIdx, NameAt, Prog),
    matchesRegex(Prog, "(^|/)(sh|bash|dash|ksh|zsh)$"),
    flow_literal(Fn, CallIdx, FlagAt, "-c").

taint_finding(Fn, Key, Line, "command injection", "CWE-78") :-
    tainted_elem(Fn, CallIdx, NameAt, 2, _),
    flow_call(Fn, CallIdx, Ns, _, _, _, Line),
    flow_call_key(Fn, CallIdx, Key),
    taint_sink_shell(Ns, Key, NameAt, _, _),
    flow_list_lit(Fn, CallIdx, NameAt, 0, Prog),
    matchesRegex(Prog, "(^|/)(sh|bash|dash|ksh|zsh)$"),
    flow_list_lit(Fn, CallIdx, NameAt, 1, "-c").

taint_finding(Fn, SinkOp, Line, Risk, Cwe)
"#;

/// Built-in Rust standard/ecosystem effect path prefixes shared across CLI and Worker.
pub const RUST_EFFECT_PATHS: &[(&str, &str)] = &[
    ("std::fs::", "io"),
    ("std::io::", "io"),
    ("std::env::set_var", "io"),
    ("std::path::Path::exists", "io"),
    ("std::path::Path::try_exists", "io"),
    ("std::path::Path::is_file", "io"),
    ("std::path::Path::is_dir", "io"),
    ("std::path::Path::metadata", "io"),
    ("std::path::Path::canonicalize", "io"),
    ("std::path::Path::read_dir", "io"),
    ("std::process::Command::output", "io"),
    ("std::process::Command::spawn", "io"),
    ("std::process::Command::status", "io"),
    ("std::process::exit", "io"),
    ("std::process::abort", "io"),
    ("std::net::TcpStream::", "network"),
    ("std::net::TcpListener::", "network"),
    ("std::net::UdpSocket::", "network"),
    ("reqwest::", "network"),
    ("tokio::net::", "network"),
    ("hyper::", "network"),
    ("std::time::SystemTime::now", "time"),
    ("std::time::Instant::now", "time"),
    ("rand::", "random"),
    ("core::panicking::", "panic"),
    ("std::panicking::", "panic"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_defs_are_consistent() {
        assert!(STDLIB_FULL_DL.starts_with(STDLIB_RSFACT_DL));
        assert!(STDLIB_RSFACT_DL.contains("reaches_ext"));
        assert!(CROSS_FN_STDLIB.contains(&"reaches_ext"));
        assert!(!IGNORED_RESULT_DL.is_empty());
        assert!(!DEAD_STORE_DL.is_empty());
        assert!(!RSFACT_DEAD_STORE_DL.is_empty());
        assert!(!TAINT_FLOW_DL.is_empty());
        assert!(!RUST_EFFECT_PATHS.is_empty());
    }
}
