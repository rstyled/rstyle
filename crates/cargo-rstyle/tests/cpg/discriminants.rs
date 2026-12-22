//! Compare declared variant tags against direct-use observations at both
//! public capture boundaries, including values outside the legacy field.

use super::{Value, captured_and_emitted, function, one_crate, parsed};

const CASES: &str = r#"
enum DefaultTag { First = 257, Second }
#[repr(i8)] enum Signed { Negative = -2, Next }
#[repr(u8)] enum Positive { Max = 255 }
#[repr(u64)] enum Wide { LargestFitting = i64::MAX as u64, Next }
#[repr(i128)] enum Minimum { Low = i128::MIN }
#[repr(u128)] enum Maximum { High = u128::MAX }
pub const fn first() -> u8 { DefaultTag::First as u8 }
pub const fn second() -> u8 { DefaultTag::Second as u8 }
pub const fn negative() -> i32 { Signed::Next as i32 }
pub const fn positive() -> i8 { Positive::Max as i8 }
pub const fn next() -> u64 { Wide::Next as u64 }
pub const fn minimum() -> i128 { Minimum::Low as i128 }
pub const fn maximum() -> u128 { Maximum::High as u128 }
pub const fn local() -> u8 { let x = DefaultTag::First; x as u8 }
pub const fn imported() -> i8 { core::cmp::Ordering::Less as i8 }
pub const fn scalar() -> u8 { 257u16 as u8 }
const _: () = {
    assert!(first() == 1 && second() == 2);
    assert!(negative() == -1 && positive() == -1);
    assert!(next() == 1u64 << 63 && minimum() == i128::MIN && maximum() == u128::MAX);
};
"#;

fn record<'a>(unit: &'a Value, table: &str, id: &Value) -> &'a Value {
    unit[table]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| &row["id"] == id)
        .unwrap()
}

fn examine(documents: &[Value], name: &str, key: &str, value: &str) {
    let body = function(documents, name);
    let unit = &documents
        .iter()
        .find(|doc| {
            doc["unit"]["functions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["id"] == body["id"])
        })
        .unwrap()["unit"];
    let nodes = body["nodes"].as_array().unwrap();
    let cast = nodes.iter().find(|node| node["kind"] == "cast").unwrap();
    let input = record(body, "nodes", &cast["children"][0]);
    let observed = &body["extensions"]["rust:node-observations"];
    let tag = &observed[cast["id"].as_str().unwrap()]["discriminant"];
    assert_eq!(tag["value"], value, "{name}");
    let ty = record(unit, "types", &tag["type"]);
    assert_eq!(ty["key"], key);
    assert_eq!(ty["bits"], tag["bits"]);
    assert_eq!(ty["signed"], tag["signed"]);
    let path = body["refs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["node"] == input["id"])
        .unwrap();
    assert_eq!(path["target"]["id"], tag["constructor"]);
    let ctor = record(unit, "definitions", &tag["constructor"]);
    let identity = &ctor["extensions"]["rust:compiler-identity"];
    assert_eq!(identity["variant_definition"], tag["variant"]);
    let sum = record(unit, "types", &input["type"]);
    let variant = sum["variants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["definition"] == tag["variant"])
        .unwrap();
    match value.parse::<i64>() {
        Ok(n) => assert_eq!(variant["discriminant"], n),
        Err(_) => assert!(variant.get("discriminant").is_none()),
    }
}

#[test]
fn only_direct_local_unit_constructors_produce_typed_tags() {
    let dir = one_crate(CASES);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        examine(&documents, "first", "rust:isize", "257");
        examine(&documents, "second", "rust:isize", "258");
        examine(&documents, "negative", "rust:i8", "-1");
        examine(&documents, "positive", "rust:u8", "255");
        examine(&documents, "next", "rust:u64", "9223372036854775808");
        examine(&documents, "minimum", "rust:i128", &i128::MIN.to_string());
        examine(&documents, "maximum", "rust:u128", &u128::MAX.to_string());
        for other in ["local", "scalar", "imported"] {
            let body = function(&documents, other);
            assert!(body["extensions"]["rust:node-observations"].is_null());
        }
    }
}
