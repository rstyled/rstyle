//! A second language whose function pointers have other signatures, another
//! pointer mode and a relation that is neither reflexive nor symmetric.

use super::{Compatibility, FREE, Value, compare_with, fixture, json, keyed, profile, registered};

const TAKES: &str = "sample:takes-two";
const EMPTY: &str = "sample:takes-none";

fn other() -> String {
    profile().replace("raw = \"raw\"", "raw = \"owned\"")
        + r#"
[pure_expressions.argument_reads.pointers.functions."sample:takes-two"]
parameters = [
    { kind = "reference", mode = "exclusive", target = { kind = "unit" } },
    { kind = "pointer", mode = "owned", target = { kind = "reference", mode = "shared", target = { kind = "unit" } } },
]
result = { kind = "pointer", mode = "owned", target = { kind = "unit" } }
readable_as = ["sample:takes-none"]
erased_in_bodies = false

[pure_expressions.argument_reads.pointers.functions."sample:takes-none"]
parameters = []
result = { kind = "unit" }
readable_as = []
erased_in_bodies = true
"#
}

fn owned(id: &str, target: &str) -> Value {
    json!({"id":id, "kind":"pointer", "mode":"owned", "target":target, "spelling":"address"})
}

/// The first language's graph with this language's pointers and functions.
fn graph(left: &str, right: &str) -> Value {
    let mut data = fixture(left, right);
    let types = data["unit"]["types"].as_array_mut().unwrap();
    for (at, key) in [(7, left), (8, right)] {
        types[at]["mode"] = json!("owned");
        if key == TAKES {
            types[at + 2]["parameters"] = json!(["exclusive", "address-of-input"]);
            types[at + 2]["result"] = json!("address-of-unit");
        } else {
            types[at + 2]["parameters"] = json!([]);
        }
    }
    types.extend([
        json!({
            "id":"exclusive", "kind":"reference", "target":"unit", "mode":"exclusive",
            "spelling":"exclusive"
        }),
        owned("address-of-input", "input"),
        owned("address-of-unit", "unit"),
    ]);
    data
}

fn answer(left: &str, right: &str) -> Compatibility {
    compare_with(graph(left, right), &other())
        .unwrap()
        .compatibility
}

#[test]
fn the_profile_decides_which_keys_agree_and_in_which_direction() {
    assert_eq!(answer(TAKES, EMPTY), Compatibility::Compatible);
    assert_eq!(answer(EMPTY, TAKES), Compatibility::Incompatible);
    assert_eq!(answer(TAKES, TAKES), Compatibility::Incompatible);
    assert_eq!(answer(EMPTY, EMPTY), Compatibility::Incompatible);
}

#[test]
fn neither_language_reads_the_pointers_of_the_other() {
    assert_eq!(compare_with(graph(TAKES, EMPTY), &registered()), None);
    assert_eq!(compare_with(fixture(FREE, FREE), &other()), None);
    // The keys alone do not decide: the other signature under a registered key.
    let renamed = other().replace(TAKES, FREE);
    assert_eq!(compare_with(fixture(FREE, EMPTY), &renamed), None);
}

#[test]
fn every_part_of_a_registered_signature_is_compared() {
    for (at, field, change) in [
        (7, "mode", json!("raw")),
        (8, "mode", json!("raw")),
        (9, "parameters", json!(["exclusive"])),
        (9, "parameters", json!(["address-of-input", "exclusive"])),
        (
            9,
            "parameters",
            json!(["exclusive", "address-of-input", "unit"]),
        ),
        (9, "parameters", json!(["exclusive", "address-of-unit"])),
        (9, "parameters", json!(["exclusive", "absent"])),
        (9, "parameters", Value::Null),
        (9, "result", json!("unit")),
        (9, "result", Value::Null),
        (10, "parameters", json!(["unit"])),
        (10, "result", json!("address-of-unit")),
        (11, "mode", json!("exclusive")),
        (11, "target", Value::Null),
        (12, "items", json!([])),
        (12, "mode", json!("shared")),
        (12, "key", json!("sample:exclusive")),
        (13, "mode", json!("raw")),
        (13, "target", json!("exclusive")),
        (14, "definition", json!("reader")),
        (14, "target", json!("signed")),
    ] {
        let mut data = graph(TAKES, EMPTY);
        data["unit"]["types"][at][field] = change;
        assert_eq!(compare_with(data, &other()), None, "{at}.{field}");
    }
}

/// The parameter's type has its own record in the signature.
fn redeclared(left: &str, right: &str) -> Value {
    let mut data = graph(left, right);
    let mut declared = keyed("declared", "first", left);
    declared["mode"] = json!("owned");
    let unit = &mut data["unit"];
    unit["types"].as_array_mut().unwrap().push(declared);
    unit["definitions"][2]["callable"]["parameters"] = json!(["declared"]);
    unit["functions"][1]["signature"]["parameters"][0]["type"] = json!("declared");
    data
}

#[test]
fn only_a_profile_may_let_a_declared_type_differ_from_its_use() {
    let kept = compare_with(redeclared(EMPTY, TAKES), &other()).unwrap();
    assert_eq!(kept.compatibility, Compatibility::Incompatible);
    assert_eq!(kept.actual, "left");
    assert_eq!(compare_with(redeclared(TAKES, EMPTY), &other()), None);
}
