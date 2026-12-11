//! Built-in declarative Datalog defect rules over Rstyle's Layer 4 flow/defect facts.
//!
//! Each rule pack mirrors an existing `rstyle-core` defect rule in a few lines of Datalog:
//! - [`IGNORED_RESULT_DL`]: statistical outlier detection via `count(...)` aggregation.
//! - [`TAINT_FLOW_DL`]: flow-sensitive, inter-procedural taint propagation with sanitizers,
//!   conditional `when` arguments, `argv` lists, shell `-c` detection, and handler typed-parameter
//!   sources across C++, Go, Python, and Rust contract models.
//! - [`DEAD_STORE_DL`]: flow-sensitive unread-write detection via stratified negation.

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

/// Declarative flow-sensitive `dead_store` rule over `flow_write`, `flow_def_use`,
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

/// Declarative flow-sensitive, inter-procedural `taint_flow` rule over emitted C++, Go, Python,
/// and Rust taint contract facts (`taint_source`, `taint_sanitizer`, `taint_input_param`,
/// `taint_sink_*`).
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

/// Look up a built-in Datalog rule pack by name.
pub fn builtin_rule(name: &str) -> Option<&'static str> {
    match name {
        "taint_flow" | "taint" => Some(TAINT_FLOW_DL),
        "ignored_result" => Some(IGNORED_RESULT_DL),
        "dead_store" => Some(DEAD_STORE_DL),
        _ => None,
    }
}
