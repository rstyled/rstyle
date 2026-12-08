//! CLI for running Datalog queries over Rstyle `compat.cpg` JSON files.
//!
//! Usage:
//!   rstyle-datalog --schema <file.cpg.json...>
//!   rstyle-datalog -q '<query or program>' [--json] <file.cpg.json...>
//!   rstyle-datalog -f <rules.dl> [--json] <file.cpg.json...>

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use rstyle_datalog::{CpgEngine, QueryTable, RunReport};

struct Args {
    schema: bool,
    json: bool,
    query: Option<String>,
    query_file: Option<PathBuf>,
    cpg_files: Vec<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = env::args().skip(1);
    let mut out = Args {
        schema: false,
        json: false,
        query: None,
        query_file: None,
        cpg_files: Vec::new(),
    };
    while let Some(arg) = args.next() {
        out = apply_arg(out, &arg, &mut args)?;
    }
    if out.cpg_files.is_empty() {
        return Err(format!(
            "expected at least one .cpg.json file\n\n{}",
            usage()
        ));
    }
    Ok(out)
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
        "-q" | "--query" => {
            let value = rest.next().ok_or("missing value for --query")?;
            Ok(Args {
                query: Some(value),
                ..out
            })
        }
        "-f" | "--file" => {
            let value = rest.next().ok_or("missing value for --file")?;
            Ok(Args {
                query_file: Some(PathBuf::from(value)),
                ..out
            })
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
        "  rstyle-datalog --schema <file.cpg.json...>",
        "  rstyle-datalog -q '<query or program>' [--json] <file.cpg.json...>",
        "  rstyle-datalog -f <rules.dl> [--json] <file.cpg.json...>",
        "",
        "Note: matchesRegex/notMatchesRegex strings use single backslashes (e.g. `\\.`, not `\\\\.`).",
    ]
    .join("\n")
}

fn format_table(table: &QueryTable) -> String {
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
    let footer = format!("({} rows, {:.2}ms)", table.rows.len(), table.elapsed_ms);
    format!("{header}\n{sep}\n{body}\n{footer}")
}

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

fn format_report(report: &RunReport, json: bool) -> String {
    if json {
        return serde_json::to_string_pretty(report).expect("RunReport is serializable");
    }
    let rendered = report
        .tables
        .iter()
        .map(format_table)
        .collect::<Vec<_>>()
        .join("\n\n");
    format!("{rendered}\n")
}

fn load_query_source(args: &Args) -> Result<Option<String>, String> {
    if args.schema {
        return Ok(None);
    }
    match (&args.query, &args.query_file) {
        (Some(q), _) => Ok(Some(q.clone())),
        (None, Some(path)) => fs::read_to_string(path)
            .map(Some)
            .map_err(|e| format!("failed to read {}: {e}", path.display())),
        (None, None) => Ok(None),
    }
}

fn execute() -> Result<(Option<String>, String), String> {
    let args = parse_args()?;
    let engine = CpgEngine::from_paths(&args.cpg_files)?;
    let Some(source) = load_query_source(&args)? else {
        return Ok((None, engine.format_schema()));
    };
    let report = engine.run(&source)?;
    let body = format_report(&report, args.json);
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

fn print_success(summary: Option<String>, body: String) -> ExitCode {
    if let Some(line) = summary {
        eprintln!("{line}");
    }
    print!("{body}");
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    match execute() {
        Ok((summary, body)) => print_success(summary, body),
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}
