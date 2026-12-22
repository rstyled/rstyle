//! Opting in requires known primitive storage and an explicit declaration policy.

use super::fixture::{PROFILE, example, observe, observe_with};
use crate::runtime_bounds::contracts::Contracts;
use serde_json::json;

const TYPES: &str = r#"types = { "example:flag" = { kind = "bool" } }"#;

#[test]
fn a_local_policy_requires_bindings_and_at_least_one_known_primitive() {
    assert!(Contracts::parse_all(&[PROFILE]).is_ok());
    for invalid in [
        PROFILE.replace("local_bindings = true", "local_bindings = false"),
        PROFILE.replace(TYPES, "types = {}"),
        PROFILE.replace(TYPES, r#"types = { "foreign" = { kind = "bool" } }"#),
        PROFILE.replace("example:flag", ""),
    ] {
        assert!(Contracts::parse_all(&[&invalid]).is_err(), "{invalid}");
    }
}

#[test]
fn a_storage_width_must_be_concrete_and_supported() {
    let policy = |bits| {
        let integer = format!(r#"kind = "integer", bits = {bits}, signed = false"#);
        PROFILE.replace(r#"kind = "bool""#, &integer)
    };
    for width in [8, 16, 32, 64, 128] {
        assert!(Contracts::parse_all(&[&policy(width)]).is_ok());
    }
    for width in [0, 7, 24, 256] {
        assert!(Contracts::parse_all(&[&policy(width)]).is_err());
    }
    for invalid in [
        r#"kind = "bool", bits = 8"#,
        r#"kind = "integer", bits = 32"#,
        r#"kind = "integer", signed = true"#,
    ] {
        let text = PROFILE.replace(r#"kind = "bool""#, invalid);
        assert!(Contracts::parse_all(&[&text]).is_err(), "{invalid}");
    }
}

#[test]
fn both_the_boolean_key_and_boolean_shape_are_required() {
    for (key, value) in [("key", json!(null)), ("signed", json!(false))] {
        let facts = observe_with(example(true), PROFILE, |unit| {
            unit["types"][0][key] = value;
        });
        assert!(facts.local_initialization.is_empty(), "{key}");
    }
}

#[test]
fn local_coverage_overrides_can_withhold_the_query_without_changing_data_edges() {
    let baseline = observe(example(true), PROFILE);
    assert_eq!(baseline.local_initialization.len(), 1);
    for (group, key, status) in [
        ("layers", "ast", "approximated"),
        ("layers", "symbol", "approximated"),
        ("layers", "place", "unknown"),
        ("layers", "ref", "unsupported"),
        ("layers", "type", "unknown"),
        ("capabilities", "evaluation-order", "approximated"),
        ("capabilities", "mutability", "unsupported"),
        ("capabilities", "resolution", "unknown"),
        ("capabilities", "types", "not_applicable"),
    ] {
        let mut f = example(true);
        f["coverage"][group][key] = json!({"status":status,"description":"incomplete"});
        let facts = observe(f, PROFILE);
        assert_eq!(facts.data, baseline.data, "{key}");
        assert!(facts.local_initialization.is_empty(), "{key}");
    }
}
