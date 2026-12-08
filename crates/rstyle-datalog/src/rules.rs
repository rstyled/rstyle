//! Built-in declarative Datalog defect rules over Rstyle's Layer 4 flow/defect facts.
//!
//! Each rule pack mirrors an existing `rstyle-core` defect rule in a few lines of Datalog:
//! - [`IGNORED_RESULT_DL`]: statistical outlier detection via `count(...)` aggregation.
//! - [`TAINT_FLOW_DL`]: flow-sensitive, inter-procedural taint propagation with sanitizers
//!   and handler typed-parameter sources (Go & C++ contract facts included).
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

/// Declarative flow-sensitive `dead_store` rule over `flow_write` + `flow_def_use`.
pub const DEAD_STORE_DL: &str = r#"
has_live_read(Fn, WriteNode, SymId) :-
    flow_def_use(Fn, WriteNode, _, SymId, _).

dead_store(Fn, SymName, Line) :-
    flow_write(Fn, WriteNode, SymId, SymName, Line),
    !has_live_read(Fn, WriteNode, SymId),
    notMatchesRegex(SymName, "^_").

dead_store(Fn, SymName, Line)
"#;

/// Declarative flow-sensitive, inter-procedural `taint_flow` rule with Go + C++ models.
///
/// Tracks:
/// 1. Direct source calls (`taint_source`) and handler typed-parameter inputs (`taint_input_param`).
/// 2. Intra-procedural flow through `flow_hop`, stopping at `taint_sanitizer`.
/// 3. Inter-procedural summaries: functions returning tainted values (`fn_returns_taint`)
///    and callers passing tainted arguments into callees (`tainted_param`).
/// 4. Sink-specific source restrictions (`taint_sink_only` vs `taint_sink_any`).
pub const TAINT_FLOW_DL: &str = r#"
% --- C++ taint models (from rstyle-core/src/cpg/contracts/taint/cxx.toml) ---
taint_source("cxx", "getenv").
taint_source("cxx", "secure_getenv").
taint_source("cxx", "fgets").
taint_source("cxx", "gets").
taint_source("cxx", "getline").
taint_source("cxx", "recv").
taint_source("cxx", "read").

taint_sink_any("cxx", "system", 0, "command injection", "CWE-78").
taint_sink_any("cxx", "popen", 0, "command injection", "CWE-78").
taint_sink_any("cxx", "fopen", 0, "path traversal", "CWE-22").
taint_sink_any("cxx", "open", 0, "path traversal", "CWE-22").
taint_sink_any("cxx", "remove", 0, "path traversal", "CWE-22").

% --- Go taint models (from rstyle-core/src/cpg/contracts/taint/go.toml) ---
taint_source("go", "net/url.Values.Get").
taint_source("go", "net/http.Request.FormValue").
taint_source("go", "net/http.Request.PostFormValue").
taint_source("go", "net/http.Header.Get").
taint_source("go", "os.Getenv").
taint_source("go", "os.LookupEnv").
taint_source("go", "io.ReadAll").
taint_source("go", "io/ioutil.ReadAll").

taint_sanitizer("go", "io.LimitReader").
taint_sanitizer("go", "net/http.MaxBytesReader").
taint_sanitizer("go", "net/http.Client.Do").
taint_sanitizer("go", "net/http.Client.Get").
taint_sanitizer("go", "net/http.Client.Head").
taint_sanitizer("go", "net/http.Client.Post").
taint_sanitizer("go", "net/http.Client.PostForm").
taint_sanitizer("go", "net/http.Get").
taint_sanitizer("go", "net/http.Head").
taint_sanitizer("go", "net/http.Post").
taint_sanitizer("go", "net/http.PostForm").

taint_input_param("go", "net/http.Request", "net/http.ResponseWriter").

taint_sink_only("go", "io.ReadAll", 0, "net/http.Request", "unbounded read", "CWE-400").
taint_sink_only("go", "io/ioutil.ReadAll", 0, "net/http.Request", "unbounded read", "CWE-400").
taint_sink_only("go", "map key", 0, "net/http.Request", "unbounded growth", "CWE-770").

taint_sink_any("go", "database/sql.DB.Exec", 1, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.DB.Query", 1, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.DB.QueryRow", 1, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.DB.Prepare", 1, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.Tx.Exec", 1, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.Tx.Query", 1, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.Tx.QueryRow", 1, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.Tx.Prepare", 1, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.DB.ExecContext", 2, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.DB.QueryContext", 2, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.DB.QueryRowContext", 2, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.DB.PrepareContext", 2, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.Tx.ExecContext", 2, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.Tx.QueryContext", 2, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.Tx.QueryRowContext", 2, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.Tx.PrepareContext", 2, "SQL injection", "CWE-89").
taint_sink_any("go", "net/http.Get", 0, "SSRF", "CWE-918").
taint_sink_any("go", "net/http.Post", 0, "SSRF", "CWE-918").
taint_sink_any("go", "net/http.PostForm", 0, "SSRF", "CWE-918").
taint_sink_any("go", "net/http.Client.Get", 1, "SSRF", "CWE-918").
taint_sink_any("go", "net/http.Client.Post", 1, "SSRF", "CWE-918").
taint_sink_any("go", "net/http.Client.PostForm", 1, "SSRF", "CWE-918").
taint_sink_any("go", "os/exec.Command", 0, "command injection", "CWE-78").
taint_sink_any("go", "os/exec.CommandContext", 1, "command injection", "CWE-78").
taint_sink_any("go", "html/template.Template.Parse", 1, "template injection", "CWE-1336").
taint_sink_any("go", "text/template.Template.Parse", 1, "template injection", "CWE-1336").
taint_sink_any("go", "os.Open", 0, "path traversal", "CWE-22").
taint_sink_any("go", "os.OpenFile", 0, "path traversal", "CWE-22").
taint_sink_any("go", "os.Create", 0, "path traversal", "CWE-22").
taint_sink_any("go", "os.WriteFile", 0, "path traversal", "CWE-22").
taint_sink_any("go", "io/ioutil.WriteFile", 0, "path traversal", "CWE-22").

% --- Flow-sensitive + inter-procedural propagation ---
is_workspace_fn(Fn) :-
    fn_def(Fn, _, _, _, _, _, _, _).

is_sanitizer_call(Fn, CallIdx) :-
    flow_call(Fn, CallIdx, Ns, _, _, Op, _),
    taint_sanitizer(Ns, Op).

% 1. Base tainted results: source calls + workspace callees that return tainted values.
tainted_result(Fn, CallIdx, SrcOp) :-
    flow_call(Fn, CallIdx, Ns, _, _, SrcOp, _),
    taint_source(Ns, SrcOp).

tainted_result(Fn, CallIdx, SrcOp) :-
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    fn_returns_taint(Selected, SrcOp).

% 2. Base tainted parameters: handler inputs (e.g. *http.Request paired with ResponseWriter)
%    plus inter-procedural taint passed by callers.
tainted_param(Fn, ParamPos, TypeOp) :-
    flow_typed_param(Fn, Ns, ParamPos, TypeOp, _),
    taint_input_param(Ns, TypeOp, WithOp),
    flow_typed_param(Fn, Ns, _, WithOp, _).

tainted_param(Callee, ArgPos, SrcOp) :-
    tainted_arg(Caller, CallIdx, ArgPos, SrcOp),
    flow_call(Caller, CallIdx, _, _, Callee, _, _),
    is_workspace_fn(Callee).

% 3. Propagate through flow_hop to call arguments (and through non-sanitizer library calls).
tainted_arg(Fn, ToCall, ToPos, SrcOp) :-
    tainted_result(Fn, FromCall, SrcOp),
    flow_hop(Fn, "result", FromCall, "arg", ToCall, ToPos).

tainted_arg(Fn, ToCall, ToPos, SrcOp) :-
    tainted_param(Fn, ParamPos, SrcOp),
    flow_hop(Fn, "param", ParamPos, "arg", ToCall, ToPos).

tainted_result(Fn, CallIdx, SrcOp) :-
    tainted_arg(Fn, CallIdx, _, SrcOp),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    !is_workspace_fn(Selected).

% 4. Inter-procedural return summaries (direct source return or param-to-return passthrough).
fn_returns_taint(Fn, SrcOp) :-
    tainted_result(Fn, CallIdx, SrcOp),
    flow_hop(Fn, "result", CallIdx, "return", _, _).

fn_returns_taint(Fn, SrcOp) :-
    tainted_param(Fn, ParamPos, SrcOp),
    flow_hop(Fn, "param", ParamPos, "return", _, _).

% 5. Sink matching (general sinks + source-restricted sinks).
taint_finding(Fn, SinkOp, Line, Risk, Cwe) :-
    tainted_arg(Fn, CallIdx, ArgPos, _),
    flow_call(Fn, CallIdx, Ns, _, _, SinkOp, Line),
    taint_sink_any(Ns, SinkOp, ArgPos, Risk, Cwe).

taint_finding(Fn, SinkOp, Line, Risk, Cwe) :-
    tainted_arg(Fn, CallIdx, ArgPos, SrcOp),
    flow_call(Fn, CallIdx, Ns, _, _, SinkOp, Line),
    taint_sink_only(Ns, SinkOp, ArgPos, SrcOp, Risk, Cwe).

taint_finding(Fn, "os/exec.Command", Line, "command injection", "CWE-78") :-
    tainted_arg(Fn, CallIdx, 2, _),
    flow_call(Fn, CallIdx, "go", _, _, "os/exec.Command", Line),
    flow_literal(Fn, CallIdx, 0, Prog),
    matchesRegex(Prog, "(^|/)(sh|bash|dash|ksh|zsh)$"),
    flow_literal(Fn, CallIdx, 1, "-c").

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
