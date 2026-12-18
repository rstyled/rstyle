//! Native control: run testdata/go-metadata.go with Go 1.27.2.
//! Capture module example.org/metadata (Go 1.27) with rstyle-go cpg
//! --source . --out <capture>, then compress its unit with zstd.
mod go_support;

use go_support::{Returns, capture, integer, returns};
use rstyle_core::cpg::bounds::ExactValue;
use serde_json::{Value, json};
use std::sync::LazyLock;

static CAPTURE: LazyLock<Value> = LazyLock::new(|| {
    capture(
        include_bytes!("testdata/go-metadata.cpg.json.zst"),
        include_str!("testdata/go-metadata.go"),
    )
});
static RESULTS: LazyLock<Returns> = LazyLock::new(|| returns(CAPTURE.clone()));

#[test]
fn offsets_follow_the_allocation_and_element_width() {
    for (name, expected) in [
        ("address", 8),
        ("floatAddress", 5),
        ("distance", 4),
        ("addressArray", 1),
        ("offsetSlice", 8),
        ("byValue", 39),
        ("literal", 6),
    ] {
        assert_eq!(RESULTS[name], integer(expected), "{name}");
    }
    assert_eq!(RESULTS["addition"], Some(ExactValue::Boolean(true)));
    for name in ["unrelated", "otherBuffer"] {
        assert_eq!(RESULTS[name], None, "{name}");
    }
}

#[test]
fn nil_storage_short_circuit_and_discarded_receives_preserve_go_semantics() {
    for name in ["empty", "nilValues", "sliceNil", "channelNil"] {
        assert_eq!(RESULTS[name], integer(0), "{name}");
    }
    for name in ["nilRaw", "liveRaw", "nilFunc", "nilAssign", "guaranteed"] {
        assert_eq!(RESULTS[name], Some(ExactValue::Boolean(true)), "{name}");
    }
    assert_eq!(RESULTS["untouched"], Some(ExactValue::Boolean(false)));
    assert_eq!(RESULTS["repeated"], integer(6));
}

#[test]
fn type_identity_and_string_bytes_include_tags_and_invalid_utf8() {
    for name in ["same", "distinct", "tags", "raw"] {
        assert_eq!(RESULTS[name], Some(ExactValue::Boolean(true)), "{name}");
    }
    assert_eq!(RESULTS["fieldName"], Some(ExactValue::Bytes(b"x".to_vec())));
    for name in ["plain", "missing"] {
        assert_eq!(RESULTS[name], Some(ExactValue::Bytes(vec![])), "{name}");
    }
    assert_eq!(RESULTS["badIndex"], None);
    assert_eq!(RESULTS["keyString"], integer(255128));
}

#[test]
fn invalid_layouts_withdraw_the_field_offset_without_changing_slices() {
    for (field, bad) in [("align", json!(3)), ("offsets", json!([0, 9]))] {
        let mut doc = CAPTURE.clone();
        let layouts = doc["unit"]["extensions"]["go:address-layouts"]
            .as_object_mut()
            .unwrap();
        let layout = layouts
            .values_mut()
            .find(|v| v["offsets"] == json!([0, 4]))
            .unwrap();
        layout[field] = bad;
        let values = returns(doc);
        assert_eq!(values["distance"], None);
        assert_eq!(values["addition"], None);
        assert_eq!(values["offsetSlice"], integer(8));
    }
}

#[test]
fn malformed_string_or_tag_bytes_cannot_give_an_exact_value() {
    for bytes in ["0", "zz", "é"] {
        let mut doc = CAPTURE.clone();
        let extensions = &mut doc["unit"]["extensions"];
        let constants = extensions["go:exact-constants"].as_object_mut().unwrap();
        let text = constants
            .values_mut()
            .find(|v| v["bytes"] == "ff80")
            .unwrap();
        text["bytes"] = json!(bytes);
        for fields in extensions["go:field-tags"]
            .as_object_mut()
            .unwrap()
            .values_mut()
        {
            if fields.get("0").is_some() {
                fields["0"] = json!(bytes);
            }
        }
        let values = returns(doc);
        assert_eq!(values["keyString"], None);
        assert_eq!(values["fieldName"], None);
        assert_eq!(values["plain"], Some(ExactValue::Bytes(vec![])));
    }
    let mut doc = CAPTURE.clone();
    let constants = doc["unit"]["extensions"]["go:exact-constants"]
        .as_object_mut()
        .unwrap();
    let text = constants
        .values_mut()
        .find(|v| v["bytes"] == "ff80")
        .unwrap();
    text["kind"] = json!("integer");
    assert_eq!(returns(doc)["keyString"], None);
}
