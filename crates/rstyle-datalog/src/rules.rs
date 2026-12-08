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

/// Declarative flow-sensitive, inter-procedural `taint_flow` rule with C++, Go, Python, and Rust models.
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
taint_sink_any("cxx", "execl", 0, "command injection", "CWE-78").
taint_sink_any("cxx", "execlp", 0, "command injection", "CWE-78").
taint_sink_any("cxx", "execle", 0, "command injection", "CWE-78").
taint_sink_any("cxx", "execv", 0, "command injection", "CWE-78").
taint_sink_any("cxx", "execvp", 0, "command injection", "CWE-78").
taint_sink_any("cxx", "execve", 0, "command injection", "CWE-78").
taint_sink_any("cxx", "fopen", 0, "path traversal", "CWE-22").
taint_sink_any("cxx", "freopen", 0, "path traversal", "CWE-22").
taint_sink_any("cxx", "open", 0, "path traversal", "CWE-22").
taint_sink_any("cxx", "remove", 0, "path traversal", "CWE-22").
taint_sink_any("cxx", "unlink", 0, "path traversal", "CWE-22").
taint_sink_any("cxx", "rmdir", 0, "path traversal", "CWE-22").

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
taint_sink_any("go", "database/sql.Conn.ExecContext", 2, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.Conn.QueryContext", 2, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.Conn.QueryRowContext", 2, "SQL injection", "CWE-89").
taint_sink_any("go", "database/sql.Conn.PrepareContext", 2, "SQL injection", "CWE-89").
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
taint_sink_shell("go", "os/exec.Command", 0, 1, 2).
taint_sink_shell("go", "os/exec.CommandContext", 1, 2, 3).
taint_sink_any("go", "html/template.Template.Parse", 1, "template injection", "CWE-1336").
taint_sink_any("go", "text/template.Template.Parse", 1, "template injection", "CWE-1336").
taint_sink_any("go", "os.Open", 0, "path traversal", "CWE-22").
taint_sink_any("go", "os.OpenFile", 0, "path traversal", "CWE-22").
taint_sink_any("go", "os.Create", 0, "path traversal", "CWE-22").
taint_sink_any("go", "os.WriteFile", 0, "path traversal", "CWE-22").
taint_sink_any("go", "io/ioutil.WriteFile", 0, "path traversal", "CWE-22").

% --- Python taint models (from rstyle-core/src/cpg/contracts/taint/py.toml) ---
taint_source("py", "os.getenv").
taint_source("py", "os.getenvb").
taint_source("py", "os.environ").
taint_source("py", "os.environb").
taint_source("py", "builtins.input").
taint_source("py", "sys.argv").
taint_source("py", "sys.orig_argv").
taint_source("py", "sys.stdin").

taint_sanitizer("py", "shlex.quote").

taint_sink_any("py", "os.system", 0, "command injection", "CWE-78").
taint_sink_any("py", "os.popen", 0, "command injection", "CWE-78").
taint_sink_any("py", "subprocess.getoutput", 0, "command injection", "CWE-78").
taint_sink_any("py", "subprocess.getstatusoutput", 0, "command injection", "CWE-78").
taint_sink_any("py", "asyncio.subprocess.create_subprocess_shell", 0, "command injection", "CWE-78").

taint_sink_when("py", "subprocess.run", 0, "shell", "true", "command injection", "CWE-78").
taint_sink_when("py", "subprocess.call", 0, "shell", "true", "command injection", "CWE-78").
taint_sink_when("py", "subprocess.check_call", 0, "shell", "true", "command injection", "CWE-78").
taint_sink_when("py", "subprocess.check_output", 0, "shell", "true", "command injection", "CWE-78").
taint_sink_when("py", "subprocess.Popen.__init__", 0, "shell", "true", "command injection", "CWE-78").

taint_sink_argv("py", "subprocess.run", 0, "command injection", "CWE-78").
taint_sink_argv("py", "subprocess.call", 0, "command injection", "CWE-78").
taint_sink_argv("py", "subprocess.check_call", 0, "command injection", "CWE-78").
taint_sink_argv("py", "subprocess.check_output", 0, "command injection", "CWE-78").
taint_sink_argv("py", "subprocess.Popen.__init__", 0, "command injection", "CWE-78").
taint_sink_shell("py", "subprocess.run", 0, 1, 2).
taint_sink_shell("py", "subprocess.call", 0, 1, 2).
taint_sink_shell("py", "subprocess.check_call", 0, 1, 2).
taint_sink_shell("py", "subprocess.check_output", 0, 1, 2).
taint_sink_shell("py", "subprocess.Popen.__init__", 0, 1, 2).

taint_sink_any("py", "asyncio.subprocess.create_subprocess_exec", 0, "command injection", "CWE-78").
taint_sink_shell("py", "asyncio.subprocess.create_subprocess_exec", 0, 1, 2).

taint_sink_any("py", "os.execl", 0, "command injection", "CWE-78").
taint_sink_any("py", "os.execle", 0, "command injection", "CWE-78").
taint_sink_any("py", "os.execlp", 0, "command injection", "CWE-78").
taint_sink_any("py", "os.execlpe", 0, "command injection", "CWE-78").
taint_sink_any("py", "os.execv", 0, "command injection", "CWE-78").
taint_sink_any("py", "os.execve", 0, "command injection", "CWE-78").
taint_sink_any("py", "os.execvp", 0, "command injection", "CWE-78").
taint_sink_any("py", "os.execvpe", 0, "command injection", "CWE-78").
taint_sink_any("py", "os.posix_spawn", 0, "command injection", "CWE-78").
taint_sink_any("py", "os.posix_spawnp", 0, "command injection", "CWE-78").
taint_sink_shell("py", "os.execl", 1, 2, 3).
taint_sink_shell("py", "os.execle", 1, 2, 3).
taint_sink_shell("py", "os.execlp", 1, 2, 3).
taint_sink_shell("py", "os.execlpe", 1, 2, 3).
taint_sink_shell("py", "os.execv", 1, 2, 3).
taint_sink_shell("py", "os.execve", 1, 2, 3).
taint_sink_shell("py", "os.execvp", 1, 2, 3).
taint_sink_shell("py", "os.execvpe", 1, 2, 3).
taint_sink_shell("py", "os.posix_spawn", 1, 2, 3).
taint_sink_shell("py", "os.posix_spawnp", 1, 2, 3).

taint_sink_any("py", "os.spawnl", 1, "command injection", "CWE-78").
taint_sink_any("py", "os.spawnle", 1, "command injection", "CWE-78").
taint_sink_any("py", "os.spawnlp", 1, "command injection", "CWE-78").
taint_sink_any("py", "os.spawnlpe", 1, "command injection", "CWE-78").
taint_sink_any("py", "os.spawnv", 1, "command injection", "CWE-78").
taint_sink_any("py", "os.spawnve", 1, "command injection", "CWE-78").
taint_sink_any("py", "os.spawnvp", 1, "command injection", "CWE-78").
taint_sink_any("py", "os.spawnvpe", 1, "command injection", "CWE-78").
taint_sink_shell("py", "os.spawnl", 2, 3, 4).
taint_sink_shell("py", "os.spawnle", 2, 3, 4).
taint_sink_shell("py", "os.spawnlp", 2, 3, 4).
taint_sink_shell("py", "os.spawnlpe", 2, 3, 4).
taint_sink_shell("py", "os.spawnv", 2, 3, 4).
taint_sink_shell("py", "os.spawnve", 2, 3, 4).
taint_sink_shell("py", "os.spawnvp", 2, 3, 4).
taint_sink_shell("py", "os.spawnvpe", 2, 3, 4).

taint_sink_any("py", "builtins.eval", 0, "code injection", "CWE-95").
taint_sink_any("py", "builtins.exec", 0, "code injection", "CWE-95").
taint_sink_any("py", "builtins.compile", 0, "code injection", "CWE-95").

taint_sink_any("py", "sqlite3.Connection.execute", 1, "SQL injection", "CWE-89").
taint_sink_any("py", "sqlite3.Connection.executemany", 1, "SQL injection", "CWE-89").
taint_sink_any("py", "sqlite3.Connection.executescript", 1, "SQL injection", "CWE-89").
taint_sink_any("py", "sqlite3.Cursor.execute", 1, "SQL injection", "CWE-89").
taint_sink_any("py", "sqlite3.Cursor.executemany", 1, "SQL injection", "CWE-89").
taint_sink_any("py", "sqlite3.Cursor.executescript", 1, "SQL injection", "CWE-89").

taint_sink_any("py", "_pickle.loads", 0, "deserialization of untrusted data", "CWE-502").
taint_sink_any("py", "_pickle.load", 0, "deserialization of untrusted data", "CWE-502").
taint_sink_any("py", "marshal.loads", 0, "deserialization of untrusted data", "CWE-502").
taint_sink_any("py", "marshal.load", 0, "deserialization of untrusted data", "CWE-502").
taint_sink_any("py", "urllib.request.urlopen", 0, "SSRF", "CWE-918").

taint_sink_any("py", "builtins.open", 0, "path traversal", "CWE-22").
taint_sink_any("py", "os.open", 0, "path traversal", "CWE-22").
taint_sink_any("py", "os.remove", 0, "path traversal", "CWE-22").
taint_sink_any("py", "os.unlink", 0, "path traversal", "CWE-22").
taint_sink_any("py", "os.rmdir", 0, "path traversal", "CWE-22").
taint_sink_any("py", "os.removedirs", 0, "path traversal", "CWE-22").
taint_sink_any("py", "pathlib.Path.open", 0, "path traversal", "CWE-22").
taint_sink_any("py", "pathlib.Path.read_text", 0, "path traversal", "CWE-22").
taint_sink_any("py", "pathlib.Path.read_bytes", 0, "path traversal", "CWE-22").
taint_sink_any("py", "pathlib.Path.write_text", 0, "path traversal", "CWE-22").
taint_sink_any("py", "pathlib.Path.write_bytes", 0, "path traversal", "CWE-22").
taint_sink_any("py", "pathlib.Path.unlink", 0, "path traversal", "CWE-22").
taint_sink_any("py", "pathlib.Path.rmdir", 0, "path traversal", "CWE-22").

% --- Rust taint models (from rstyle-core/src/cpg/contracts/taint/rust.toml) ---
taint_source("rust", "std::env::var").
taint_source("rust", "std::env::var_os").
taint_source("rust", "std::env::args").
taint_source("rust", "std::env::args_os").
taint_source("rust", "std::io::read_to_string").
taint_source("rust", "std::io::Read::read_to_string").
taint_source("rust", "std::io::Read::read_to_end").
taint_source("rust", "std::io::Stdin::read_line").

taint_sink_any("rust", "std::process::Command::new", 0, "command injection", "CWE-78").
taint_sink_any("rust", "std::fs::read", 0, "path traversal", "CWE-22").
taint_sink_any("rust", "std::fs::read_to_string", 0, "path traversal", "CWE-22").
taint_sink_any("rust", "std::fs::write", 0, "path traversal", "CWE-22").
taint_sink_any("rust", "std::fs::remove_file", 0, "path traversal", "CWE-22").
taint_sink_any("rust", "std::fs::remove_dir_all", 0, "path traversal", "CWE-22").
taint_sink_any("rust", "std::fs::File::open", 0, "path traversal", "CWE-22").
taint_sink_any("rust", "std::fs::File::create", 0, "path traversal", "CWE-22").

% --- Flow-sensitive + context-sensitive inter-procedural propagation ---
is_workspace_fn(Fn) :-
    fn_def(Fn, _, _, _, _, _, _, _).

is_sanitizer_call(Fn, CallIdx) :-
    flow_call(Fn, CallIdx, Ns, _, _, _, _),
    flow_call_key(Fn, CallIdx, Key),
    taint_sanitizer(Ns, Key).

% 1. Per-position return passthrough summaries: fn_passes_param(Fn, ParamPos)
%    holds when parameter ParamPos of Fn reaches Fn's return value (without hitting a sanitizer).
param_to_arg(Fn, ParamPos, CallIdx, ArgPos) :-
    flow_hop(Fn, "param", ParamPos, "arg", CallIdx, ArgPos).

param_to_arg(Fn, ParamPos, CallIdx, ArgPos) :-
    flow_hop_elem(Fn, "param", ParamPos, CallIdx, ArgPos, _).

param_to_arg(Fn, ParamPos, CallIdx, ArgPos) :-
    param_to_result(Fn, ParamPos, FromCall),
    flow_hop(Fn, "result", FromCall, "arg", CallIdx, ArgPos).

param_to_arg(Fn, ParamPos, CallIdx, ArgPos) :-
    param_to_result(Fn, ParamPos, FromCall),
    flow_hop_elem(Fn, "result", FromCall, CallIdx, ArgPos, _).

param_to_unplaced(Fn, ParamPos, CallIdx) :-
    flow_hop(Fn, "param", ParamPos, "unplaced", CallIdx, _).

param_to_unplaced(Fn, ParamPos, CallIdx) :-
    param_to_result(Fn, ParamPos, FromCall),
    flow_hop(Fn, "result", FromCall, "unplaced", CallIdx, _).

param_to_result(Fn, ParamPos, CallIdx) :-
    param_to_arg(Fn, ParamPos, CallIdx, _),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    !is_workspace_fn(Selected).

param_to_result(Fn, ParamPos, CallIdx) :-
    param_to_unplaced(Fn, ParamPos, CallIdx),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    !is_workspace_fn(Selected).

param_to_result(Fn, ParamPos, CallIdx) :-
    param_to_arg(Fn, ParamPos, CallIdx, ArgPos),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    fn_passes_param(Selected, ArgPos).

param_to_result(Fn, ParamPos, CallIdx) :-
    param_to_unplaced(Fn, ParamPos, CallIdx),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    fn_passes_param(Selected, _).

fn_passes_param(Fn, ParamPos) :-
    flow_hop(Fn, "param", ParamPos, "return", _, _).

fn_passes_param(Fn, ParamPos) :-
    param_to_result(Fn, ParamPos, CallIdx),
    flow_hop(Fn, "result", CallIdx, "return", _, _).

% 2. Own-origin taint summaries: fn_returns_own_taint(Fn, SrcOp) holds only when Fn
%    returns taint originating inside Fn (a source call, a handler input parameter, or a
%    callee that itself returns own taint) -- never taint passed in by an arbitrary caller.
own_tainted_result(Fn, CallIdx, SrcOp) :-
    flow_call(Fn, CallIdx, Ns, _, _, _, _),
    flow_call_key(Fn, CallIdx, SrcOp),
    taint_source(Ns, SrcOp).

own_tainted_result(Fn, CallIdx, SrcOp) :-
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    fn_returns_own_taint(Selected, SrcOp).

own_tainted_param(Fn, ParamPos, TypeOp) :-
    flow_typed_param(Fn, Ns, ParamPos, TypeOp, _),
    taint_input_param(Ns, TypeOp, WithOp),
    flow_typed_param(Fn, Ns, _, WithOp, _).

own_tainted_arg(Fn, ToCall, ToPos, SrcOp) :-
    own_tainted_result(Fn, FromCall, SrcOp),
    flow_hop(Fn, "result", FromCall, "arg", ToCall, ToPos).

own_tainted_arg(Fn, ToCall, ToPos, SrcOp) :-
    own_tainted_param(Fn, ParamPos, SrcOp),
    flow_hop(Fn, "param", ParamPos, "arg", ToCall, ToPos).

own_tainted_arg(Fn, ToCall, ToPos, SrcOp) :-
    own_tainted_result(Fn, FromCall, SrcOp),
    flow_hop_elem(Fn, "result", FromCall, ToCall, ToPos, _).

own_tainted_arg(Fn, ToCall, ToPos, SrcOp) :-
    own_tainted_param(Fn, ParamPos, SrcOp),
    flow_hop_elem(Fn, "param", ParamPos, ToCall, ToPos, _).

own_tainted_unplaced(Fn, ToCall, SrcOp) :-
    own_tainted_result(Fn, FromCall, SrcOp),
    flow_hop(Fn, "result", FromCall, "unplaced", ToCall, _).

own_tainted_unplaced(Fn, ToCall, SrcOp) :-
    own_tainted_param(Fn, ParamPos, SrcOp),
    flow_hop(Fn, "param", ParamPos, "unplaced", ToCall, _).

own_tainted_result(Fn, CallIdx, SrcOp) :-
    own_tainted_arg(Fn, CallIdx, _, SrcOp),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    !is_workspace_fn(Selected).

own_tainted_result(Fn, CallIdx, SrcOp) :-
    own_tainted_unplaced(Fn, CallIdx, SrcOp),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    !is_workspace_fn(Selected).

own_tainted_result(Fn, CallIdx, SrcOp) :-
    own_tainted_arg(Fn, CallIdx, ArgPos, SrcOp),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    fn_passes_param(Selected, ArgPos).

own_tainted_result(Fn, CallIdx, SrcOp) :-
    own_tainted_unplaced(Fn, CallIdx, SrcOp),
    flow_call(Fn, CallIdx, _, _, Selected, _, _),
    !is_sanitizer_call(Fn, CallIdx),
    fn_passes_param(Selected, _).

fn_returns_own_taint(Fn, SrcOp) :-
    own_tainted_result(Fn, CallIdx, SrcOp),
    flow_hop(Fn, "result", CallIdx, "return", _, _).

fn_returns_own_taint(Fn, SrcOp) :-
    own_tainted_param(Fn, ParamPos, SrcOp),
    flow_hop(Fn, "param", ParamPos, "return", _, _).

% 3. Full taint propagation (own origins + caller-to-callee arguments + context-sensitive returns).
tainted_result(Fn, CallIdx, SrcOp) :-
    own_tainted_result(Fn, CallIdx, SrcOp).

tainted_param(Fn, ParamPos, SrcOp) :-
    own_tainted_param(Fn, ParamPos, SrcOp).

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

% 5. Sink matching (general, source-restricted, `when` parameter, `argv`, and shell `-c`).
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
    flow_call(Fn, CallIdx, Ns, _, _, _, Line),
    flow_call_key(Fn, CallIdx, Key),
    taint_sink_shell(Ns, Key, NameAt, FlagAt, CodeAt),
    flow_literal(Fn, CallIdx, NameAt, Prog),
    matchesRegex(Prog, "(^|/)(sh|bash|dash|ksh|zsh)$"),
    flow_literal(Fn, CallIdx, FlagAt, "-c"),
    tainted_arg(Fn, CallIdx, CodeAt, _).

taint_finding(Fn, Key, Line, "command injection", "CWE-78") :-
    flow_call(Fn, CallIdx, Ns, _, _, _, Line),
    flow_call_key(Fn, CallIdx, Key),
    taint_sink_shell(Ns, Key, NameAt, _, _),
    flow_list_lit(Fn, CallIdx, NameAt, 0, Prog),
    matchesRegex(Prog, "(^|/)(sh|bash|dash|ksh|zsh)$"),
    flow_list_lit(Fn, CallIdx, NameAt, 1, "-c"),
    tainted_elem(Fn, CallIdx, NameAt, 2, _).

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
