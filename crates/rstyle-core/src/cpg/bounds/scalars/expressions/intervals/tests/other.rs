//! A second producer. Its parameter numbers, argument orders, owners, end order
//! and width all differ from the sample's, and from Rust's, at once.

use super::super::super::super::test_support::with_tables;
use super::super::super::tests::expression;
use crate::cpg::bounds::{ExactValue, exact_values};
use crate::cpg::model::Document;
use crate::cpg::tree::Tables;
use crate::runtime_bounds::Arithmetic;
use crate::runtime_bounds::contracts::Contracts;
use serde_json::{Value, json};

const OTHER: &str = include_str!("other.toml");

fn definitions() -> Value {
    let library = |id: &str, kind: &str, extra: Value| {
        let mut row = json!({"id":id,"kind":kind,"name":id,"stable_identity":format!("kit::{id}"),
            "scope":"library","standard":true,"compilation":"kit"});
        row.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        row
    };
    let holds = json!({"owner":"checks","operation":"other:Band.holds","callable":{
        "generics":3,"parameters":["loan-asked"],"result":"truth","receiver":"loan-open",
        "owner_type":"open","modifiers":["steady","total"]}});
    let between = json!({"owner":"makers","operation":"other:Band.between","callable":{
        "generics":2,"parameters":["made","made"],"result":"fresh","owner_type":"fresh",
        "modifiers":["steady","total"]}});
    json!([
        library("Band", "type", json!({})),
        library("checks", "module", json!({})),
        library("makers", "type", json!({})),
        library("holds", "method", holds),
        library("between", "function", between),
    ])
}

fn types() -> Value {
    let parameter =
        |id: &str, index: u32| json!({"id":id,"kind":"parameter","spelling":id,"index":index});
    let band = |id: &str, element: &str, modifiers: Value| {
        json!({"id":id,"kind":"record","spelling":"Band","definition":"Band","key":"other:Band",
            "arguments":[element],"modifiers":modifiers})
    };
    let loan = |id: &str, target: &str| json!({"id":id,"kind":"reference","mode":"shared","spelling":"loan","target":target});
    json!([
        {"id":"long","kind":"integer","spelling":"long","key":"other:long","bits":32,"signed":true},
        {"id":"truth","kind":"bool","spelling":"truth","key":"other:truth"},
        parameter("held", 4),
        parameter("asked", 2),
        parameter("made", 6),
        band("band", "long", json!(["frozen"])),
        band("open", "held", json!(["open"])),
        band("fresh", "made", json!([])),
        loan("loan-band", "band"),
        loan("loan-long", "long"),
        loan("loan-asked", "asked"),
        loan("loan-open", "open"),
        {"id":"maker","kind":"function","spelling":"between","definition":"between",
            "parameters":["long","long"],"result":"band"},
    ])
}

fn nodes([high, low, point]: [u32; 3]) -> Value {
    let node = |id: &str, kind: &str, ty: &str, children: &[&str]| {
        json!({"id":id,"kind":kind,"children":children,"type":ty,"original_kind":kind,
            "provenance":{"origin":"source"}})
    };
    let number = |id: &str, n: u32| {
        let mut literal = node(id, "literal", "long", &[]);
        literal["value"] = json!({"kind":"integer","value":n.to_string()});
        literal
    };
    let borrow = |target: &str| json!({"kind":"auto_ref","target":target,"mode":"shared"});
    let mut made = node("made", "call", "band", &["maker", "high", "low"]);
    made["adjustments"] = json!([borrow("loan-band")]);
    let mut loan = node("loan", "reference", "loan-long", &["point"]);
    loan["adjustments"] = json!([{"kind":"auto_deref","target":"long"}, borrow("loan-long")]);
    json!([
        node("top.block", "block", "truth", &["asked"]),
        node("asked", "call", "truth", &["made", "loan"]),
        made,
        node("maker", "identifier", "maker", &[]),
        number("high", high),
        number("low", low),
        loan,
        number("point", point),
    ])
}

fn references() -> Value {
    let quiet = json!({"value":false,"reason":"integer comparison"});
    let target = |id: &str| json!({"kind":"definition","id":id});
    json!([
        {"node":"asked","status":"resolved","dispatch":"method","calls_back":quiet,
            "target":target("holds"),"instance_arguments":["long","long","band"],
            "signature":{"parameters":["loan-band","loan-long"],"result":"truth"}},
        {"node":"maker","status":"resolved","target":target("between")},
        {"node":"made","status":"resolved","dispatch":"static","calls_back":quiet,
            "target":target("between"),"instance_arguments":["band","long"]},
    ])
}

/// `between(high, low)` asked whether it holds `point`.
fn held(high: u32, low: u32, point: u32) -> Value {
    let mut doc = expression("add", 0, 0);
    doc["producer"] = json!({"name":"different","version":"7","namespace":"other"});
    let unit = &mut doc["unit"];
    unit["language"] = json!({"name":"other","version":"3"});
    unit["definitions"] = definitions();
    unit["types"] = types();
    let function = &mut unit["functions"][1];
    function["signature"]["result"] = json!("truth");
    function["nodes"] = nodes([high, low, point]);
    function["refs"] = references();
    doc
}

/// The answer of the query that `cpg values` reports.
fn answer(profile: &str, doc: &Value) -> Option<bool> {
    let parsed: Document = serde_json::from_value(doc.clone()).unwrap();
    let contracts = Contracts::parse_all(&[profile]).unwrap();
    let unit = parsed.unit.as_ref().unwrap();
    let tables = Tables::with_contracts(unit, &contracts).unwrap();
    let mut found = None;
    with_tables((unit, &tables), "top", |facts| {
        let known = exact_values(facts, Arithmetic::Wrapping);
        assert!(known.keys().all(|node| node == "top.block"), "{known:?}");
        found = known.get("top.block").map(|value| match value {
            ExactValue::Boolean(b) => *b,
            other => panic!("{other:?}"),
        });
    });
    found
}

fn replaced(profile: &str, (from, to): (&str, &str)) -> String {
    assert_eq!(profile.matches(from).count(), 1, "{from}");
    profile.replace(from, to)
}

#[test]
fn a_reversed_constructor_binds_each_argument_to_its_own_end() {
    for (point, expected) in [(300, false), (301, true), (70_000, true), (70_001, false)] {
        assert_eq!(answer(OTHER, &held(70_000, 300, point)), Some(expected));
    }
    for point in [299, 300, 301, 70_000] {
        assert_eq!(answer(OTHER, &held(300, 70_000, point)), Some(false));
        assert_eq!(answer(OTHER, &held(300, 300, point)), Some(false));
    }
    let largest = i32::MAX as u32;
    assert_eq!(
        answer(OTHER, &held(largest, largest - 1, largest)),
        Some(true)
    );
    assert_eq!(answer(OTHER, &held(largest + 1, 0, 5)), None);
}

/// A profile's words and their replacement, then the same fact's places under
/// the graph's unit with their replacements as JSON.
type Fact = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

/// Each fact as this producer states it, with the value the sample producer has.
const FACTS: &[Fact] = &[
    (
        "parameters = [4]",
        "parameters = [0]",
        &[("types/2/index", "0")],
    ),
    ("point = 2", "point = 1", &[("types/3/index", "1")]),
    (
        "parameters = [6]",
        "parameters = [0]",
        &[("types/4/index", "0")],
    ),
    (
        r#"kind = "module""#,
        r#"kind = "other""#,
        &[("definitions/1/kind", r#""other""#)],
    ),
    (
        r#"kind = "type""#,
        r#"kind = "other""#,
        &[("definitions/2/kind", r#""other""#)],
    ),
    (
        r#"["element", "element", "record"]"#,
        r#"["element", "element"]"#,
        &[(
            "functions/1/refs/0/instance_arguments",
            r#"["long", "long"]"#,
        )],
    ),
    (
        r#"["record", "element"]"#,
        r#"["element"]"#,
        &[("functions/1/refs/2/instance_arguments", r#"["long"]"#)],
    ),
    (
        "generics = 3",
        "generics = 1",
        &[("definitions/3/callable/generics", "1")],
    ),
    (
        "generics = 2",
        "generics = 0",
        &[("definitions/4/callable/generics", "0")],
    ),
    (
        "bits = 32, signed = true",
        "bits = 8, signed = false",
        &[("types/0/bits", "8"), ("types/0/signed", "false")],
    ),
    (
        r#"["steady", "total"]"#,
        r#"["pure"]"#,
        &[
            ("definitions/3/callable/modifiers", r#"["pure"]"#),
            ("definitions/4/callable/modifiers", r#"["pure"]"#),
        ],
    ),
    (r#"["frozen"]"#, "[]", &[("types/5/modifiers", "[]")]),
    (
        r#"modifiers = ["open"]"#,
        "modifiers = []",
        &[("types/6/modifiers", "[]")],
    ),
];

fn restated(doc: &Value, places: &[(&str, &str)]) -> Value {
    let mut doc = doc.clone();
    for (place, value) in places {
        *doc.pointer_mut(&format!("/unit/{place}")).unwrap() = serde_json::from_str(value).unwrap();
    }
    doc
}

/// The profile and the graph agree or there is no answer, whichever of the two
/// describes the other producer.
fn crossed(profile: &str, doc: &Value) {
    let original = held(9, 4, 9);
    assert_eq!(answer(profile, &original), None);
    assert_eq!(answer(OTHER, doc), None);
    assert_eq!(answer(profile, doc), Some(true));
}

#[test]
fn each_fact_must_agree_between_the_profile_and_the_graph() {
    let original = held(9, 4, 9);
    assert_eq!(answer(OTHER, &original), Some(true));
    for (from, to, places) in FACTS {
        crossed(&replaced(OTHER, (from, to)), &restated(&original, places));
    }
}

#[test]
fn all_facts_of_the_other_producer_must_agree_together() {
    let mut profile = OTHER.to_owned();
    let mut doc = held(9, 4, 9);
    for (from, to, places) in FACTS {
        profile = replaced(&profile, (from, to));
        doc = restated(&doc, places);
    }
    crossed(&profile, &doc);
}

/// No graph states which argument is which end, so the profile has to.
#[test]
fn the_order_and_inclusion_of_the_ends_are_the_profiles_promise() {
    let lower = (
        "argument = 1, inclusive = false",
        "argument = 0, inclusive = true",
    );
    let upper = (
        "upper = { argument = 0, inclusive = true",
        "upper = { argument = 1, inclusive = false",
    );
    let swapped = replaced(&replaced(OTHER, lower), upper);
    for (point, ours, theirs) in [(4, false, true), (9, true, false)] {
        assert_eq!(answer(OTHER, &held(9, 4, point)), Some(ours));
        assert_eq!(answer(&swapped, &held(4, 9, point)), Some(theirs));
        assert_eq!(answer(&swapped, &held(9, 4, point)), Some(false));
    }
}
