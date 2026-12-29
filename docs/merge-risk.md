# Merge risk

`rstyle risk` compares two saved runs of a codebase and says what changed, what the changed code newly does, and what
reaches it. It reads only the runs' documents, so it needs no compiler or frontend, and every language gets it.

```text
rstyle go --out base
git checkout my-branch
rstyle go --out head
rstyle risk --base base --head head [--format json | --markdown [--pull-request-url URL]]
```

```text
Merge risk: high ⚠️
- core/rawdb/freezer_meta.go:133: newMetadata: added call: go::(*os.File).Truncate

Code impact: partial 👀
Affected functions: 110.

core/rawdb/freezer_meta.go:133: newMetadata: changed, 1 callers, reached by 176
  signature changed
  newly makes a call whose target can't be known
  gains io: (*os.File).Sync
  gains io: (*os.File).Truncate
  calls more: go::(*os.File).Sync
  calls more: go::(*os.File).Truncate
  calls more: go::(io/fs.FileInfo).Size
beacon/params/networks.go: changed outside any function
Changes: 60 changed, 44 added, 4 removed, 2 text only, 0 unknown; 10604 unchanged. Files changed outside any function: 3. Test functions changed: 34. Generated functions not compared: 601, 0 of them changed.
```

That's go-ethereum over 10 commits, trimmed, with `pdg_change = "medium"` and a `high` rule for `go::(*os.File).Truncate`. It
exits 0 whatever the rating is. It's a report, and doesn't authorize or perform a merge.

## What it compares

Functions correspond by a name that survives renumbering, so adding one Rust `impl` block doesn't read as every later method and its
callers changing. A function whose name or, in C++, whose parameters change has a new identity, and reads as one removed
and one added.

| Kind | Meaning |
| --- | --- |
| `changed` | Its dependence graph differs, lines aside, or a value known at a node it wrote does, as a constant's does at a use. The graph holds the body of each closure the function writes, and all of an `async fn`'s, so a call or a variable changed inside one is a change to the function |
| `added`, `removed` | Only one run has it |
| `text only` | Its text differs and nothing compared does. That says those facts didn't change, not that behavior didn't |
| `unknown` | It differs, and its tree isn't all of it, such as when the compiler couldn't parse part of the file |

Each one also says:

- whether its **signature** changed, by what its types are and how they're written, so a parameter whose type moved to
  another library counts even when it reads the same
- which **calls** it makes more or less often, by the callee's identity
- which **direct effects** it gained or lost, using the same classes as `side_effect_density`
- how many functions **call it**, and how many **reach it** through any chain of calls, tests aside

## How it rates a change

What changed is measured, and every project is rated: by default a changed, new or gone function is **medium**, and
**low** when at most three functions changed. `[risk]` in `rstyle.toml` overrides the rules it names and adds call
rules; only `rstyle risk` reads it:

```toml
[risk]
pdg_change = "medium"             # low, medium or high: what a function depends on or does changed, or it's new or gone
pdg_low_risk_max_functions = 3    # lowers a medium pdg_change to low when at most this many functions changed

[[risk.calls]]                    # calling exactly this callee more often than before
callee = "go::os.WriteFile"       # its identity, as the report prints it under `calls more`
level = "high"
```

A rule `[risk]` leaves out keeps its default. A mistyped level, a rule with no callee or two rules for one callee are
errors. The limit is a policy on size, not a proof that behavior is preserved,
and it only lowers `pdg_change`.

The rating is the strongest of its reasons, in this order: `high`, `unknown`, `unrated`, `medium`, `low`. So a measured high
stands whatever else is unclear, and what can't be seen can't be rated away. These are always **unknown**:

| Reason | Meaning |
| --- | --- |
| `pdg_change`, on a `text only` or `unknown` function | Its text changed and the compared facts don't say how |
| `unresolved_calls` | A changed or new function makes an unclassified call whose target can't be known (such as a function pointer, workspace interface, or unlisted library interface) more often than the base did, so call rules can't speak for what it newly calls. A dynamic call to a library interface classified by an effect contract or `[side_effects.paths]` is known; a call it already made, or stops making, hides nothing new |
| `unclassified_call` | It newly calls a library function that nothing says the effect of |
| `analysis_unavailable` | A file changed outside any function, or a function a macro or a build writes changed |

`unclassified_call` is why a new library call can't pass as a clean one. Go's and C++'s effect tables give a call with
no entry the `unknown` effect. Rust's only lists standard methods and functions that have no effect whatever type they're
called with, such as `slice::iter` and `std::mem::swap`. A trait method's call is read by the implementation it selects, so
`core::clone::Clone::clone` is classified when it runs `String`'s, but not when it runs `Option`'s, which runs the
element's `clone`, and a call that runs the workspace's own implementation is no library call. `?` on a `Result` is read
by the `From` conversion it runs, and `.await` on an `async fn`'s future by the body it polls. A
closure written in the function is that function's own code, so `opt.map(|x| x + 1)` and
`v.iter().filter(..).collect::<Vec<_>>()` are pure. A function it's handed is called from there, so
`map(helper)` calls `helper` and `map(fs::read)` reads, while a value only known where it's called,
such as a function pointer, stays unclassified. A bound is read by the implementation it selects, as a call is: iterating a slice of a
workspace type runs nothing of the type's, and `max()` over it runs the type's `Ord`. A call in a generic
function is read the same way where the type parameter doesn't decide what runs, so `items.iter().map(..)` over a
`&[T]` is pure. What a bound of the function's own decides, such as `T`'s `clone` or the `next` of an
`I: Iterator`, is only known where the function is called, and stays unclassified. Draining an
iterator does what its `next` does, wherever the iterator was made: `entries.count()` over a `ReadDir`
reads the directory, and counting a file's `lines()` reads the file. That call, a function like `std::cmp::max`, which runs the caller's `Ord`, and any other
crate's function count until [`side_effects.paths`](style-checks.md) or a rule here names them. Python's lists the
standard library, and a builtin such as `len` only counts as pure where the frontend says the call runs none of the
workspace's code, so `len` of a class that defines `__len__` still counts. The report names the
method the call names, as the dependence graph does. A `[[risk.calls]]` rule for that
callee, at any level, is you saying what it is. An ordinary comment, a blank line or a space that ends a line
is no change. A comment a tool reads, a documentation comment and a docstring are, since code can read them, and so is
any comment in a function with a string the frontend gives no literal for.

`--format json` keeps every reason, with `risk`, `policy_configured` and `schema_version`. The text gives what can't be seen
by kind, and each function's lines say which.

`--markdown` writes the report for a pull request's description. Under the rating, each rule above low says what it
found, and the callees it names. The rating is the worst of them. Then each check a reviewer reads is one line, its name
followed by a status and what it found, as `**Changed** ✅: …`, that opens to every item behind it, each linked to its
line in the diff:

| Check | ✅ | 👀 | ❓ |
| --- | --- | --- | --- |
| **Changed** | 5 production files or fewer | More than 5: few such changes still revert cleanly a week later | A function's tree isn't all of it, or code changed outside any function or in generated code |
| **Errors** | No function fails in new ways or stops failing | A function can fail with a new message, call or variable, or no longer can | A function fails through a call it can't follow, such as a function value |
| **Signatures** | None changed | One changed, before and after, with its callers | |
| **Effects** | None gained or lost, or they only moved between functions | A function gained or lost a known effect, or a new one does io, network, global state or unsafe code | A gained effect nothing classifies |
| **Calls** | No library call added, or none with an effect | A new library call with an effect | A new library call nothing classifies |

A check that can't see something says ❓, never ✅, and one with nothing to report says what it looked at. **Errors**
follows each `return` back through the reaching definitions of the function's flow to where its error is made: a
constructor's message, a call, or a variable. It follows calls into the codebase, so a function that wraps another's
change says so on that one's line. Only Go's errors are read so far, and other languages leave the check out.

`--pull-request-url` links files and functions to the PR's Changes tab, such as
`https://github.com/OWNER/REPO/pull/123/files`. Pass the PR URL with or without `/files`.
File links open that file's diff. Removed functions use the base (left) line; other functions
use the head (right) line. Without this option, paths and names stay plain text.
This replaces `--source-url`; update workflow invocations when updating the analyzer.
Callees drop the directories of their import path, so
`go::github.com/o/r/native.load` reads as `go::native.load`. A C++ callee drops its signature and keeps the scope it's
in, so `cxx::llvm::sys::fs::remove(const llvm::Twine &, bool)` reads as `fs::remove`. The text and JSON keep the full
identity a `[[risk.calls]]` rule names.

## What it can't see

A change outside any function can change what a program does, and no fact here says how. A written file whose text changed
with no reported function in it is listed as **changed outside any function**, for a person to read. On go-ethereum, one
of these added a hard fork to a package-level `var`.

- A frontend may only list the files that hold functions, as C++'s does, so a header of only types and constants isn't
  listed. A constant's new value still shows at each function that uses it.
- A file with both a function change and another change is only reported for the function.
- What a macro expands to is compared by its graph, not its values, since those can hold anything a build knows, such as
  its own revision.
- What a module or a type runs as it's loaded or defined, a [body](frontends.md#bodies), is compared as a function, by
  its text less the functions written in it. A Python module's statements are its `<module>` and a class's are its
  `<body>`, so a method's change isn't its class's or module's too.
- Test functions are counted but not reported, where a frontend [marks its test files](defects.md). Generated functions
  are counted and not compared. `exclude` removes paths from both runs.

A run keeps the `rstyle.toml` it read. `--config` or the one the base run kept decides what's excluded and how a change is
rated, not whatever the checkout holds by the time they're compared, so a change can't relax what it's judged by.
