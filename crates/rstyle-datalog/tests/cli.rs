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

const BAD_CLI_CASES: &[&[&str]] = &[
    &["--help"],
    &["-h"],
    &["--bogus"],
    &["-q"],
    &["-f"],
    &["--rule"],
    &["--limit"],
    &[],
];

#[test]
fn cli_limit_and_errors_and_help() {
    let f = fixture_str("callables-go.cpg.json");
    let (ok_lim, out_lim, _) =
        run_cli(&["--limit", "1", "-q", "fn_def(Fn, _, _, _, _, _, _, _)", &f]);
    let (ok_short, out_short, _) = run_cli(&[
        "-l",
        "1",
        "--json",
        "-q",
        "fn_def(Fn, _, _, _, _, _, _, _)",
        &f,
    ]);
    let parsed = serde_json::from_str::<serde_json::Value>(&out_short).ok();
    let json_len_one = parsed.is_some_and(|v| {
        v["tables"][0]["rows"]
            .as_array()
            .is_some_and(|r| r.len() == 1)
    });
    let all_failed =
        BAD_CLI_CASES.iter().all(|args| !run_cli(args).0) && !run_cli(&["--limit", "abc", &f]).0;
    assert!(ok_lim && out_lim.contains("showing 1 of") && ok_short && json_len_one && all_failed);
}

#[test]
fn cli_builtin_rules_and_unknown_rule() {
    let f = fixture_str("taint-cxx.cpg.json");
    let cases: &[(&[&str], bool, &str)] = &[
        (&["--rule", "taint_flow", &f], true, "system"),
        (&["--rule", "ignored_result", &f], true, "rows"),
        (&["--rule", "dead_store", &f], true, "rows"),
        (&["--rule", "unknown_rule", &f], false, ""),
    ];
    let ok = cases.iter().all(|(args, want_ok, needle)| {
        let (success, stdout, _) = run_cli(args);
        success == *want_ok && stdout.contains(needle)
    });
    assert!(ok);
}

#[test]
fn cli_runs_multiple_builtin_rules_on_one_input() {
    let file = fixture_str("taint-go.cpg.json");
    let (success, stdout, _) = run_cli(&["--rule", "all", "--json", &file]);
    let parsed = serde_json::from_str::<serde_json::Value>(&stdout).ok();
    let names: Vec<_> = parsed
        .as_ref()
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|report| report["rule"].as_str())
        .collect();
    assert!(success);
    assert_eq!(names, ["taint_flow", "ignored_result", "dead_store"]);
}

#[test]
fn cli_reads_rs_fact_packs_from_a_run_manifest() {
    use rstyle_core::cpg::records::Demand;
    use rstyle_core::cpg::store::facts::FunctionFacts;

    let file = fixture_str("taint-go.cpg.json");
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let document = rstyle_core::cpg::layout::bundle(vec![value]).unwrap();
    let store =
        std::env::temp_dir().join(format!("rstyle-datalog-cli-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&store);
    std::fs::create_dir_all(&store).unwrap();
    let facts = FunctionFacts::new(
        &store,
        "cli-test-build",
        Demand {
            flow: true,
            defects: true,
            ..Demand::default()
        },
        false,
    );
    facts.records(&document, None).unwrap();
    let manifest = facts.finish().unwrap().manifest;
    let store_arg = store.to_string_lossy().into_owned();
    let (cached_ok, cached_out, _) = run_cli(&[
        "--rule",
        "taint_flow",
        "--store",
        &store_arg,
        "--manifest",
        &manifest,
        "--json",
    ]);
    let (direct_ok, direct_out, _) = run_cli(&["--rule", "taint_flow", "--json", &file]);
    let cached = serde_json::from_str::<serde_json::Value>(&cached_out).ok();
    let direct = serde_json::from_str::<serde_json::Value>(&direct_out).ok();
    let same_rows = cached
        .as_ref()
        .and_then(|value| value["tables"][0]["rows"].as_array())
        == direct
            .as_ref()
            .and_then(|value| value["tables"][0]["rows"].as_array());
    std::fs::remove_dir_all(store).unwrap();
    assert!(cached_ok && direct_ok && same_rows);
}
