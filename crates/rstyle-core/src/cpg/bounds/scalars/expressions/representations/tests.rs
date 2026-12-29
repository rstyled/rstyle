use super::super::tests::expression;
use super::*;
use crate::cpg::bounds::scalars::test_support::{with_facts, with_tables};
use crate::cpg::model::Document;
use crate::cpg::tree::Tables;
use crate::runtime_bounds::contracts::Contracts;
use serde_json::{Value, json};

const CONTRACT: &str = r#"
operation = "example:reinterpret"
identity = "standard.read"
[domains]
"example:number" = { kind = "integer", bits = 8, ranges = [[0, 255]] }
"example:letter" = { kind = "char", bits = 8, ranges = [[10, 12], [18, 19]] }
"#;

fn contract() -> Reinterpretation {
    toml::from_str(CONTRACT).unwrap()
}

fn document() -> Value {
    let mut doc = expression("add", 0, 0);
    let unit = &mut doc["unit"];
    let types = unit["types"].as_array_mut().unwrap();
    types[1]["signed"] = json!(false);
    types.extend([
        json!({"id":"letter","kind":"char","key":"example:letter","spelling":"letter"}),
        json!({"id":"src","kind":"parameter","index":0,"spelling":"A"}),
        json!({"id":"dst","kind":"parameter","index":1,"spelling":"B"}),
        json!({"id":"convert","kind":"function","definition":"read","parameters":["type:u32"],
               "result":"letter","spelling":"convert"}),
    ]);
    unit["definitions"].as_array_mut().unwrap().push(json!({
        "id":"read", "kind":"function","name":"read","scope":"library","standard":true,
        "operation":"example:reinterpret","stable_identity":"standard.read",
        "callable":{"parameters":["src"],"result":"dst","generics":2}
    }));
    let body = &mut unit["functions"][1];
    body["refs"] = json!([
        {"node":"sum","dispatch":"static","status":"resolved","instance_arguments":["type:u32","letter"],
         "target":{"kind":"definition","id":"read"}},
        {"node":"x","status":"resolved","target":{"kind":"definition","id":"read"}}
    ]);
    body["nodes"][0]["type"] = json!("letter");
    body["nodes"][1] = json!({"id":"sum","type":"letter","kind":"call","original_kind":"call",
        "children":["x","y"],"provenance":{"origin":"source"}});
    body["nodes"][2] = json!({"id":"x","type":"convert","children":[],"kind":"identifier",
        "original_kind":"name","provenance":{"origin":"source"}});
    body["nodes"][3]["value"]["value"] = json!("12");
    doc
}

fn check(json: Value) -> Option<Representation> {
    let doc: Document = serde_json::from_value(json).unwrap();
    let mut result = None;
    with_facts(&doc, "top", |facts| {
        assert!(representations(facts).is_empty(), "unregistered producer");
        result = transfer(facts, &contract(), facts.body.reference("sum").unwrap());
    });
    result
}

#[test]
fn only_the_selected_intervals_are_valid() {
    let original = document();
    for n in 0..=255 {
        let mut doc = original.clone();
        doc["unit"]["functions"][1]["nodes"][3]["value"]["value"] = json!(n.to_string());
        let fact = check(doc).unwrap();
        assert_eq!(fact.argument, "y");
        assert_eq!(fact.word, Some(n.to_string()));
        let expected = match n {
            10..=12 | 18..=19 => Validity::Valid,
            _ => Validity::Invalid,
        };
        assert_eq!(fact.status, expected);
    }
}

#[test]
fn unsupported_words_are_never_classified_as_invalid() {
    for value in ["-1", "256", "12.0", "", "18446744073709551616"] {
        let mut doc = document();
        doc["unit"]["functions"][1]["nodes"][3]["value"]["value"] = json!(value);
        let fact = check(doc).unwrap();
        assert_eq!(fact.status, Validity::Unknown);
        assert_eq!(fact.word, None);
    }
}

#[test]
fn both_references_and_instantiated_types_are_required() {
    let original = document();
    assert_eq!(check(original.clone()).unwrap().status, Validity::Valid);
    for (key, value) in [
        ("refs/0/status", json!("dependent")),
        ("refs/0/dispatch", Value::Null),
        ("refs/0/instance_arguments", json!(["letter", "type:u32"])),
        ("refs/1/target/id", json!("impostor")),
        ("refs/1/target/kind", json!("symbol")),
        ("nodes/1/type", json!("type:u32")),
        ("nodes/1/children", json!(["y", "x"])),
        ("nodes/2/type", json!("letter")),
        ("nodes/3/type", json!("letter")),
    ] {
        let mut doc = original.clone();
        *doc.pointer_mut(&format!("/unit/functions/1/{key}"))
            .unwrap() = value;
        assert_eq!(check(doc), None, "{key}");
    }
}

#[test]
fn conflicting_callee_metadata_blocks_classification() {
    for (key, value) in [
        ("instance_arguments", json!(["letter", "type:u32"])),
        ("dispatch", json!("static")),
        ("calls_back", json!({"value":true,"reason":"callback"})),
    ] {
        let mut doc = document();
        doc["unit"]["functions"][1]["refs"][1][key] = value;
        assert_eq!(check(doc), None, "{key}");
    }
}

#[test]
fn mismatched_width_or_library_identity_leaves_no_fact() {
    let original = document();
    for (key, value) in [
        ("bits", json!(16)),
        ("signed", json!(true)),
        ("key", json!("other:number")),
    ] {
        let mut doc = original.clone();
        doc["unit"]["types"][1][key] = value;
        assert_eq!(check(doc), None, "{key}");
    }
    for (key, value) in [
        ("standard", json!(false)),
        ("scope", json!("unit")),
        ("stable_identity", json!("other.read")),
        ("operation", json!("example:other")),
    ] {
        let mut doc = original.clone();
        doc["unit"]["definitions"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap()[key] = value;
        assert_eq!(check(doc), None, "{key}");
    }
}

#[test]
fn the_declared_arity_and_both_type_arguments_are_required() {
    for arguments in [
        json!([]),
        json!(["type:u32"]),
        json!(["type:u32", "letter", "letter"]),
    ] {
        let mut doc = document();
        doc["unit"]["functions"][1]["refs"][0]["instance_arguments"] = arguments;
        assert_eq!(check(doc), None);
    }
    for parameters in [Value::Null, json!([]), json!(["src", "src"])] {
        let mut doc = document();
        let definitions = doc["unit"]["definitions"].as_array_mut().unwrap();
        let callable = &mut definitions.last_mut().unwrap()["callable"];
        if parameters.is_null() {
            *callable = Value::Null;
        } else {
            callable["parameters"] = parameters;
        }
        assert_eq!(check(doc), None);
    }
}

#[test]
fn a_known_destination_domain_of_another_width_does_not_define_a_transfer() {
    let parsed: Document = serde_json::from_value(document()).unwrap();
    with_facts(&parsed, "top", |facts| {
        let site = facts.body.reference("sum").unwrap();
        let mut rules = contract();
        let baseline = transfer(facts, &rules, site).unwrap();
        assert_eq!(baseline.status, Validity::Valid);
        rules.domains.get_mut("example:letter").unwrap().bits = 16;
        assert_eq!(transfer(facts, &rules, site), None);
    });
}

/// The example's profile, with the reinterpretation contract only when `declared`.
fn profile(declared: bool) -> String {
    let reinterpretation =
        CONTRACT.replace("[domains]", "[pure_expressions.reinterpretation.domains]");
    let table = if declared {
        format!("[pure_expressions.reinterpretation]{reinterpretation}")
    } else {
        String::new()
    };
    format!(
        r#"
schema = "rstyle.library-contracts/1"
namespace = "rust"
[pure_expressions]
producer = {{ name = "hand-authored example", versions = ["0.1.0"] }}
types = ["example:number", "example:letter"]
operators = []
casts = []
{table}"#
    )
}

#[test]
fn a_profile_without_the_reinterpretation_has_no_entry() {
    let parsed: Document = serde_json::from_value(document()).unwrap();
    let unit = parsed.unit.as_ref().unwrap();
    for (declared, entries) in [(true, 1), (false, 0)] {
        let contracts = Contracts::parse_all(&[&profile(declared)]).unwrap();
        let tables = Tables::with_contracts(unit, &contracts).unwrap();
        with_tables((unit, &tables), "top", |facts| {
            let profile = facts.tables.pure_expressions().unwrap();
            assert_eq!(profile.reinterpretation.is_some(), declared);
            let found = representations(facts);
            assert_eq!(found.len(), entries, "{declared}");
            if declared {
                assert_eq!(found["sum"].status, Validity::Valid);
                assert_eq!(found["sum"].word.as_deref(), Some("12"));
            }
        });
    }
}
