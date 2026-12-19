//! Derive value facts from each source document independently of the CPG body helpers.

mod support;

use std::collections::HashSet;
use std::path::Path;

use rstyle_datalog::CpgEngine;
use serde_json::{Value, json};

const QUERIES: &[&str] = &[
    "value_entry(F, Entry)",
    "value_param(F, Pos, Symbol, TypeId)",
    "value_callee(F, Call, Head)",
    "value_mode(F, Node, _)",
    "value_member(F, Record, Member, Init)",
    "value_at(F, Kind, Origin, Node)",
    "value_step(F, From, To, \"store\")",
    "value_call(F, Call, _)",
    "value_argument(F, Call, Pos, Node)",
    "value_field(F, Field, Base, _)",
    "value_seed(F, Kind, Origin, Node)",
    "value_return(F, Entry, Node)",
];

type Facts = HashSet<(&'static str, Value)>;

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn parameters(owner: &Value, signature: &Value) -> Facts {
    let receiver = signature.get("receiver").filter(|v| !v.is_null());
    receiver
        .into_iter()
        .chain(items(&signature["parameters"]))
        .enumerate()
        .map(|(pos, p)| ("value_param", json!([owner, pos, p["symbol"], p["type"]])))
        .collect()
}

fn call_facts(owner: &Value, call: &Value, reference: &Value) -> Facts {
    let id = &call["id"];
    let mut facts = Facts::from([
        ("value_call", json!([owner, id])),
        ("value_seed", json!([owner, "call", id, id])),
    ]);

    // A method's first child is the receiver. Other calls start with the callee.
    let receiver = matches!(reference["dispatch"].as_str(), Some("method" | "dynamic"));
    let written = items(&call["children"]).iter().skip(usize::from(!receiver));
    if reference["dispatch"] == "function_value"
        && let Some(head) = items(&call["children"]).first()
    {
        facts.insert(("value_callee", json!([owner, id, head])));
    }
    let bindings = reference["arguments"].as_array();
    if let Some(bindings) = bindings {
        assert_eq!(bindings.len(), written.len(), "argument bindings for {id}");
    }
    for (index, child) in written.enumerate() {
        let (pos, value) = match bindings {
            None => (index as i64, child),
            Some(bindings) => {
                let binding = &bindings[index];
                let pos = binding["position"].as_i64().unwrap_or(-1);
                let value = binding
                    .get("value")
                    .filter(|v| !v.is_null())
                    .unwrap_or(child);
                (pos, value)
            }
        };
        facts.insert(("value_argument", json!([owner, id, pos, value])));
        facts.insert(("value_mode", json!([owner, value])));
    }
    facts
}

fn member_facts(owner: &Value, node: &Value) -> Facts {
    let id = &node["id"];
    let mut facts = Facts::from([("value_seed", json!([owner, "record", id, id]))]);
    let members = items(&node["members"]);
    let children = items(&node["children"]);
    for (i, member) in members.iter().enumerate().filter(|(_, m)| *m != "") {
        facts.insert(("value_member", json!([owner, id, member, children[i]])));
    }
    facts
}

fn simple_stores(owner: &Value, function: &Value) -> Facts {
    let nodes = items(&function["nodes"]);
    let kind = |id: &Value| nodes.iter().find(|n| n["id"] == *id).unwrap()["kind"].as_str();
    let mut facts = Facts::new();
    for node in nodes {
        if node["kind"] != "assignment" && node["kind"] != "local_declaration" {
            continue;
        }
        let [target, value] = items(&node["children"]) else {
            continue;
        };
        if matches!(
            kind(target),
            Some("identifier" | "pattern_binding" | "field_access")
        ) && kind(value) != Some("type_annotation")
        {
            facts.insert(("value_step", json!([owner, value, target])));
        }
    }
    facts
}

fn node_facts(owner: &Value, function: &Value) -> Facts {
    let mut facts = Facts::new();
    for node in items(&function["nodes"]) {
        let id = &node["id"];
        match node["kind"].as_str().unwrap() {
            "call" => {
                let reference = items(&function["refs"])
                    .iter()
                    .find(|r| r["node"] == *id)
                    .unwrap_or(&Value::Null);
                facts.extend(call_facts(owner, node, reference));
            }
            "record_construction" => {
                facts.extend(member_facts(owner, node));
            }
            "field_access" => {
                let base = items(&node["children"]).first().expect("field base");
                facts.insert(("value_field", json!([owner, id, base])));
            }
            _ => {}
        }
    }
    facts
}

fn reachable(graph: &Value) -> HashSet<&Value> {
    let mut pending = vec![&graph["entry"]];
    let mut seen = HashSet::new();
    while let Some(source) = pending.pop() {
        if seen.insert(source) {
            for edge in items(&graph["edges"]) {
                if edge["source"] == *source {
                    pending.push(&edge["target"]);
                }
            }
        }
    }
    seen
}

fn explicit_returns(owner: &Value, function: &Value, graph: &Value) -> Facts {
    let members = reachable(graph);
    let mut facts = Facts::new();
    for node in items(&function["nodes"]) {
        if node["kind"] == "return" && members.contains(&node["id"]) {
            for operand in items(&node["children"]) {
                facts.insert(("value_return", json!([owner, graph["entry"], operand])));
            }
        }
    }
    facts
}

fn expected(unit: &Value) -> Facts {
    let mut facts = Facts::new();
    for function in items(&unit["functions"]) {
        let definition = items(&unit["definitions"])
            .iter()
            .find(|d| d["id"] == function["definition"])
            .unwrap();
        let owner = &definition["stable_identity"];
        let sites = parameters(owner, &function["signature"]);
        let nodes = node_facts(owner, function);
        let stores = simple_stores(owner, function);
        facts.extend(sites.into_iter().chain(nodes).chain(stores));
        facts.insert(("value_entry", json!([owner, function["cfg"]["entry"]])));

        let cfg = &function["cfg"];
        for graph in std::iter::once(cfg).chain(items(&cfg["closures"])) {
            facts.extend(explicit_returns(owner, function, graph));
        }
    }
    facts
}

fn emitted(path: &Path) -> Facts {
    let engine = CpgEngine::from_paths_for_queries(&[path], QUERIES).unwrap();
    let mut facts = Facts::new();
    for query in QUERIES {
        let name = query.split_once('(').unwrap().0;
        let report = engine.run(query).unwrap();
        facts.extend(report.tables[0].rows.iter().map(|row| (name, json!(row))));
    }
    facts
}

fn source_cases(function: &Value) -> HashSet<&'static str> {
    let calls: HashSet<_> = items(&function["nodes"])
        .iter()
        .filter(|node| node["kind"] == "call")
        .map(|node| &node["id"])
        .collect();
    let refs = items(&function["refs"])
        .iter()
        .filter(|r| calls.contains(&r["node"]));

    let mut cases = HashSet::new();
    if function["signature"]["receiver"].is_object() {
        cases.insert("receiver");
    }
    for reference in refs {
        if reference["closure"].is_string() {
            cases.insert("closure call");
        }
        if reference["status"] == "unresolved" {
            cases.insert("unresolved call");
        }
    }
    cases
}

fn check_fixture(path: &Path) -> HashSet<&'static str> {
    let doc: Value = rstyle_core::cpg::transport::read_json(path).unwrap();
    let unit = &doc["unit"];
    let expected = expected(unit);
    let actual = emitted(path);
    for (_, seed) in expected.iter().filter(|(name, _)| *name == "value_seed") {
        assert!(
            actual.contains(&("value_at", seed.clone())),
            "{path:?} lost origin {seed}"
        );
    }
    let missing = expected.difference(&actual).next();
    assert_eq!(missing, None, "{path:?} missing facts");
    // The source check covers subsets of seeds, steps, returns and reachable origins.
    let extra = actual.difference(&expected).find(|(name, _)| {
        !matches!(
            *name,
            "value_seed" | "value_return" | "value_at" | "value_step"
        )
    });
    assert_eq!(extra, None, "{path:?} unexpected facts");

    let functions = items(&unit["functions"]);
    let closures: HashSet<_> = functions
        .iter()
        .flat_map(|f| items(&f["cfg"]["closures"]))
        .map(|graph| &graph["entry"])
        .collect();
    let mut cases: HashSet<_> = functions.iter().flat_map(source_cases).collect();
    if path.extension().is_some_and(|ext| ext == "zst") {
        cases.insert("compressed");
    }
    for (name, row) in expected {
        cases.insert(match name {
            "value_seed" if row[1] == "record" => "record seed",
            "value_argument" if row[2] == -1 => "unknown position",
            "value_return" if closures.contains(&row[1]) => "closure return",
            _ => name,
        });
    }
    cases
}

#[test]
fn all_fixture_values_cover_the_source_json() {
    let cases: HashSet<_> = support::fixtures()
        .flat_map(|path| check_fixture(&path))
        .collect();
    check_cases(&cases);
}

fn check_cases(cases: &HashSet<&str>) {
    for case in [
        "compressed",
        "value_param",
        "value_callee",
        "value_step",
        "value_member",
        "receiver",
        "value_call",
        "closure call",
        "unresolved call",
        "value_argument",
        "unknown position",
        "value_field",
        "value_seed",
        "record seed",
        "value_return",
        "closure return",
    ] {
        assert!(cases.contains(case), "no fixture covers {case}");
    }
}
