//! `cargo rstyle cpg`: the style rules and the pattern miner over `compat.cpg` documents
//! from any language frontend, without compiling anything.

pub(crate) mod analyze;
mod descriptor;
pub(crate) mod ingest;
pub(crate) mod input;
pub(crate) mod pack;
mod receipt;

use rstyle_capture::threads;
use rstyle_core::config::Config;
use rstyle_core::cpg::Order;
use rstyle_core::cpg::bounds::report::from_records;
use rstyle_core::cpg::records::{Demand, Record};
use rstyle_core::cpg::targets::{Entered, Reached};
use rstyle_core::filter::{Analysis, Filter};
use rstyle_core::unified::{self, FlowReport, FlowRow, take_flow};
use rstyle_core::{cpg, patterns_report, report};
use serde_json::json;
use std::path::{Path, PathBuf};

use crate::{
    Cli, CpgAnalyzeArgs, CpgFlowArgs, CpgInputArgs, CpgPatternsArgs, CpgReceiveArgs, Format,
};

/// Style report of a run over any number of units, and its exit code.
pub fn check(
    args: &CpgInputArgs,
    config: Option<&Path>,
    format: Format,
) -> Result<(String, u8), String> {
    let received = match input::read(args, Demand::default(), Order::Arrival) {
        Ok(received) => received,
        Err(error) => return error.output(format),
    };
    let config = load_config(config)?;
    let inputs = cpg::run_inputs(received.records, &config)?;

    let report = rstyle_core::evaluate_with_effects(
        inputs.facts,
        &config,
        rstyle_core::Retention::Report,
        inputs.effects,
    )?
    .report;
    let output = match format {
        Format::Text => receipt::text(report::text(&report), &received.receipt),
        Format::Json => receipt::json(&report, &received.receipt)?,
    };
    Ok((output, report.exit_code()))
}

/// Abstraction candidates of a run, with effects propagated across all of its units
/// and, when asked for, each function's runtime bounds.
pub fn patterns(cli: &Cli, args: &CpgPatternsArgs) -> Result<(String, u8), String> {
    let demand = Demand {
        graphs: true,
        bounds: args.complexity,
        flow: false,
        values: false,
        defects: false,
    };
    let received = match input::read(&args.input, demand, Order::Canonical) {
        Ok(received) => received,
        Err(error) => return error.output(cli.format),
    };
    let records = received.records;
    let bounds = args
        .complexity
        .then(|| from_records(&records, args.display.top));
    let evaluation = mined(records, args, &load_config(cli.config.as_deref())?)?;
    let code = u8::from(args.fail_on_candidates && !evaluation.candidates.is_empty());

    let output = match cli.format {
        Format::Text => {
            let bounds = bounds.as_ref().map(|report| report.text());
            let mined = patterns_report::text(&evaluation);
            let text = [mined]
                .into_iter()
                .chain(bounds)
                .collect::<Vec<_>>()
                .join("\n");
            receipt::text(text, &received.receipt)
        }
        Format::Json => {
            let report = json!({"evaluation": evaluation, "runtime_bounds": bounds});
            receipt::json(&report, &received.receipt)?
        }
    };
    Ok((output, code))
}

/// What each function's control flow establishes, and how far each can be relied on.
pub fn flow(args: &CpgFlowArgs, format: Format) -> Result<(String, u8), String> {
    let demand = Demand {
        flow: true,
        ..Demand::default()
    };
    let received = match input::read(&args.input, demand, Order::Arrival) {
        Ok(received) => received,
        Err(error) => return error.output(format),
    };

    let mut records = received.records;
    let functions = FlowReport {
        functions: take_flow(&mut records, args.function.as_deref()),
        spilled: None,
    };
    let output = match format {
        Format::Text => receipt::text(flow_text(&functions.functions), &received.receipt),
        Format::Json => receipt::json(&functions, &received.receipt)?,
    };
    Ok((output, 0))
}

/// A node absent from the result has no exact primitive value established.
pub fn values(args: &CpgFlowArgs, format: Format) -> Result<(String, u8), String> {
    let demand = Demand {
        values: true,
        ..Demand::default()
    };
    let received = match input::read(&args.input, demand, Order::Canonical) {
        Ok(received) => received,
        Err(error) => return error.output(format),
    };
    let functions = received.records.iter().filter(|r| {
        args.function
            .as_ref()
            .is_none_or(|pat| r.name.contains(pat))
    });
    let output = match format {
        Format::Text => {
            let lines = functions
                .flat_map(value_lines)
                .collect::<Vec<_>>()
                .join("\n");
            receipt::text(lines, &received.receipt)
        }
        Format::Json => {
            let rows = functions.map(value_row).collect::<Vec<_>>();
            receipt::json(
                &json!({"schema":"rstyle.exact-values/1","functions":rows}),
                &received.receipt,
            )?
        }
    };
    Ok((output, 0))
}

fn value_lines(record: &Record) -> impl Iterator<Item = String> + '_ {
    let name = &record.name;
    let exact = record
        .exact_values
        .iter()
        .flatten()
        .map(move |(node, value)| format!("{name}  {node}  {value:?}"));
    let checks = record.representations.iter().map(move |(node, fact)| {
        let word = fact.word.as_deref().unwrap_or("?");
        format!(
            "{name}  {node}  representation of {} ({word})  {:?}",
            fact.argument, fact.status
        )
    });
    let reads = record
        .argument_reads
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(move |r| {
            let operand = r.operand.as_deref().unwrap_or("-");
            format!(
                "{name}  {}  conditional argument {} ({operand})  {} {}  {:?}",
                r.call, r.position, r.reader, r.read, r.outcome
            )
        });
    let pair = record.argument_type_pair.iter().map(move |p| {
        format!(
            "{name}  {}  operand {} and request {} {}  type compatibility {:?}",
            p.call, p.operand, p.body, p.request_site, p.compatibility
        )
    });
    let storage = record.storage.iter().map(move |s| {
        let section = s.section.as_deref().unwrap_or("-");
        format!(
            "{name}  {}  storage {:?}  section {section}",
            s.identity, s.need
        )
    });
    exact
        .chain(checks)
        .chain(outcome_lines(record))
        .chain(access_lines(record))
        .chain(reads)
        .chain(pair)
        .chain(storage)
        .chain(target_lines(record))
}

/// How each built-in integer operation of a function ends, one line each.
fn outcome_lines(record: &Record) -> impl Iterator<Item = String> + '_ {
    let name = &record.name;
    record.integer_outcomes.iter().map(move |(node, fact)| {
        let cause = fact.cause.map_or(String::new(), |c| format!(" ({c:?})"));
        format!(
            "{name}  {node}  integer {}  {:?}{cause}  reached {:?}",
            fact.operation, fact.status, fact.reach
        )
    })
}

/// What each call can enter and each overloaded dereference reach, and the settled branches.
fn target_lines(record: &Record) -> impl Iterator<Item = String> + '_ {
    let name = &record.name;
    let calls = record.targets.calls.iter().map(move |c| {
        let entered = match &c.entered {
            Entered::Complete { bodies, .. } => bodies.join(", "),
            Entered::Unknown { because } => format!("? ({because:?})"),
        };
        let chain = c.chain.join(" > ");
        format!("{name}  {chain}  {:?} call enters {entered}", c.dispatch)
    });
    let places = record.targets.places.iter().map(move |p| {
        let reached = match &p.reached {
            Reached::Complete { places } => format!("{places:?}"),
            Reached::Unknown { because } => format!("? ({because:?})"),
        };
        format!("{name}  {}  {} borrow reaches {reached}", p.node, p.borrow)
    });
    let branches = record.targets.branches.iter();
    let branches =
        branches.map(move |b| format!("{name}  {}  branch always {}", b.branch, b.value));
    calls.chain(places).chain(branches)
}

/// How each access to an element ends, and each block evaluated while compiling.
fn access_lines(record: &Record) -> impl Iterator<Item = String> + '_ {
    let name = &record.name;
    let accesses = record.element_accesses.iter().map(move |(node, fact)| {
        let gives = fact.result.map_or(String::new(), |r| format!(" ({r:?})"));
        format!(
            "{name}  {node}  element {:?}  {:?}{gives}  reached {:?}",
            fact.form, fact.status, fact.reach
        )
    });
    let constants = record.required_constants.iter();
    let constants =
        constants.map(move |(node, fact)| format!("{name}  {node}  constant  {:?}", fact.status));
    accesses.chain(constants)
}

fn value_row(record: &Record) -> serde_json::Value {
    let mut row = json!({
        "compilation": record.compilation, "function": record.function,
        "root": record.root, "name": record.name, "known": record.exact_values,
    });
    let checks = &record.representations;
    let outcomes = &record.integer_outcomes;
    let accesses = &record.element_accesses;
    let constants = &record.required_constants;
    let storage = &record.storage;
    let listed = |rows: serde_json::Value| (rows != json!([])).then_some(rows);
    let optional = [
        (
            "representations",
            (!checks.is_empty()).then(|| json!(checks)),
        ),
        (
            "integer_outcomes",
            (!outcomes.is_empty()).then(|| json!(outcomes)),
        ),
        (
            "element_accesses",
            (!accesses.is_empty()).then(|| json!(accesses)),
        ),
        (
            "required_constants",
            (!constants.is_empty()).then(|| json!(constants)),
        ),
        (
            "argument_reads",
            record.argument_reads.as_ref().map(|reads| json!(reads)),
        ),
        (
            "argument_type_pair",
            record.argument_type_pair.as_ref().map(|pair| json!(pair)),
        ),
        ("storage", (!storage.is_empty()).then(|| json!(storage))),
        ("call_targets", listed(json!(record.targets.calls))),
        ("reached_places", listed(json!(record.targets.places))),
        ("settled_branches", listed(json!(record.targets.branches))),
    ];
    for (name, value) in optional {
        if let Some(value) = value {
            row[name] = value;
        }
    }
    row
}

fn flow_text(functions: &[FlowRow]) -> String {
    let mut lines: Vec<String> = functions
        .iter()
        .map(|row| {
            let reasons = row.flow.reasons.join("; ");
            format!("{:?}  {}  {}", row.flow.standing, row.name, reasons)
        })
        .collect();
    lines.push(format!("{} functions", functions.len()));
    lines.join("\n")
}

/// The selected analyses of a run in one pass, one report and any SARIF they make.
pub fn analyze(cli: &Cli, args: &CpgAnalyzeArgs) -> Result<(String, u8), String> {
    let filter = Filter::parse(&args.filter)?;
    validate_analyze(&filter, args)?;

    let received = match input::read(&args.input, filter.demand(), Order::Canonical) {
        Ok(received) => received,
        Err(error) => return error.output(cli.format),
    };
    let config = load_config(cli.config.as_deref())?;
    let options = patterns_report::Options {
        min_score_milli: args.display.min_score_milli(),
        top: args.display.top,
        ..crate::mine_options(&args.mine)
    };
    let unified = analyze::Unified::from(unified::analyze(
        received.records,
        &filter,
        &config,
        &options,
    )?);
    if let Some(directory) = &args.sarif_dir {
        write_sarif(&unified, directory, &config)?;
    }

    let output = match cli.format {
        Format::Text => receipt::text(unified.text(), &received.receipt),
        Format::Json => receipt::json(&unified, &received.receipt)?,
    };
    Ok((output, unified.exit_code(args.fail_on_candidates)))
}

fn validate_analyze(filter: &Filter, args: &CpgAnalyzeArgs) -> Result<(), String> {
    analyze::validate(filter, args.fail_on_candidates)?;
    if let Some(named) = filter.named_frontend_analyses().first() {
        return Err(format!(
            "`cpg analyze` reads documents and has no frontend to run `{named}`; use `rstyle {}`",
            named.frontend
        ));
    }

    let makes_sarif = [Analysis::Check, Analysis::Patterns, Analysis::Defects]
        .into_iter()
        .any(|analysis| filter.core(analysis));
    if args.sarif_dir.is_some() && !makes_sarif {
        return Err(
            "--sarif-dir needs check, patterns or defects, the analyses that make SARIF".into(),
        );
    }
    Ok(())
}

// rstyle-allow(side_effect_density): IO boundary: writes the SARIF files
fn write_sarif(
    unified: &analyze::Unified,
    directory: &Path,
    config: &Config,
) -> Result<(), String> {
    std::fs::create_dir_all(directory)
        .map_err(|error| format!("{}: {error}", directory.display()))?;
    let root = std::env::current_dir().map_err(|error| error.to_string())?;
    unified.write_sarif(directory, &root, config)
}

fn mined(
    records: Vec<Record>,
    args: &CpgPatternsArgs,
    config: &Config,
) -> Result<patterns_report::PatternsReport, String> {
    let inputs = cpg::run_inputs(records, config)?;
    let observed = rstyle_core::effect_observations(inputs.facts, config, Some(inputs.effects))?;
    let options = patterns_report::Options {
        min_score_milli: args.display.min_score_milli(),
        top: args.display.top,
        ..crate::mine_options(&args.mine)
    };

    let (mut evaluation, _) =
        patterns_report::run_distinct_owned_and_retain(observed.facts, &options);
    rstyle_core::candidates::annotate_completed_effects(
        &mut evaluation.candidates,
        &observed.effects,
    )?;
    Ok(evaluation)
}

/// Documents name no Cargo workspace, so only an explicit `--config` applies.
// rstyle-allow(side_effect_density): IO boundary: reads the explicit config file
pub(crate) fn load_config(path: Option<&Path>) -> Result<Config, String> {
    let Some(path) = path else {
        return Ok(Config::default());
    };
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    Config::parse(&text).map_err(|error| format!("{}: {error}", path.display()))
}

/// What `emit` compiles: the workspace or selected packages, optionally all targets.
pub struct Selection<'a> {
    pub packages: &'a [String],
    pub encoding: cpg::transport::Encoding,
    pub all_targets: bool,
    pub manifest: Option<&'a Path>,
}

/// Writes the `compat.cpg` documents of every compiled workspace target, by checking the
/// workspace afresh. They hold every function the compiler does, as a capture's do.
// rstyle-allow(side_effect_density): IO boundary: creates the output directory, then emits
pub fn emit(selection: &Selection<'_>, out: &Path) -> Result<(String, u8), String> {
    std::fs::create_dir_all(out).map_err(|error| format!("{}: {error}", out.display()))?;
    let out = crate::run::canonical(out).map_err(|error| error.to_string())?;
    let written = emit_documents(selection, &out, &out.join("target"))?;

    Ok((
        format!(
            "{written} compat.cpg documents written to {}",
            out.display()
        ),
        0,
    ))
}

/// Compiles afresh into `target`, whose dependencies a later run can reuse, and writes the
/// workspace's documents to the existing directory `out`. Returns how many it wrote.
// rstyle-allow(side_effect_density): process boundary: runs cargo with the driver
fn emit_documents(selection: &Selection<'_>, out: &Path, target: &Path) -> Result<usize, String> {
    let metadata: crate::workspace::Metadata = crate::workspace::load_with_toolchain(
        selection.manifest,
        Some(&crate::run::pinned_toolchain()),
    )?;
    // rustc resolves source paths against its working directory, which the OS
    // reports with symlinks resolved; a root reached through a symlink (e.g.
    // `--manifest-path` under macOS's `/var`) would match no source file.
    let root = crate::run::canonical(&metadata.workspace_root)
        .map_err(|error| format!("{}: {error}", metadata.workspace_root.display()))?;
    remove_documents(out)?;
    // The compiler sees paths as Cargo spells them, which follows the manifest. Naming it the way
    // `root` is spelled keeps every source file under the root, however the working directory
    // happens to be written, such as a short 8.3 name on Windows.
    let manifest = selection
        .manifest
        .map_or_else(|| root.join("Cargo.toml"), Path::to_path_buf);

    let members: Vec<&str> = metadata
        .packages
        .iter()
        .map(|package| package.name.as_str())
        .collect();
    let mut clean = cargo("clean", Some(&manifest));
    clean.arg("--target-dir").arg(target);
    clean.args(members.iter().flat_map(|name| ["-p", name]));
    status(clean, "cargo clean")?;

    let mut check = cargo("check", Some(&manifest));
    check.arg("--target-dir").arg(target);
    check.args(packages(selection));
    check
        .env("CARGO_INCREMENTAL", "0")
        .env("RUSTC_WORKSPACE_WRAPPER", crate::run::driver_path()?)
        .env("RSTYLE_CPG_DIR", out)
        .env("RSTYLE_CPG_ROOT", &root)
        .env("RSTYLE_CPG_COMPRESSION", selection.encoding.cli_name())
        .env(threads::VARIABLE, threads::from_environment()?.to_string());
    status(check, "cargo check")?;

    Ok(documents(out)?.len())
}

fn cargo(subcommand: &str, manifest: Option<&Path>) -> std::process::Command {
    let mut command = std::process::Command::new("cargo");
    crate::run::clear_rstyle_environment(&mut command);
    command
        .arg(subcommand)
        .env("RUSTUP_TOOLCHAIN", crate::run::pinned_toolchain())
        .env("RUSTC_WRAPPER", "")
        .env_remove("RUSTC");
    if let Some(manifest) = manifest {
        command.arg("--manifest-path").arg(manifest);
    }

    command
}

fn packages(selection: &Selection<'_>) -> Vec<String> {
    let mut args: Vec<String> = match selection.packages {
        [] => vec!["--workspace".into()],
        names => names
            .iter()
            .flat_map(|name| ["-p".to_string(), name.clone()])
            .collect(),
    };
    if selection.all_targets {
        args.push("--all-targets".into());
    }
    args
}

// rstyle-allow(side_effect_density): process boundary: runs one cargo command
fn status(mut command: std::process::Command, what: &str) -> Result<(), String> {
    let status = command
        .status()
        .map_err(|error| format!("{what}: {error}"))?;
    match status.success() {
        true => Ok(()),
        false => Err(format!("{what} failed with {status}")),
    }
}

/// The documents an emit wrote to `dir`, in name order.
// rstyle-allow(side_effect_density): IO boundary: lists the output directory
pub(crate) fn documents(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let mut documents = Vec::new();
    for entry in entries {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path.to_string_lossy().ends_with(".cpg.json")
            || path.to_string_lossy().ends_with(".cpg.json.zst")
        {
            documents.push(path);
        }
    }
    documents.sort();

    Ok(documents)
}

// rstyle-allow(side_effect_density): IO boundary: removes documents of an earlier run
fn remove_documents(dir: &Path) -> Result<(), String> {
    // Standalone exports have no manifest. Remove a prior sealed capture's
    // manifest before refreshing its documents so readers cannot use stale seals.
    let manifest = dir.join(cpg::transport::DOCUMENTS_MANIFEST);
    match std::fs::remove_file(&manifest) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("{}: {error}", manifest.display())),
    }
    for path in documents(dir)? {
        std::fs::remove_file(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    }
    Ok(())
}

/// Store a frontend's streaming JSON text sequence as a sealed capture.
pub fn ingest(out: &Path, encoding: cpg::transport::Encoding) -> Result<(String, u8), String> {
    ingest::run(&mut std::io::stdin().lock(), out, encoding)
}

/// Verify a completed capture or stdin stream and return a structured receipt.
pub fn receive(args: &CpgReceiveArgs, format: Format) -> Result<(String, u8), String> {
    input::receive(args, format)
}
