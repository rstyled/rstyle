# rstyle

rstyle finds the code worth refactoring. It works from what the compiler knows, resolved names and
types rather than just syntax, and it analyzes Rust and Go.

- **Style checks** flag functions that are too long, too complex, take too many parameters, mutate
  too much, or have a high density of side effects.
- **Fix groups** tell you which of those findings can be fixed independently, and which must land
  together.
- **Pattern mining** finds code written as parallel copies that could be one trait, generic function
  or parameter.
- **Runtime bounds** give symbolic upper bounds on how often loops and calls run, such as
  `len(xs) * len(ys)`.
- **Control flow** reports dominators and data and control dependence for each function.
- **Defects** point out what a function's own flow shows is probably wrong, such as a computed value
  nothing ever reads.
- **Merge risk** compares two saved runs of a codebase: what changed, what it newly does and what reaches
  it, in any language rstyle reads.

> rstyle is in alpha and is installed from source. It depends on rustc internals, so it needs a
> specific nightly toolchain, which the installer sets up for you.

## Install

You need [`rustup`](https://rustup.rs) and a native build toolchain, such as Xcode Command Line Tools
on macOS. Then run:

```sh
curl --proto '=https' --tlsv1.2 -fsSL \
  https://raw.githubusercontent.com/rstyled/rstyle/HEAD/scripts/install.sh | sh
```

This installs the pinned nightly, then compiles `rstyle`, `cargo-rstyle` and `rstyle-driver` into
Cargo's binary directory (normally `~/.cargo/bin`, which must be on your `PATH`). Compiling takes a
while. The installer doesn't install `rustup`, use `sudo` or change your shell configuration.
To read [the script](scripts/install.sh) first, download it instead of piping it to `sh`.

To update, run the same command with `sh -s -- --force` in place of the final `sh`.

Keep the three binaries in the same directory, and keep the nightly installed: the driver links
against its compiler libraries.

<details>
<summary>Install without the script</summary>

```sh
rustup toolchain install nightly-2026-09-30 --profile minimal \
  --component rustc-dev \
  --component llvm-tools-preview \
  --component rust-src

cargo +nightly-2026-09-30 install \
  --git https://github.com/rstyled/rstyle.git \
  --locked \
  cargo-rstyle rstyle-driver
```

Add `--force` to replace an existing installation. `CARGO_INSTALL_ROOT` and `CARGO_HOME` choose the
install directory, for the script too.

</details>

## Quick start

From the Rust project you want to analyze:

```sh
cargo rstyle
```

```text
src/lib.rs:5:1: fn_params: function `total` has too many parameters (actual 5, limit 4) [diagnostic 0] [compiler unit 0]
src/lib.rs:9:1: mutation_per_target: function `checkout` mutates one target too many times (actual 4, limit 3) [diagnostic 1] [compiler unit 0]
fix groups: 1 (1 stacked, 0 independent)
  group 1 (2 functions; land together or stack in this order):
    src/lib.rs:5 total [fn_params]
    src/lib.rs:9 checkout [mutation_per_target]
      1. signature total (src/lib.rs:5; 1 incoming, 0 outgoing sites)
      2. call sites checkout (src/lib.rs:9; 0 incoming, 1 outgoing sites)
...
rstyle: 3 functions, 2 violations, mean density 66, max density 200, complexity 3 measured, 0 unavailable
```

Fix one group at a time, callees first, then run it again, since fixes change the call graph.

## Usage

| Command | What it does |
| --- | --- |
| `cargo rstyle` | Style findings, fix groups and complexity scores for a Rust workspace |
| `cargo rstyle patterns` | Candidates for a shared trait, generic function or parameter |
| `cargo rstyle patterns --complexity` | The same, plus runtime bounds |
| `cargo rstyle ignore <id>` | Dismiss a pattern candidate you reviewed |
| `rstyle rust` | Every analysis over a Rust workspace, saved with SARIF reports |
| `rstyle go` | Every analysis over a Go module, saved with SARIF reports |
| `rstyle cxx` | Every analysis over a C or C++ project, saved with SARIF reports |
| `rstyle py` | Every analysis over a Python project, saved with SARIF reports |

`rstyle` and `cargo rstyle` are the same program, so either name works for any command. `rstyle go`,
`rstyle cxx`, `rstyle py` and `rstyle rust` also take `--check` or `--patterns` to run just that analysis.

Common options:

| Option | Meaning |
| --- | --- |
| `--format json` | Machine-readable output on stdout |
| `-p PKG` | Only analyze this package |
| `--all-targets` | Include tests, examples and benches |
| `--config PATH` | Use this file instead of `<workspace root>/rstyle.toml` |
| `--manifest-path PATH` | Analyze the workspace of this `Cargo.toml` |
| `--exclude GLOB` | Leave out a path or glob, as `exclude` does, for one `rstyle go`, `cxx`, `py` or `rust` run |

To teach a coding agent how to use rstyle, `--skill` prints a `SKILL.md` for it. For Cursor:

```sh
mkdir -p .cursor/skills/rstyle && cargo rstyle --skill > .cursor/skills/rstyle/SKILL.md
```

### Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Clean |
| `1` | Findings |
| `2` | Tool error or incomplete analysis |

### Rust

The Rust commands compile your workspace with rstyle's driver. The driver runs rustc's front end on
several threads, through nightly rustc's `-Zthreads`, and writes each crate's documents on those
threads too. It uses one thread per core it may run on, as its CPU affinity and cgroup limits allow.
All the crates being compiled share Cargo's jobserver, so together they keep no more threads busy
than Cargo's `-j`.

That trades CPU time for wall time:

| Workspace | Cores | Wall time | CPU time | Peak memory |
| --- | --- | --- | --- | --- |
| rstyle, after an edit to `rstyle-core` | 10 | 16.0 s → 6.9 s | +46% | 0.96 → 1.43 GB |
| rstyle, after an edit to `rstyle-core` | 4 | 15.4 s → 8.1 s | +19% | 0.96 → 1.24 GB |
| nautilus_trader, its 105 crates rebuilt | 10 | 138 s → 105 s | +42% | 9.7 → 9.2 GB |
| nautilus_trader, its 105 crates rebuilt | 4 | 166 s → 138 s | +12% | 5.1 → 5.1 GB |

To turn it off, set `RSTYLE_DRIVER_THREADS=1`: rustc runs on one thread, as it does by default, and
the driver writes the documents in order. Any other number from 2 to 255 sets the threads per crate.
The documents and reports are the same either way.

### Go

`rstyle go` uses `$RSTYLE_GO` if set, then `rstyle-go` from Go's binary directory or your `PATH`, and
otherwise runs `go install`. `rstyle-go` is private for now, so set `GOPRIVATE=github.com/rstyled` if
you have access to it, or point `$RSTYLE_GO` at a local build.

### C and C++

`rstyle cxx` uses `$RSTYLE_CXX` if set, then `rstyle-cxx` on your `PATH`. It's built against LLVM 19, so
rstyle doesn't install it: build it from [rstyle-cxx](https://github.com/rstyled/rstyle-cxx), which is
private for now. It reads your project through Clang, so it needs your build's `compile_commands.json`, which
rstyle-cxx finds or has your project build, as its README says; `--compilation-database` names one elsewhere.
Options of rstyle-cxx's own go after `--`, such as `rstyle cxx -- --require-database`, which stops rather than guess
flags when there's no database.

### Python

`rstyle py` uses `$RSTYLE_PY` if set, then `rstyle-py` on your `PATH`. It pins its analyzer, so it needs an environment of
its own: `uv tool install git+https://github.com/rstyled/rstyle-py`, from [rstyle-py](https://github.com/rstyled/rstyle-py),
which is private for now. It reads your project's environment without running it, and `--python` names an interpreter to run
instead. A file that doesn't parse ends the run, and `--exclude` or `exclude` names a path or glob for it not to read.

## Querying control flow

From this checkout, find calls whose results are direct operands of a branch test. The example
returns both successors of the comparison against `os.Getenv` in `onlyDecides`.

```sh
cargo run -q -p rstyle-datalog -- -q '
    flow_call(Fn, I, _, _, _, Callee, _),
    call_node(Fn, I, Call),
    operand(Fn, Test, _, Call),
    operator(Fn, Test, Op),
    branch_condition(Fn, Branch, Test),
    branch_taken(Fn, Branch, Target, Truth),
    must_precede(Fn, Call, Branch)' crates/rstyle-core/src/cpg/testdata/taint-go.cpg.json
```

Join on function and node IDs even when two calls share a line. `call_node` covers the same
sites as `flow_call`, including library variable reads and map key stores.
`call_argument(Fn, I, Pos, Node)` identifies the written argument at a `flow_hop` parameter
position, counting a receiver as zero. Arguments with unknown positions are omitted.
`operand` numbers an operator's children from zero in source order. `cfg_edge`, `cfg_exit`,
`branch_condition` and `branch_taken` cover the outer function and each recorded closure body.
`branch_taken` reports only explicit true (1) and false (0) edges. `branch_condition` links
their source to the test expression, which can be the source itself.

`dominates(Fn, A, B)`, `post_dominates(Fn, A, B)` and `must_precede(Fn, A, B)` are strict
relations. Their immediate edges are `flow_idom`, `flow_ipdom` and `flow_execution`.
Flow-enabled facts manifests support these six relations. To join them to syntax and call nodes,
use the original CPG documents or a run manifest. Use `--schema` to inspect the available facts.

### Closures

Use a CPG document or run manifest to query closures. Each body has its own control-flow
graph under the enclosing function ID. `closure_entry(Fn, Closure, Entry)` identifies the
body. `flow_member(Fn, Entry, Node)` lists the vertices of the graph with that entry,
including its entry and exits. This works for the outer function too.

Find both outcomes of the comparison inside the inner closure in `Make` with this query.

```sh
cargo run -q -p rstyle-datalog -- -q '
    closure_entry(Fn, Closure, Entry),
    flow_member(Fn, Entry, Branch),
    branch_condition(Fn, Branch, Test),
    branch_taken(Fn, Branch, Target, Truth)' crates/rstyle-datalog/tests/data/nested-go.cpg.json
```

Creating a closure does not run its body. `cfg_reaches` stays within a graph.
Use `closure_invoke(Fn, Call, Closure, Kind)` to connect a call site to a body. The frontend
can identify a direct call (`"direct"`) or a closure that a callee runs (`"callback"`).
These links give no timing or invocation count. `closure(Fn, Closure)` and
`closure_capture(Fn, Closure, Symbol, Mode)` identify the syntax node and captured bindings
even when the frontend supplies no body graph. In that case there is no `closure_entry` row.

### Tracking values and objects

In the bundled `Project` example, `q` aliases `p`. A call to `Open` stores an integer
descriptor in `q.Left`. Find which later call receives that descriptor via `p.Left`.

```sh
cargo run -q -p rstyle-datalog -- -q '
    value_call("go::example.org/handles.Project", Source, "go::example.org/handles.Open"),
    value_pass("go::example.org/handles.Project", Call, Pos, "call", Source, Mode),
    value_call("go::example.org/handles.Project", Call, Callee)' crates/rstyle-datalog/tests/data/handles-go.cpg.json
```

The query returns `Close` at position zero. The intervening `Peek(p.Right)` reads a different
field. These relations take CPG documents or a run manifest. They use syntax node IDs, so
they also work on calls with no `flow_call` index. The text filters in `flow_hop` still apply
to taint queries.

- `value_at(Fn, Kind, Origin, Node)` follows a possible origin through assignments, reaching
  definitions, references, dereferences, casts and control-flow joins. Origins are scoped
  to a function. A parameter origin is its symbol ID. A call origin is its call node ID.
  For opaque multi-result calls, join a `component` origin to
  `value_component(Fn, Source, Position, Target)` on `Target`.
- `object_field(Fn, Kind, Origin, Member, Field)` identifies a field access by its base
  object's origin. `value_member` links explicitly initialized fields to their values.
  Field stores can reach later reads of the same member through a common base within
  a body. Unknown aliases and incomplete field paths limit precision.
- `value_bind(Fn, Call, Pos, Callee, Symbol, Argument)` connects an actual operand to a
  resolved formal. Receivers come first. `value_call` keeps the call node with an empty
  callee for unresolved or dynamic dispatch. `value_argument` keeps unplaced arguments
  at position -1. `value_pass` records the operand mode, including `owned`, `shared`,
  `exclusive`, `raw`, `value` or `unknown`. Passing by value alone does not establish
  ownership transfer or release.
- `value_result(Fn, Entry, Kind, Origin)` keeps returns scoped to each body.
  `value_forward(Fn, Pos)` identifies parameters that can contribute a returned value.
  A caller inherits that provenance from its own argument and retains the call site
  as an origin. Direct closure returns can flow to the invocation. For borrowed captures,
  the analysis uses definitions at identifiable local invocations and falls back to
  closure creation when no invocation is known. A callback's return does not automatically
  flow to its caller.

These are possible flows. An origin shared by two nodes does not prove they alias at
runtime. Use conditional summaries to query the guards on an operation.

### Conditional function summaries

Which inputs let a wrapper release a descriptor? In the bundled fixture,
`Outer(enabled, fd, release)` calls `Swap`, which changes argument order and calls
`Maybe`. An early return in `Maybe` skips `Close` when `release` is false.

Supply the resource contract as facts in the query. This example gives the operation
a precondition, a state change and an ownership transfer.

```sh
cargo run -q -p rstyle-datalog -- -q '
    summary_model("go::example.org/summary.Close", 0, "requires", "open").
    summary_model("go::example.org/summary.Close", 0, "changes", "closed").
    summary_model("go::example.org/summary.Close", 0, "transfers", "release").
    release(F, P, C, G, T) :-
        value_entry(F, E),
        function_summary(F, E, P, "requires", "open", C),
        function_summary(F, E, P, "changes", "closed", C),
        function_summary(F, E, P, "transfers", "release", C),
        summary_condition_param(F, E, C, G, T).
    release("go::example.org/summary.Outer", Descriptor, Case, Flag, Truth)' crates/rstyle-datalog/tests/data/summary-go.cpg.json
```

Both rows describe one case. Descriptor position 1 can be released when positions
0 and 2 are both true. Positions start at zero and include the receiver. All conditions
on a case apply together. Different cases describe alternatives. Case IDs are local to
one evaluation, so join facts in the same program.

- `function_summary(F, Entry, Pos, Kind, Detail, Case)` describes a possible operation
  on a formal. Join `value_entry` for the outer body or `closure_entry` for a closure.
  A closure's positions refer to enclosing formals reached via captures. Effects can
  reach the enclosing body through a known invocation.
- `call_summary(F, Call, Pos, Kind, Detail, Case)` applies an operation to a particular
  argument. Join `value_argument` or `value_pass` to inspect local resources.
- `summary_condition(F, Entry, Case, TestFn, Test, Truth)` retains the original
  branch expression. Join `operator` and `operand` in `TestFn` for comparisons.
  `summary_condition_param` gives the required value of an unmodified boolean formal
  in the current function, accounting for argument order and negation. A known
  boolean actual can satisfy or rule out a condition.
- `summary_evidence(F, Entry, Case, Site, OriginFn, OriginSite)` connects the local
  operation or call to its source. `summary_site`, `summary_guard` and `summary_effect`
  expose reachable vertices, required branch outcomes and local operations.
- `summary_precision(F, Entry, Case, Precision, Reason)` gives each case one
  marker. `"exact", "none"` means the case needed no budget approximation.
  `"widened", "alternative_budget"` means the case depends on a merge, possibly
  in another function. Join on the same case ID as the effect or its evidence.

The engine infers `requires/valid` for dereferences and `changes` for visible field or
pointer writes (`*`). Explicitly owned arguments require ownership and transfer to
the callee. Owned returns transfer to the caller. Resource-specific meanings such as
closing an integer handle come from `summary_model(Callee, Pos, Kind, Detail)` ground
facts matching the resolved stable identity. Models apply only to their query.

Use CPG documents or a run manifest. The analysis follows possible values and
necessary branch outcomes, including conditions on forwarded results. Missing
conditions do not guarantee execution. Aliases, overlapping paths, complex predicates
and unknown calls can limit precision even on cases marked exact.

#### When summaries grow

The engine keeps up to **128 incomparable guard sets per value origin or effect**
after discarding redundant alternatives. When the next alternative exceeds the
budget, the engine keeps only the conditions shared by all alternatives. Every
later alternative can remove more conditions from that intersection. An empty
intersection means the effect may occur with an unknown guard. Widening follows
values through returns, calls and captures.

Set `RSTYLE_SUMMARY_ALTERNATIVES` for the CLI or override it for one invocation
with `--summary-alternatives N`. Use a positive integer. Larger budgets preserve
more conditional detail and can cost more time and memory. The budget applies
to every query in the batch, including strict queries. `--limit` only caps output.

```sh
cargo run -q -p rstyle-datalog -- --summary-alternatives 256 \
    -q 'function_summary(F, Entry, Pos, Kind, Detail, Case)' \
    crates/rstyle-datalog/tests/data/summary-go.cpg.json
```

Rust callers can set the budget per engine with
`engine.with_summary_alternatives(std::num::NonZeroUsize::new(256).unwrap())`.
The library uses `DEFAULT_SUMMARY_ALTERNATIVES` unless overridden on the engine.

Count cases separately by precision so merged paths do not look like individual
paths. When testing for absence, retain widened cases as possible effects.
Removing them before negation can make a possible effect appear absent.

```datalog
cases(F, P, count(C)) :- summary_precision(F, _, C, P, _).
cases(F, Precision, Count)
```

The CLI warns on stderr. JSON and Rust reports list the functions that crossed
the budget in `widened_functions`, omitted from JSON when empty. This list
survives projections and output filters.

Use `--strict-summaries` to reject queries that may read affected functions.
The error names a function that crossed the budget. Literal function arguments
and simple equality filters narrow the check. An unbound owner can read any
function. Independent queries still print in order, including across repeated
`-q` arguments and within a `;`-separated program. The CLI exits nonzero if
any query was rejected. Rust callers can use `CpgEngine::run_strict_batch` for
successful tables and numbered errors, or `run_strict` for an all-or-error result.

### Check whether two sites can execute in order

Define `path_candidate(F, Entry, First, Then)` with facts or rules in a query.
For each distinct pair, the engine looks for a path from the selected body entry
through `First` and **later** through `Then`. Asking about the same site twice
requires a second visit. Use `flow_member` to select sites in a closure's own CFG.

In the Go fixture, `Exchange` calls `Close` under `flag` and `Take` under
`!flag`. Both calls are reachable separately. The following query returns
`infeasible, no_path` because the same parameter cannot satisfy both tests.

```sh
cargo run -q -p rstyle-datalog -- -q '
    path_candidate(F,E,A,B) :-
        value_entry(F,E), F = "go::example.org/summary.Exchange",
        value_call(F,A,"go::example.org/summary.Close"),
        value_call(F,B,"go::example.org/summary.Take").
    path_feasibility(_,_,_,_,Status,Reason)' crates/rstyle-datalog/tests/data/summary-go.cpg.json
```

| Status | Reason | Meaning |
| --- | --- | --- |
| `feasible` | `witness` | A path satisfies all branch constraints in this model. |
| `infeasible` | `no_path` | Control flow or contradictory guards rule out every route. |
| `unknown` | `unsupported` | A possible route depends on an unmodeled decision. |
| `unknown` | `outside_body` | A site is missing or belongs to a different body. |
| `unknown` | `conflicting_inputs` | Documents disagree on this function's CFG or predicates. |
| `unknown` | `path_budget` | The symbolic search ran out of work units. |

For conservative filtering, keep rows where `Status != "infeasible"`. Put scope
filters in `path_candidate` so the engine only searches relevant pairs. You can
use verdicts in downstream rules, including counts and negation. Candidate
selection cannot depend on those verdicts. Use CPG documents or a run manifest.

`path_test(F, Branch, Symbol, Op, Value, Min, Max)` describes supported tests
on stable parameters, including receivers. Comparisons use decimal strings
for integer values and bounds, including unsigned 64-bit values. Boolean and
null tests use 0 and 1, with 0 for false or nil. An empty symbol denotes a
constant. `path_conflict(F)` identifies conflicting input snapshots.
The solver handles negation, equality, disequality and ordered comparisons
against constants for fixed-width integers up to 64 bits. Null checks require
a recognized producer contract. Mutable or unsupported expressions can leave
the result unknown. Calls follow local CFG edges without executing the callee.
A witness establishes feasibility in this model, without proving a runtime bug.

Use `--path-budget N` or `CpgEngine::with_path_budget` to set a positive budget
per pair (default 4,096). Each edge considered costs one unit plus one per
tracked symbol and excluded value. This bounds symbolic expansion. Candidate
selection and two linear reverse CFG walks per pair are separate costs.
Summary widening and the output row limit are independent of this budget.

### Check conditional effects across calls

A caller can reach two calls even when their effects are mutually exclusive.
For example, one wrapper might close a handle only if `flag` is true, and a
second might use it only if the same flag is false. Select the two applied
cases in the **caller** to check whether their conditions can hold together.

- `summary_path_candidate(F, Entry, First, FirstCase, Then, ThenCase)` selects
  two sites in one caller body. Use the case IDs from `summary_evidence` in the
  same program. Use `-1` at either endpoint to visit that site without requiring
  an effect. Both sites refer to the caller, even when the effect originates
  several calls away. A repeated site still requires two visits.
- `summary_path_feasibility(F, Entry, First, FirstCase, Then, ThenCase, Status, Reason)`
  returns one verdict per selected tuple. The case must belong to that owner,
  entry and site. A mismatch returns `unknown, invalid_case`.

In this fixture, `Swap(flag, x, y)` calls `Maybe(y, flag)` before `Use(x)`.
The following query asks when the first call can close **y** before the caller
reaches the second site. It returns `0, 1, feasible, witness`. The condition is
on position 0 of `Swap`, even though `Maybe` takes the flag at position 1.

```sh
cargo run -q -p rstyle-datalog -- -q '
    summary_model("go::example.org/summary.Close",0,"changes","closed").
    summary_path_candidate(F,E,A,C,B,-1) :-
        F = "go::example.org/summary.Swap",
        call_summary(F,A,0,"changes","closed",C),
        summary_evidence(F,E,C,A,_,_),
        value_call(F,B,"go::example.org/summary.Use").
    result(P,T,S,R) :-
        summary_path_feasibility(F,E,_,C,_,_,S,R),
        summary_condition_param(F,E,C,P,T).
    result(Flag,Truth,Status,Reason)' crates/rstyle-datalog/tests/data/summary-go.cpg.json
```

The validator substitutes actual arguments through summaries, including
guarded returns, then checks both cases and the caller's CFG in one constraint
state. Stable boolean inputs support negation. Fixed-width integer parameters
must have matching ranges. Nil checks require a supported nullable type.
Interface boxing, ambiguous arguments and unsupported tests can leave a case
unknown. Captures retain the enclosing symbol. The entry selects the outer
function or a closure body.

A witness means the caller path satisfies the recorded summary conditions.
The analysis uses necessary guards and possible effects. It does not execute
the callee or prove that an optional callback runs. A widened case can still
be ruled out by a shared condition. A surviving widened case returns
`unknown, alternative_budget`. Strict summary mode rejects affected queries.
Keep unknowns when filtering possible defects.

Each summary guard examined costs the same as an edge against the shared
`--path-budget`. Summary construction still uses `--summary-alternatives`.
Neither form of candidate selection may depend on either verdict relation.
`path_binding(F, Node, Symbol, Kind, Value, Min, Max)` exposes typed bindings.
A formal uses its symbol as its node ID. A constant has an empty symbol and a
decimal value. A forwarded symbol has an empty value or `not` for negation.
`path_binding_conflict(F)` records inconsistent input snapshots.

### Explain a feasible path

The validator can show one route, a set of inputs that satisfies its
conditions, and the chain of calls behind a summarized effect. Run the
[example query](crates/rstyle-datalog/examples/close-trace.dl) on the Go fixture.

```sh
cargo run -q -p rstyle-datalog -- \
    -f crates/rstyle-datalog/examples/close-trace.dl \
    crates/rstyle-datalog/tests/data/summary-go.cpg.json
```

The example asks how `Outer(enabled, fd, release)` can close `fd`. The witness
sets parameters 0 and 2 to `1`. The caller takes the true branch at line 17.
The effect passes through these sites in `summary.go`.

| Depth | Site | Meaning |
| --- | --- | --- |
| 0 | `Outer`, line 18 | Calls `Swap` when `enabled` is true |
| 1 | `Swap`, line 15 | Forwards `fd` and `release` to `Maybe` |
| 2 | `Maybe`, line 13 | Calls the modeled `Close` operation when `release` is true |

The first columns of each relation are the candidate key. For a local
candidate use `F, Entry, First, Then`. For a summary candidate use
`F, Entry, First, FirstCase, Then, ThenCase`. Select any of the following
outputs in the same program as the candidate rule.

| Relation | Columns after the key | Meaning |
| --- | --- | --- |
| `path_trace`, `summary_path_trace` | `Step, From, To, Kind` | Caller CFG edges from the entry through both visits. Keep the zero-based step to preserve repeated loop edges. |
| `path_witness`, `summary_path_witness` | `Symbol, Value` | Least allowed value for each constrained caller input, as a decimal string. Unconstrained inputs have no row. |
| `summary_path_frame` | `Endpoint, Depth, Owner, Body, Site, Kind` | One summary derivation per selected effect, starting at depth 0 for `first` or `then`. A plain site (`-1`) has no frames. |

A frame identifies a call (`call`), a closure invocation (`direct` or
`callback`), or the source operation (`effect`). Join `Owner, Site` with
`cpg_node` for source lines. Use `Body` to distinguish a closure from the
surrounding function. Frames explain how an effect reached the caller's
summary. The engine walks only the caller's CFG, so frames cannot establish
that an optional callback runs. Numeric witnesses describe the modeled
domains. For example, a non-null pointer is represented by 1.

Only feasible candidates produce evidence. Query the verdict as well to
distinguish an unsupported or budget-limited path from an impossible one.
Selection cannot depend on evidence. Querying verdicts alone does not retain
edge histories or summary frame chains.

## Rules

| Rule | Flags | Setting | Default |
| --- | --- | --- | --- |
| `fn_length` | Code lines in a function, not counting blanks and comments | `fn_length.max_lines` | 50 |
| `fn_params` | Parameters, not counting `self` | `fn_params.max_params` | 4 |
| `cyclomatic_complexity` | Cyclomatic score | `complexity.max_cyclomatic` | 12 |
| `cognitive_complexity` | Cognitive score, which also charges nesting | `complexity.max_cognitive` | 12 |
| `mutation_per_target` | Writes or `&mut` borrows of one root | `mutation_budget.max_mutations_per_target` | 3 |
| `mutated_targets` | Distinct roots mutated in one function | `mutation_budget.max_mutated_targets` | 3 |
| `side_effect_density` | Weighted effects per statement, times 1000 | `side_effects.max_density_milli` | 500 |

[Style checks](docs/style-checks.md) describes each rule and every setting. It also covers
[strict style](docs/style-checks.md#strict-style) rules, such as `fn_spacing`, which are off until `rstyle.toml` turns them on.

## Configuration

Put an `rstyle.toml` in the project root. Every key is optional, and an unknown key is an error, so a
typo can't silently turn a rule off.

`exclude` takes paths and globs relative to the project root, and a directory takes everything under it. Python's frontend
doesn't read what it names; the others read it and leave it out of the report. [Runner and frontends](docs/frontends.md#leaving-files-out)
has the glob syntax.

```toml
exclude = ["target/**", "src/generated"]

[fn_length]
max_lines = 80

[complexity]
max_cognitive = 20
```

### Per-path overrides

`[[overrides]]` changes rules for functions whose source path matches. Good for
DDD layers: adapters can do more I/O while domain and application code keep the
defaults.

```toml
[[overrides]]
paths = ["adapters"]
side_effects.weights = { io = 1, network = 1 }
fn_length = { max_lines = 80 }

[[overrides]]
paths = ["adapters/critical"]
side_effects.weights = { io = 5 }
```

A plain name in `paths` is a module anywhere in the tree: `adapters` matches
`adapters.rs` and everything under an `adapters/` folder, at any depth. A name
ending in `.rs` matches that file anywhere. Anything with `*`, `?`, `[` or `{` is
a glob over the source paths shown in reports, used as is. Every matching override
is deep-merged onto the base config in order, so later ones win key by key. An
override may set `fn_length`, `fn_params`, `complexity`, `mutation_budget`,
`side_effects` and `strict_style.fn_spacing`. Keys read once for the whole run are errors:
`exclude`, `grouping`, `side_effects.transitive_depth` and `side_effects.paths`,
since effects are classified before any path's policy applies. Bad globs and
unknown keys are errors too.
Inherited effects are weighed by the caller's policy, so a cheap adapter call
still costs full price in the domain code that makes it.


## Suppressing a finding

Put a comment on the line directly above the function. The reason is required:

```rust
// rstyle-allow(fn_params, fn_length): FFI shim mirrors the C signature
fn shim(a: u32, b: u32, c: u32, d: u32, e: u32) { /* ... */ }
```

A missing reason or an unknown rule id is itself reported, as `invalid_suppression`. Use the rule id
`abstraction` to keep a function out of pattern mining.

## Using it in CI

To adopt rstyle on an existing codebase, record today's findings once and commit the file. That run
exits 1 if there are findings, and the baseline is still written.

```sh
cargo rstyle --write-baseline rstyle-baseline.json
```

Then fail only on what's new:

```sh
cargo rstyle --baseline rstyle-baseline.json --fail-on-new
```

To gate on pattern candidates too, fix each one or dismiss it into `rstyle-ignore.toml`, and commit
that file:

```sh
cargo rstyle patterns --fail-on-candidates
```

For code scanning tools, `rstyle rust`, `rstyle go`, `rstyle cxx` and `rstyle py` write SARIF 2.1.0 to the run's `report.sarif`
under `.rstyle/runs/`. [Style checks](docs/style-checks.md#using-it-in-ci) also covers checking only
the files a change touches.

## Documentation

| Guide | Covers |
| --- | --- |
| [Style checks](docs/style-checks.md) | Rules, every setting, fix groups, parameter refactor plans, baselines and reviews |
| [Pattern mining](docs/patterns.md) | How candidates are found and scored, and the ignore ledger |
| [Runtime bounds](docs/runtime-bounds.md) | What `--complexity` models, and how to read its results |
| [Runner and frontends](docs/frontends.md) | `rstyle go`, `rstyle cxx`, `rstyle py` and `rstyle rust`, saved runs, the `cpg` commands, and writing a frontend for another language |
| [CPG storage and transport](docs/cpg-transport.md) | Document storage, sealed captures and the local pipe protocol |
| [Scripts](scripts/README.md) | Build, test, profiling and evaluation scripts |

## How it works

Each language has a frontend that writes `compat.cpg` documents, a code property graph with declared
coverage. Everything else happens in one place: `rstyle-core` derives rule facts, dependence graphs
and runtime-bound programs from those documents, so no analysis is written per language and a saved
run can be analyzed again without a compiler or the sources.

| Crate | Role |
| --- | --- |
| [`rstyle-core`](crates/rstyle-core) | Rules, analyses, config, suppression and reporting. No compiler types. |
| [`rstyle-driver`](crates/rstyle-driver) | The Rust frontend: a rustc driver that writes each crate's documents. |
| [`cargo-rstyle`](crates/cargo-rstyle) | The `cargo rstyle` and `rstyle` commands, which run frontends and report results. |
| [`rstyle-capture`](crates/rstyle-capture) | What the CLI and the driver agree on about one captured unit. |

## Platforms

CI runs the full suite on Linux (x86-64 and arm64) and macOS. On Windows it runs a subset: some
`rstyle-core` modules, the pipe a frontend inherits, and `rstyle rust` and `cargo rstyle` through the
driver.

## Development

In a checkout, `rust-toolchain.toml` installs the pinned nightly automatically. It's pinned because
rustc's internal APIs change between nightlies, so bump it deliberately and re-run the tests.

```sh
scripts/install-hooks.sh     # once per clone: fmt, clippy and rstyle before each commit
scripts/style.sh             # build, then run rstyle on this workspace; must report 0 violations
scripts/test.sh              # cargo test
scripts/test.sh --nextest    # what CI runs; needs cargo-nextest
```

Once `cargo build --workspace` has run, `cargo style` is a shorthand for the second command. The
install script always builds from GitHub, even when run from a checkout, so to try local changes on
another project, use:

```sh
cargo install --locked --path crates/cargo-rstyle
cargo install --locked --path crates/rstyle-driver
```

Test fixtures live in [`crates/cargo-rstyle/tests/fixtures`](crates/cargo-rstyle/tests/fixtures), and
the tests have [their own guide](crates/cargo-rstyle/tests/README.md).
[`rust_refactoring_examples`](rust_refactoring_examples) holds the labeled crates the pattern miner is
scored against.
