//! The expected values come from running testdata/go-storage.go with Go 1.27.2.
//! To refresh, put that file in module example.org/storage (go 1.27), run
//! rstyle-go cpg --source . --out <capture>, then compress the unit with zstd.
mod go_support;

use go_support::{Returns, capture, integer, returns};
use rstyle_core::cpg::bounds::ExactValue;
use serde_json::{Value, json};
use std::sync::LazyLock;

static CAPTURE: LazyLock<Value> = LazyLock::new(|| {
    capture(
        include_bytes!("testdata/go-storage.cpg.json.zst"),
        include_str!("testdata/go-storage.go"),
    )
});
static RESULTS: LazyLock<Returns> = LazyLock::new(|| returns(CAPTURE.clone()));

#[test]
fn slice_writes_follow_the_backing_array_and_respect_window_boundaries() {
    for (name, n) in [
        ("overwriteArray", 46),
        ("heapArray", 37),
        ("arraySizes", 45),
        ("appendAndClear", 79),
        ("appendText", 9169),
        ("appendEmpty", 7),
        ("appendChild", 1),
        ("growthPrefix", 137),
        ("copyText", 2169),
        ("rankText", 23),
    ] {
        assert_eq!(RESULTS[name], integer(n), "{name}");
    }
    assert_eq!(RESULTS["nilData"], Some(ExactValue::Boolean(true)));
    assert_eq!(RESULTS["zeroFields"], Some(ExactValue::Boolean(true)));
}

#[test]
fn map_updates_reach_aliases_and_keys_keep_their_go_identity() {
    for (name, n) in [
        ("clearAlias", 10),
        ("nilDelete", 0),
        ("anyKeys", 783),
        ("groupedKey", 80),
        ("emptyInterfaceKey", 6),
    ] {
        assert_eq!(RESULTS[name], integer(n), "{name}");
    }
}

#[test]
fn only_deterministic_map_ranges_supply_a_key() {
    assert_eq!(RESULTS["emptyMap"], integer(9));
    assert_eq!(RESULTS["keyInt"], integer(7));
    assert_eq!(RESULTS["keyString"], integer(8));
    assert_eq!(RESULTS["keyFlag"], Some(ExactValue::Boolean(true)));
    assert_eq!(RESULTS["keyPointer"], Some(ExactValue::Boolean(true)));
    for name in ["multipleKeys", "mutatingRange", "arrayKeyRange"] {
        assert_eq!(RESULTS[name], None, "{name}");
    }
}

#[test]
fn uncertain_keys_and_unknown_or_invalid_storage_sizes_prevent_a_result() {
    for name in [
        "dynamicKey",
        "floatKey",
        "compositeFloatKey",
        "missingValue",
        "sameKey",
        "localKey",
        "growthLimit",
        "growthRange",
        "invalidRange",
        "invalidSize",
        "largeArray",
        "largeLiteral",
        "largeAppend",
    ] {
        assert_eq!(RESULTS[name], None, "{name}");
    }
}

fn nodes<'a>(unit: &'a mut Value, name: &str) -> &'a mut [Value] {
    let function = unit["functions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|f| f["name"] == name)
        .unwrap();
    function["nodes"].as_array_mut().unwrap()
}

fn append_id(unit: &mut Value, name: &str) -> String {
    let spread = unit["extensions"]["go:spread-arguments"].clone();
    let append = nodes(unit, name)
        .iter()
        .find(|node| spread.get(node["id"].as_str().unwrap()).is_some())
        .unwrap();
    append["id"].as_str().unwrap().to_owned()
}

#[test]
fn missing_and_conflicting_spread_evidence_prevent_an_append_guess() {
    let mut input = CAPTURE.clone();
    let unit = &mut input["unit"];
    let child = append_id(unit, "appendChild");
    let text = append_id(unit, "appendText");
    let spread = unit["extensions"]["go:spread-arguments"]
        .as_object_mut()
        .unwrap();
    // A Tree can be either a single Tree element or a spread of Tree elements.
    assert_eq!(spread.remove(&child), Some(json!([])));
    let args = spread[&text].as_array_mut().unwrap();
    assert_eq!(args.len(), 1);
    args.push(args[0].clone());

    let results = returns(input);
    assert_eq!(results["appendChild"], None);
    assert_eq!(results["appendText"], None);
    assert_eq!(results["appendEmpty"], integer(7));
}

#[test]
fn malformed_slice_and_key_metadata_only_withdraw_affected_results() {
    let mut input = CAPTURE.clone();
    let unit = &mut input["unit"];
    for (name, roles) in [
        ("appendAndClear", json!(["end"])),
        ("growthPrefix", json!(["low", "high"])),
    ] {
        let window = nodes(unit, name)
            .iter()
            .find(|n| n["original_kind"] == "SliceExpr")
            .unwrap();
        let id = window["id"].as_str().unwrap().to_owned();
        unit["extensions"]["go:slice-bounds"][id] = roles;
    }
    let pair = nodes(unit, "groupedKey")
        .iter_mut()
        .find(|n| n["original_kind"] == "KeyValueExpr")
        .unwrap();
    assert_eq!(pair["kind"], "tuple");
    pair["kind"] = json!("array");

    let results = returns(input);
    for name in ["appendAndClear", "growthPrefix", "groupedKey"] {
        assert_eq!(results[name], None, "{name}");
    }
    assert_eq!(results["anyKeys"], integer(783));
    assert_eq!(results["overwriteArray"], integer(46));
}
