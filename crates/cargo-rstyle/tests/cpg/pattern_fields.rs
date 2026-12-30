//! Pattern children retain source order and never gain a synthetic field or gap.

use super::{Value, captured_and_emitted, function, json, one_crate, parsed};

const PATTERNS: &str = r#"
struct Record { a: u8, b: u8, c: u8 }
struct Triple(u8, u8, u8);
enum Choice { Item(u8, u8, u8) }

pub fn named() -> u8 {
    let Record { b: high, a: low, .. } = Record { a: 1, b: 2, c: 3 };
    high - low
}
pub fn shorthand() -> u8 {
    let Record { b, a, c: _ } = Record { a: 1, b: 2, c: 3 };
    b - a
}
pub fn numbered() -> u8 {
    let Triple { 2: high, 0: low, .. } = Triple(1, 2, 3);
    high - low
}
pub fn leading() -> u8 { let (.., last) = (1, 2, 3); last }
pub fn middle() -> u8 { let Triple(_, .., last) = Triple(1, 2, 3); last }
pub fn trailing() -> u8 { let Choice::Item(first, ..) = Choice::Item(1, 2, 3); first }
pub fn zero_width() -> u8 { let (_, .., last) = (1, 2); last }
pub fn pair() -> u8 { let (_, last) = (1, 2); last }
pub fn full() -> u8 { let Triple(_, _, last) = Triple(1, 2, 3); last }
pub fn array() -> u8 { let [first, .., last] = [1, 2, 3]; first + last }
"#;

fn check_pattern(body: &Value, kind: &str, count: usize, expected: Value) {
    let pattern = body["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["kind"] == kind)
        .unwrap();
    assert_eq!(pattern["children"].as_array().unwrap().len(), count);
    assert!(pattern.get("members").is_none());
    assert!(pattern.get("member_index").is_none());
    let rows = &body["extensions"]["rust:node-observations"];
    let id = pattern["id"].as_str().unwrap();
    assert_eq!(
        rows[id].get("pattern_fields"),
        (!expected.is_null()).then_some(&expected),
        "{}",
        body["name"]
    );
}

#[test]
fn destructuring_preserves_field_names_and_explicit_rest_positions() {
    let dir = one_crate(PATTERNS);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        for (name, members, rest) in [
            ("named", &["b", "a"][..], true),
            ("shorthand", &["b", "a", "c"][..], false),
            ("numbered", &["2", "0"][..], true),
        ] {
            check_pattern(
                function(&documents, name),
                "pattern_constructor",
                members.len(),
                json!({"members": members, "rest": rest}),
            );
        }
        for (name, kind, count, index) in [
            ("leading", "pattern_tuple", 1, 0),
            ("middle", "pattern_constructor", 2, 1),
            ("trailing", "pattern_constructor", 1, 1),
            ("zero_width", "pattern_tuple", 2, 1),
        ] {
            check_pattern(
                function(&documents, name),
                kind,
                count,
                json!({"rest_index": index}),
            );
        }
        for (name, kind, count) in [
            ("pair", "pattern_tuple", 2),
            ("full", "pattern_constructor", 3),
            ("array", "pattern_sequence", 3),
        ] {
            check_pattern(function(&documents, name), kind, count, Value::Null);
        }
    }
}
