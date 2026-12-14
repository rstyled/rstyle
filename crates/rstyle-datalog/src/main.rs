//! CLI for running Datalog queries over Rstyle `compat.cpg` JSON files.
//!
//! Usage:
//!   rstyle-datalog --schema <file.cpg.json...>
//!   rstyle-datalog --rule all <file-or-dir...>
//!   rstyle-datalog --rule all --store <store-dir> --manifest <digest>
//!   rstyle-datalog -q '<query or program>' [--json] <file.cpg.json...>
//!   rstyle-datalog -f <rules.dl> [--json] <file.cpg.json...>

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use rstyle_datalog::{Cell, CpgEngine, QueryTable, RunReport, builtin_rule};

enum SourceSpec {
    Rule(String),
    Query(String),
    File(PathBuf),
}

struct Args {
    schema: bool,
    json: bool,
    limit: Option<usize>,
    sources: Vec<SourceSpec>,
    only_files: Vec<String>,
    store: Option<PathBuf>,
    manifest: Option<String>,
    cpg_files: Vec<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = env::args().skip(1);
    let mut out = Args {
        schema: false,
        json: false,
        limit: None,
        sources: Vec::new(),
        only_files: Vec::new(),
        store: None,
        manifest: None,
        cpg_files: Vec::new(),
    };
    while let Some(arg) = args.next() {
        out = apply_arg(out, &arg, &mut args)?;
    }
    if out.cpg_files.is_empty() && out.store.is_none() {
        return Err(format!(
            "expected CPG documents or --store with --manifest\n\n{}",
            usage()
        ));
    }
    if out.store.is_some() != out.manifest.is_some() {
        return Err("--store and --manifest must be used together".into());
    }
    if out.store.is_some() && !out.cpg_files.is_empty() {
        return Err("use either CPG documents or --store, not both".into());
    }
    Ok(out)
}

fn apply_value_arg(out: Args, arg: &str, value: String) -> Result<Args, String> {
    match arg {
        "-l" | "--limit" => {
            let n = value
                .parse::<usize>()
                .map_err(|_| format!("invalid --limit value: {value}"))?;
            Ok(Args {
                limit: Some(n),
                ..out
            })
        }
        "-r" | "--rule" => Ok(with_source(out, SourceSpec::Rule(value))),
        "-q" | "--query" => Ok(with_source(out, SourceSpec::Query(value))),
        "-f" | "--file" => Ok(with_source(out, SourceSpec::File(PathBuf::from(value)))),
        "--only-file" => Ok(with_only_file(out, &value)),
        "--store" => Ok(Args {
            store: Some(PathBuf::from(value)),
            ..out
        }),
        _ => Ok(Args {
            manifest: Some(value),
            ..out
        }),
    }
}

fn with_source(mut out: Args, spec: SourceSpec) -> Args {
    out.sources.push(spec);
    out
}

fn with_only_file(mut out: Args, value: &str) -> Args {
    let norm = normalize_rel_path(value);
    if !norm.is_empty() {
        out.only_files.push(norm);
    }
    out
}

fn apply_arg(
    out: Args,
    arg: &str,
    rest: &mut impl Iterator<Item = String>,
) -> Result<Args, String> {
    match arg {
        "--schema" => Ok(Args {
            schema: true,
            ..out
        }),
        "--json" => Ok(Args { json: true, ..out }),
        "-l" | "--limit" | "-r" | "--rule" | "-q" | "--query" | "-f" | "--file" | "--only-file"
        | "--store" | "--manifest" => {
            let value = rest
                .next()
                .ok_or_else(|| format!("missing value for {arg}"))?;
            apply_value_arg(out, arg, value)
        }
        "-h" | "--help" => Err(usage()),
        other if other.starts_with('-') => Err(format!("unknown flag: {other}\n\n{}", usage())),
        path => {
            let mut cpg_files = out.cpg_files;
            cpg_files.push(PathBuf::from(path));
            Ok(Args { cpg_files, ..out })
        }
    }
}

fn usage() -> String {
    [
        "rstyle-datalog — Datalog query engine over Rstyle compat.cpg documents",
        "",
        "Usage:",
        "  rstyle-datalog --schema <file-or-dir...>",
        "  rstyle-datalog --rule <name[,name...]|all> [--only-file <path>...] [--limit <N>] [--json] <file-or-dir...>",
        "  rstyle-datalog --rule <name[,name...]|all> --store <store-dir> --manifest <digest> [--only-file <path>...] [--limit <N>] [--json]",
        "  rstyle-datalog -q '<query or program>'... [-f <rules.dl>...] [--only-file <path>...] [--limit <N>] [--json] <file-or-dir...>",
        "",
        "Multiple --rule, -q, and -f flags can be combined to run in a single CPG load.",
        "--only-file filters output rows to matching files (by File/TargetFile/Path or Fn) before --limit applies.",
        "--manifest takes either digest `rstyle --store` prints. The run's (\"run kept in\") reads its CPG",
        "documents and answers every query. The facts' (\"facts kept in\") loads faster but holds no relation of",
        "the document itself (`unit`, `cpg_node`, `cfg_edge`, `callback_edge`, `flow_write`): it refuses `dead_store` and `all`.",
        "Note: matchesRegex/notMatchesRegex strings use single backslashes (e.g. `\\.`, not `\\\\.`).",
    ]
    .join("\n")
}

fn format_table(table: &QueryTable, total_rows: usize) -> String {
    if table.rows.is_empty() {
        return format!("(0 rows, {:.2}ms)", table.elapsed_ms);
    }
    let widths = column_widths(table);
    let header = table
        .columns
        .iter()
        .enumerate()
        .map(|(i, c)| format!("{c:<w$}", w = widths[i]))
        .collect::<Vec<_>>()
        .join(" | ");
    let sep = widths
        .iter()
        .map(|w| "-".repeat(*w))
        .collect::<Vec<_>>()
        .join("-+-");
    let body = table
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .enumerate()
                .map(|(i, cell)| format!("{:<w$}", cell.to_string(), w = widths[i]))
                .collect::<Vec<_>>()
                .join(" | ")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let count_note = if total_rows > table.rows.len() {
        format!("showing {} of {} rows", table.rows.len(), total_rows)
    } else {
        format!("{} rows", table.rows.len())
    };
    let footer = format!("({count_note}, {:.2}ms)", table.elapsed_ms);
    format!("{header}\n{sep}\n{body}\n{footer}")
}

// rstyle-allow(algorithmic_complexity): a column is as wide as its widest cell, so every cell is read once
fn column_widths(table: &QueryTable) -> Vec<usize> {
    (0..table.columns.len())
        .map(|i| {
            let max_cell = table
                .rows
                .iter()
                .filter_map(|r| r.get(i))
                .map(|cell| cell.to_string().len())
                .max()
                .unwrap_or(0);
            table.columns[i].len().max(max_cell)
        })
        .collect()
}

fn normalize_rel_path(path: &str) -> String {
    let slash = path.replace('\\', "/");
    let trimmed = slash.trim_start_matches("./").trim_end_matches('/');
    trimmed.to_owned()
}

fn path_matches_filter(candidate: &str, filters: &[String]) -> bool {
    let clean = normalize_rel_path(candidate);
    filters.iter().any(|target| {
        clean == *target
            || clean
                .strip_suffix(target.as_str())
                .is_some_and(|p| p.ends_with('/'))
            || target
                .strip_suffix(clean.as_str())
                .is_some_and(|p| p.ends_with('/'))
    })
}

fn filter_table_rows(table: &mut QueryTable, engine: &CpgEngine, filters: &[String]) {
    if filters.is_empty() {
        return;
    }
    let file_col = table
        .columns
        .iter()
        .position(|c| matches!(c.as_str(), "TargetFile" | "File" | "Path"));
    let fn_col = table
        .columns
        .iter()
        .position(|c| matches!(c.as_str(), "Fn" | "FnId" | "Function"));
    if let Some(col) = file_col {
        table.rows.retain(|row| {
            matches!(row.get(col), Some(Cell::Str(path)) if path_matches_filter(path, filters))
        });
    } else if let Some(col) = fn_col {
        table.rows.retain(|row| {
            matches!(row.get(col), Some(Cell::Str(fn_id)) if engine.fn_file(fn_id).is_some_and(|p| path_matches_filter(p, filters)))
        });
    }
}

fn apply_filter_and_limit(
    mut report: RunReport,
    engine: &CpgEngine,
    filters: &[String],
    limit: Option<usize>,
) -> (RunReport, Vec<usize>) {
    for table in &mut report.tables {
        filter_table_rows(table, engine, filters);
    }
    let totals: Vec<usize> = report.tables.iter().map(|t| t.rows.len()).collect();
    if let Some(max_rows) = limit {
        for table in &mut report.tables {
            table.rows.truncate(max_rows);
        }
    }
    (report, totals)
}

fn format_report(report: &RunReport, totals: &[usize], json: bool) -> String {
    if json {
        return serde_json::to_string_pretty(report).expect("RunReport is serializable");
    }
    let rendered = report
        .tables
        .iter()
        .zip(totals)
        .map(|(table, &total)| format_table(table, total))
        .collect::<Vec<_>>()
        .join("\n\n");
    format!("{rendered}\n")
}

fn format_reports(reports: &[(String, RunReport, Vec<usize>)], json: bool) -> String {
    if reports.len() == 1 {
        let (_, report, totals) = &reports[0];
        return format_report(report, totals, json);
    }
    if json {
        let named: Vec<_> = reports
            .iter()
            .map(|(name, report, _)| serde_json::json!({ "rule": name, "report": report }))
            .collect();
        return serde_json::to_string_pretty(&named).expect("run reports are serializable");
    }
    reports
        .iter()
        .map(|(name, report, totals)| {
            format!("== {name} ==\n{}", format_report(report, totals, false))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn load_query_sources(args: &Args) -> Result<Option<Vec<(String, String)>>, String> {
    if args.schema || args.sources.is_empty() {
        return Ok(None);
    }
    let mut out = Vec::new();
    let mut query_idx = 0usize;
    let query_total = args
        .sources
        .iter()
        .filter(|s| matches!(s, SourceSpec::Query(_)))
        .count();
    for spec in &args.sources {
        match spec {
            SourceSpec::Rule(name) => out.extend(resolve_rules(name)?),
            SourceSpec::Query(q) => {
                query_idx += 1;
                let label = if query_total == 1 {
                    "query".to_owned()
                } else {
                    format!("query#{query_idx}")
                };
                out.push((label, q.clone()));
            }
            SourceSpec::File(path) => {
                let source = fs::read_to_string(path)
                    .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
                out.push((path.display().to_string(), source));
            }
        }
    }
    Ok(Some(out))
}

fn resolve_rules(input: &str) -> Result<Vec<(String, String)>, String> {
    let names: Vec<_> = input.split(',').map(str::trim).collect();
    let names = if names.as_slice() == ["all"] {
        vec!["taint_flow", "ignored_result", "dead_store"]
    } else {
        names
    };
    let mut seen = BTreeSet::new();
    names
        .into_iter()
        .map(|name| {
            let canonical = match name {
                "taint" | "taint_flow" => "taint_flow",
                "ignored_result" => "ignored_result",
                "dead_store" => "dead_store",
                _ => return Err(format!("unknown built-in rule `{name}`")),
            };
            if !seen.insert(canonical) {
                return Err(format!(
                    "built-in rule `{canonical}` is listed more than once"
                ));
            }
            let source = builtin_rule(canonical).expect("canonical rule has a source");
            Ok((canonical.to_owned(), source.to_owned()))
        })
        .collect()
}

// rstyle-allow(side_effect_density): CLI orchestration boundary: loads query/CPG inputs and formats output
fn execute() -> Result<(Option<String>, String), String> {
    let args = parse_args()?;
    let sources = load_query_sources(&args)?;
    let mut source_texts: Vec<&str> = sources
        .as_ref()
        .into_iter()
        .flatten()
        .map(|(_, source)| source.as_str())
        .collect();
    if !args.only_files.is_empty() && !source_texts.is_empty() {
        source_texts.push("fn_def(_, _, _, _, _, _, _, _)");
    }
    let engine = load_engine(&args, &source_texts)?;
    let Some(sources) = sources else {
        return Ok((None, engine.format_schema()));
    };
    let reports = run_sources(&engine, sources, &args.only_files, args.limit)?;
    let body = format_reports(&reports, args.json);
    let eval_ms: f64 = reports
        .iter()
        .map(|(_, report, _)| report.total_eval_ms)
        .sum();
    let loaded = loaded_description(&engine);
    let summary = (!args.json).then(|| {
        format!(
            "[loaded {loaded}, {} fn(s), {} facts in {:.2}ms; evaluated in {:.2}ms]",
            engine.functions_loaded(),
            engine.total_facts(),
            engine.load_elapsed().as_secs_f64() * 1000.0,
            eval_ms
        )
    });
    Ok((summary, body))
}

fn load_engine(args: &Args, sources: &[&str]) -> Result<CpgEngine, String> {
    match (&args.store, &args.manifest) {
        (Some(store), Some(manifest)) => {
            CpgEngine::from_store_manifest_for_queries(store, manifest, sources)
        }
        _ if !sources.is_empty() => CpgEngine::from_paths_for_queries(&args.cpg_files, sources),
        _ => CpgEngine::from_paths(&args.cpg_files),
    }
}

fn run_sources(
    engine: &CpgEngine,
    sources: Vec<(String, String)>,
    only_files: &[String],
    limit: Option<usize>,
) -> Result<Vec<(String, RunReport, Vec<usize>)>, String> {
    let run = |(name, source): (String, String)| {
        let (report, totals) =
            apply_filter_and_limit(engine.run(&source)?, engine, only_files, limit);
        Ok((name, report, totals))
    };
    sources.into_iter().map(run).collect()
}

fn loaded_description(engine: &CpgEngine) -> String {
    if engine.packs_loaded() > 0 {
        format!("{} fact pack(s)", engine.packs_loaded())
    } else {
        format!("{} doc(s)", engine.documents_loaded())
    }
}

fn write_to(out: &mut impl Write, text: &str) -> Result<(), String> {
    match out.write_all(text.as_bytes()) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(err) => Err(format!("failed writing output: {err}")),
    }
}

// rstyle-allow(side_effect_density): CLI stdout/stderr output boundary
fn finish_success(
    out: &mut impl Write,
    err: &mut impl Write,
    summary: Option<String>,
    body: &str,
) -> ExitCode {
    if let Some(line) = summary {
        let _ = writeln!(err, "{line}");
    }
    match write_to(out, body) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            let _ = writeln!(err, "{msg}");
            ExitCode::FAILURE
        }
    }
}

fn print_success(summary: Option<String>, body: String) -> ExitCode {
    finish_success(
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
        summary,
        &body,
    )
}

fn main() -> ExitCode {
    match execute() {
        Ok((summary, body)) => print_success(summary, body),
        Err(msg) => {
            let _ = writeln!(io::stderr().lock(), "{msg}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FailWriter(io::ErrorKind);

    impl Write for FailWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(self.0, "simulated"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn finish_success_ignores_broken_pipe_and_fails_on_other_errors() {
        let (mut buf, mut err) = (Vec::new(), Vec::new());
        let ok = finish_success(&mut buf, &mut err, Some("s".into()), "hi") == ExitCode::SUCCESS
            && buf == b"hi"
            && err == b"s\n";
        let pipe = finish_success(
            &mut FailWriter(io::ErrorKind::BrokenPipe),
            &mut Vec::new(),
            None,
            "hi",
        ) == ExitCode::SUCCESS;
        let mut fail_err = Vec::new();
        let other = finish_success(
            &mut FailWriter(io::ErrorKind::PermissionDenied),
            &mut fail_err,
            None,
            "hi",
        ) == ExitCode::FAILURE
            && !fail_err.is_empty();
        let flushed = FailWriter(io::ErrorKind::Other).flush().is_ok();
        assert!(ok && pipe && other && flushed);
    }

    #[test]
    fn rule_list_expands_all_and_rejects_duplicates_or_empty_names() {
        let all: Vec<_> = resolve_rules("all")
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        let selected: Vec<_> = resolve_rules("dead_store, ignored_result")
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(all, ["taint_flow", "ignored_result", "dead_store"]);
        assert_eq!(selected, ["dead_store", "ignored_result"]);
        assert!(resolve_rules("dead_store,").is_err());
        assert!(resolve_rules("all,dead_store").is_err());
        assert!(resolve_rules("taint,taint_flow").is_err());
    }

    #[test]
    fn path_matches_filter_handles_exact_and_either_side_suffix() {
        let f = vec!["src/a.go".to_owned()];
        assert!(path_matches_filter("./src/a.go", &f));
        assert!(path_matches_filter("pkg/src/a.go", &f));
        assert!(path_matches_filter("a.go", &f));
        assert!(!path_matches_filter("other/b.go", &f));
        assert!(!path_matches_filter("extra_a.go", &f));
    }
}
