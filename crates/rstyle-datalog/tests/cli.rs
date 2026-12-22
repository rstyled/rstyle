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
fn cli_runs_the_rules_a_store_manifest_holds_and_refuses_the_rest() {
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
    let demand = Demand {
        graphs: true,
        bounds: false,
        values: false,
        flow: true,
        defects: true,
    };
    let facts = FunctionFacts::new(&store, "cli-test-build", demand, false);
    facts.records(&document, Some("sha256:taint-go")).unwrap();
    let manifest = facts.finish().unwrap().manifest;
    let store = store.to_string_lossy().into_owned();
    let from_store = ["--store", &store, "--manifest", &manifest];
    let run = |rule: &str, input: &[&str]| run_cli(&[&["--rule", rule], input].concat());

    let kept = "taint_flow,ignored_result";
    let (cached_ok, cached_out, cached_err) = run(kept, &from_store);
    let (direct_ok, direct_out, _) = run(kept, &[&file]);
    let (all_ok, _, all_err) = run("all", &from_store);
    let (schema_ok, schema_out, _) = run_cli(&[&["--schema"], &from_store[..]].concat());
    let misused: [&[&str]; 2] = [&["--store", &store], &[&from_store[..], &[&file]].concat()];
    let misused_fail = misused.iter().all(|args| !run_cli(args).0);
    std::fs::remove_dir_all(&store).unwrap();

    let timing = |text: &str| -> String {
        let lines = text.lines().filter(|line| !line.starts_with('('));
        lines.collect::<Vec<_>>().join("\n")
    };
    assert!(cached_ok && direct_ok && schema_ok && !all_ok && misused_fail);
    assert!(
        cached_out.starts_with("== taint_flow ==") && cached_out.contains("== ignored_result ==")
    );
    assert_eq!(timing(&cached_out), timing(&direct_out));
    assert!(cached_err.contains("loaded 1 fact pack(s)"), "{cached_err}");
    assert!(
        schema_out.starts_with("Loaded 1 fact pack(s)"),
        "{schema_out}"
    );
    assert!(all_err.contains("pass the run's manifest"), "{all_err}");
}

#[test]
fn cli_batches_multiple_queries_in_one_load() {
    let f = fixture_str("taint-go.cpg.json");
    let dl = std::env::temp_dir().join(format!("rstyle-datalog-batch-{}.dl", std::process::id()));
    std::fs::write(
        &dl,
        "f(Fn, File) :- fn_def(Fn, _, File, _, _, _, _, _).\nf(Fn, File)",
    )
    .unwrap();
    let dl_str = dl.to_string_lossy().into_owned();

    let (ok, stdout, stderr) = run_cli(&[
        "--rule",
        "taint_flow",
        "-f",
        &dl_str,
        "-q",
        "unit(U, L, _, _)",
        "-q",
        "fn_def(_, Name, File, _, _, _, _, _)",
        "--json",
        &f,
    ]);
    let _ = std::fs::remove_file(&dl);
    assert!(ok, "batch failed: {stderr}");
    let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let arr = parsed.as_array().expect("multi-source JSON array");
    assert_eq!(arr.len(), 4);
    assert_eq!(arr[0]["rule"], "taint_flow");
    assert_eq!(arr[1]["rule"], dl_str);
    assert_eq!(arr[2]["rule"], "query#1");
    assert_eq!(arr[3]["rule"], "query#2");
    for entry in arr {
        let tables = entry["report"]["tables"].as_array().unwrap();
        assert_eq!(tables.len(), 1);
        let rows = tables[0]["rows"].as_array().unwrap();
        assert!(!rows.is_empty(), "no rows for {}", entry["rule"]);
    }
}

#[test]
fn cli_filters_only_file_before_limit() {
    let f = fixture_str("taint-go.cpg.json");
    let functions = "fn_def(_, Name, File, _, _, _, _, _)";
    let cases: &[(&[&str], bool)] = &[
        (
            &[
                "--rule",
                "taint_flow",
                "--only-file",
                "sub/a.go",
                "--limit",
                "10",
            ],
            true,
        ),
        (
            &["-q", functions, "--only-file", "a.go", "--limit", "10"],
            true,
        ),
        (
            &[
                "--rule",
                "taint_flow",
                "--only-file",
                "./",
                "--only-file",
                "does-not-exist.go",
                "--limit",
                "10",
            ],
            false,
        ),
        (
            &["-q", "unit(U, L, _, _)", "--only-file", "does-not-exist.go"],
            true,
        ),
    ];
    for &(args, expect_rows) in cases {
        let (ok, stdout, stderr) = run_cli(&[args, &["--json", &f]].concat());
        assert!(ok, "{args:?}: {stderr}");
        let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        let rows = report["tables"][0]["rows"].as_array().unwrap();
        assert_eq!(!rows.is_empty(), expect_rows, "{args:?}");
    }
}

#[test]
fn path_budget_only_limits_symbolic_search() {
    let file = fixture_str("example.cpg.json");
    let source = r#"
        path_candidate(F,E,E,T) :- flow_member(F,E,E), cfg_edge(F,E,T,"normal",_).
        path_feasibility(F,E,_,T,"feasible","witness")
    "#;
    let (ok, out, _) = run_cli(&["--path-budget", "1", "--json", "-q", source, &file]);
    assert!(ok);
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    let rows = json["tables"][0]["rows"].as_array().unwrap();
    assert!(rows.len() > 1);
    let (ok, _, err) = run_cli(&["--path-budget", "0", "-q", source, &file]);
    assert!(!ok && err.contains("--path-budget"));
}
