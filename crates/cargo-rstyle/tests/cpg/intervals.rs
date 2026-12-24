//! Membership in Rust's ranges, from source through the driver to the value query.
use super::values::value_report;
use super::*;
use std::collections::BTreeMap;
use std::ops::RangeBounds;

/// Each expression as source text beside the value it has when this test runs it.
macro_rules! evaluated {
    ($($name:ident: $expression:expr;)*) => {
        [$((stringify!($name), stringify!($expression), $expression)),*]
    };
}

#[allow(clippy::reversed_empty_ranges, clippy::manual_range_contains)]
fn decided() -> Vec<(&'static str, &'static str, bool)> {
    evaluated! {
        half_open_first: (17u8..29u8).contains(&17u8);
        half_open_last: (17u8..29u8).contains(&29u8);
        half_open_empty: (300u16..300u16).contains(&300u16);
        half_open_reversed: (70_000u32..300u32).contains(&500u32);
        half_open_wide: (0u64..18_446_744_073_709_551_615u64).contains(&18_446_744_073_709_551_614u64);
        from_first: (300i16..).contains(&300i16);
        from_below: (300i16..).contains(&299i16);
        to_below: (..2_147_483_647i32).contains(&2_147_483_646i32);
        to_end: (..2_147_483_647i32).contains(&2_147_483_647i32);
        every: (..).contains(&9_223_372_036_854_775_807i64);
        closed_last: (1i8..=127i8).contains(&127i8);
        closed_below: (1i8..=127i8).contains(&0i8);
        closed_single: (70_000i32..=70_000i32).contains(&70_000i32);
        closed_reversed: (9i64..=3i64).contains(&5i64);
        to_closed_last: (..=65_535u16).contains(&65_535u16);
        to_closed_above: (..=256u32).contains(&257u32);
        inferred: (1..=3).contains(&2u8);
        called: std::ops::RangeInclusive::new(17u8, 29u8).contains(&29u8);
        within: !(0u8..3u8).contains(&7u8) || (0u16..3u16).contains(&2u16);
        twice: (1u8..3u8).contains(&2u8) && (5u8..7u8).contains(&2u8);
    }
    .to_vec()
}

const UNDECIDED: &str = r#"
use std::ops::RangeBounds;
pub fn negative_end() -> bool { (-3i8..4i8).contains(&1i8) }
pub fn negative_point() -> bool { (0i8..4i8).contains(&-1i8) }
pub fn pointer_sized() -> bool { (1usize..3usize).contains(&2usize) }
pub fn widest() -> bool { (1u128..3u128).contains(&2u128) }
pub fn letters() -> bool { ('a'..'c').contains(&'b') }
pub fn unknown_point(x: u8) -> bool { (1u8..3u8).contains(&x) }
pub fn unknown_end(x: u8) -> bool { (1u8..x).contains(&2u8) }
pub fn stored() -> bool { let range = 1u8..3u8; range.contains(&2u8) }
pub fn exhausted() -> bool { let mut range = 1u8..=1u8; range.next(); range.contains(&1u8) }
pub fn trait_method() -> bool { std::ops::RangeBounds::contains(&(1u8..3u8), &2u8) }
pub fn computed_point() -> bool { (0u8..3u8).contains(&(1u8 + 1u8)) }
pub fn cast_point() -> bool { (0u8..3u8).contains(&(2u16 as u8)) }
pub mod ops {
    pub struct Range { pub start: u8, pub end: u8 }
    impl Range { pub fn contains(&self, _: &u8) -> bool { false } }
}
pub fn lookalike() -> bool { ops::Range { start: 1, end: 3 }.contains(&2u8) }
"#;

/// What the value query knows of each function's result, by the function's name.
fn results(paths: &[String]) -> BTreeMap<String, Value> {
    let report: Value = serde_json::from_str(&value_report(paths, "json")).unwrap();
    let row = |row: &Value| {
        let name = row["name"].as_str().unwrap().to_owned();
        (name, row["known"].clone())
    };
    report["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(row)
        .collect()
}

#[test]
fn literal_ranges_answer_membership_as_running_the_expression_does() {
    let decided = decided();
    let mut source = UNDECIDED.to_owned();
    for (name, expression, _) in &decided {
        source.push_str(&format!("pub fn {name}() -> bool {{ {expression} }}\n"));
    }
    let dir = one_crate(&source);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for paths in [captured, emitted] {
        let results = results(&paths);
        for (name, expression, value) in &decided {
            let known: Vec<_> = results[*name].as_object().unwrap().values().collect();
            let expected = json!({"kind": "boolean", "value": value});
            assert_eq!(known, [&expected], "{expression}");
        }
        let undecided = UNDECIDED
            .lines()
            .filter_map(|line| line.strip_prefix("pub fn "));
        for (name, _) in undecided.map(|line| line.split_once('(').unwrap()) {
            assert_eq!(results[name], json!({}), "{name}");
        }
    }
}

/// The driver gives the public fields of a standard range, generic and concrete. The fields of
/// `RangeInclusive` are private and don't say whether an iteration exhausted it, so it has none.
#[test]
fn a_range_with_a_public_end_records_its_fields() {
    let dir =
        one_crate("pub fn both() -> bool { (..=3i16).contains(&2) && (1..=3i16).contains(&2) }");
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for paths in [captured, emitted] {
        let documents = parsed(&paths);
        let types = documents
            .iter()
            .flat_map(|document| document["unit"]["types"].as_array().unwrap());
        let mut fields = BTreeMap::new();
        for ty in types.filter(|ty| ty["kind"] == "record") {
            fields.insert(ty["id"].as_str().unwrap(), ty["fields"].clone());
        }
        let end = |ty: &str| json!([{"name": "end", "type": ty}]);
        assert_eq!(
            fields,
            BTreeMap::from([
                ("type:std::ops::RangeInclusive<Idx>#Idx=0", Value::Null),
                ("type:std::ops::RangeInclusive<i16>", Value::Null),
                (
                    "type:std::ops::RangeToInclusive<Idx>#Idx=0",
                    end("type:Idx#Idx=0")
                ),
                ("type:std::ops::RangeToInclusive<i16>", end("type:i16")),
            ])
        );
    }
}
