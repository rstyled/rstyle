//! CLI for running Datalog queries over Rstyle `compat.cpg` JSON files.
//!
//! Usage:
//!   rstyle-datalog --schema <file.cpg.json...>
//!   rstyle-datalog -q '<query or program>' [--json] <file.cpg.json...>
//!   rstyle-datalog -f <rules.dl> [--json] <file.cpg.json...>

use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use rstyle_datalog::{CpgEngine, QueryTable, RunReport, builtin_rule};

struct Args {
    schema: bool,
    json: bool,
    limit: Option<usize>,
    rule: Option<String>,
    query: Option<String>,
    query_file: Option<PathBuf>,
    cpg_files: Vec<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = env::args().skip(1);
    let mut out = Args {
        schema: false,
        json: false,
        limit: None,
        rule: None,
        query: None,
        query_file: None,
        cpg_files: Vec::new(),
    };
    while let Some(arg) = args.next() {
        out = apply_arg(out, &arg, &mut args)?;
    }
    if out.cpg_files.is_empty() {
        return Err(format!(
            "expected at least one .cpg.json file or directory\n\n{}",
            usage()
        ));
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
        "-r" | "--rule" => Ok(Args {
            rule: Some(value),
            ..out
        }),
        "-q" | "--query" => Ok(Args {
            query: Some(value),
            ..out
        }),
        _ => Ok(Args {
            query_file: Some(PathBuf::from(value)),
            ..out
        }),
    }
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
        "-l" | "--limit" | "-r" | "--rule" | "-q" | "--query" | "-f" | "--file" => {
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
        "rstyle-datalog — Datalog query prototype over Rstyle compat.cpg documents",
        "",
        "Usage:",
        "  rstyle-datalog --schema <file-or-dir...>",
        "  rstyle-datalog --rule <taint_flow|ignored_result|dead_store> [--limit <N>] [--json] <file-or-dir...>",
        "  rstyle-datalog -q '<query or program>' [--limit <N>] [--json] <file-or-dir...>",
        "  rstyle-datalog -f <rules.dl> [--limit <N>] [--json] <file-or-dir...>",
        "",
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

fn apply_limit(mut report: RunReport, limit: Option<usize>) -> (RunReport, Vec<usize>) {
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

fn load_query_source(args: &Args) -> Result<Option<String>, String> {
    if args.schema {
        return Ok(None);
    }
    if let Some(name) = &args.rule {
        return builtin_rule(name)
            .map(|src| Some(src.to_owned()))
            .ok_or_else(|| format!("unknown built-in rule `{name}`"));
    }
    match (&args.query, &args.query_file) {
        (Some(q), _) => Ok(Some(q.clone())),
        (None, Some(path)) => fs::read_to_string(path)
            .map(Some)
            .map_err(|e| format!("failed to read {}: {e}", path.display())),
        (None, None) => Ok(None),
    }
}

// rstyle-allow(side_effect_density): CLI orchestration boundary: loads query/CPG inputs and formats output
fn execute() -> Result<(Option<String>, String), String> {
    let args = parse_args()?;
    let Some(source) = load_query_source(&args)? else {
        let engine = CpgEngine::from_paths(&args.cpg_files)?;
        return Ok((None, engine.format_schema()));
    };
    let engine = CpgEngine::from_paths_for_query(&args.cpg_files, &source)?;
    let (report, totals) = apply_limit(engine.run(&source)?, args.limit);
    let body = format_report(&report, &totals, args.json);
    let summary = (!args.json).then(|| {
        format!(
            "[loaded {} doc(s), {} fn(s), {} facts in {:.2}ms; evaluated in {:.2}ms]",
            engine.documents_loaded(),
            engine.functions_loaded(),
            engine.total_facts(),
            engine.load_elapsed().as_secs_f64() * 1000.0,
            report.total_eval_ms
        )
    });
    Ok((summary, body))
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
}
