use std::path::PathBuf;
use std::process::Command;

fn run_cli(args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_rstyle-datalog"))
        .args(args)
        .output()
        .expect("spawn rstyle-datalog");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn fixture_str(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../rstyle-core/src/cpg/testdata")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

#[test]
fn cli_schema_and_default_mode() {
    let f = fixture_str("callables-go.cpg.json");
    let cases: &[(&[&str], &str)] = &[
        (&["--schema", &f], "Derived stdlib relations"),
        (&[&f], "fn_def"),
    ];
    let ok = cases.iter().all(|(args, needle)| {
        let (success, stdout, _) = run_cli(args);
        success && stdout.contains(needle)
    });
    assert!(ok);
}

#[test]
fn cli_query_table_empty_and_json() {
    let f = fixture_str("callables-go.cpg.json");
    let (ok_t, out_t, err_t) =
        run_cli(&["-q", "reaches_effect(Fn, Kind, Origin, Detail, Line)", &f]);
    let (ok_e, out_e, _) = run_cli(&["--query", "unit(\"none\", _, _, _)", &f]);
    let (ok_j, out_j, _) = run_cli(&["--json", "-q", "unit(U, L, _, _)", &f]);
    let parsed = serde_json::from_str::<serde_json::Value>(&out_j).ok();
    let has_tables = parsed.is_some_and(|v| v["tables"].is_array());
    let valid = ok_t
        && out_t.contains("os.Remove")
        && err_t.contains("loaded 1 doc(s)")
        && ok_e
        && out_e.contains("(0 rows")
        && ok_j
        && has_tables;
    assert!(valid);
}

fn run_query_file_case(content: &str, f: &str) -> bool {
    let dl = std::env::temp_dir().join(format!("rstyle-datalog-cli-{}.dl", std::process::id()));
    let dl_str = dl.to_string_lossy().into_owned();
    let wrote = std::fs::write(&dl, content).is_ok();
    let (ok, out, _) = run_cli(&["-f", &dl_str, f]);
    let _ = std::fs::remove_file(&dl);
    wrote && ok && out.contains("go")
}

#[test]
fn cli_query_from_file() {
    let f = fixture_str("callables-go.cpg.json");
    let ok = run_query_file_case("unit(U, L, _, _)\n", &f);
    assert!(ok && !run_cli(&["--file", "/nonexistent-rstyle-datalog-query.dl", &f]).0);
}

#[test]
fn cli_errors_and_help() {
    let cases: &[&[&str]] = &[&["--help"], &["-h"], &["--bogus"], &["-q"], &["-f"], &[]];
    let all_failed = cases.iter().all(|args| !run_cli(args).0);
    assert!(all_failed);
}
