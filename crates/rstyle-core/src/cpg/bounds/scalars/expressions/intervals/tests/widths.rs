//! Every configured integer type, compared by magnitude up to its largest value.

use super::{Value, call, check, closed, json, window, with};

const TYPES: [(&str, u32, bool); 8] = [
    ("sample:byte", 8, false),
    ("sample:unsigned-16", 16, false),
    ("sample:unsigned-32", 32, false),
    ("sample:unsigned-64", 64, false),
    ("sample:signed-8", 8, true),
    ("sample:signed-16", 16, true),
    ("sample:signed-32", 32, true),
    ("sample:signed-64", 64, true),
];

fn typed(doc: &Value, (key, bits, signed): (&str, u32, bool)) -> Value {
    let changes = [
        ("/unit/types/2/key", json!(key)),
        ("/unit/types/2/bits", json!(bits)),
        ("/unit/types/2/signed", json!(signed)),
    ];
    with(doc, &changes)
}

fn largest((_, bits, signed): (&str, u32, bool)) -> u128 {
    (1 << (bits - u32::from(signed))) - 1
}

#[test]
fn the_largest_value_of_each_type_is_compared_without_arithmetic() {
    for ty in TYPES {
        let max = largest(ty);
        for (doc, expected) in [
            (closed(max, max, max), true),
            (closed(max, max, max - 1), false),
            (closed(max, 0, max), false),
            (call("Through", &[("last", max)], max), true),
            (call("Head", &[("limit", max)], max), false),
            (call("Head", &[("limit", max)], max - 1), true),
            (call("Tail", &[("first", max)], max - 1), false),
            (call("Tail", &[("first", max)], max), true),
            (call("All", &[], max), true),
            (
                call("Window", &[("first", 0), ("limit", max)], max - 1),
                true,
            ),
            (
                call("Window", &[("first", max), ("limit", max)], max),
                false,
            ),
        ] {
            check(typed(&doc, ty), Some(expected));
        }
    }
}

#[test]
fn a_literal_beyond_its_type_has_no_result_wherever_it_stands() {
    for ty in TYPES {
        let over = largest(ty) + 1;
        for doc in [
            closed(over, 5, 5),
            closed(5, over, 5),
            closed(5, 5, over),
            call("All", &[], over),
        ] {
            check(typed(&doc, ty), None);
        }
    }
}

#[test]
fn digits_past_the_first_byte_take_part_in_the_comparison() {
    let range = |point| call("Window", &[("first", 300), ("limit", 70_000)], point);
    for ty in [
        ("sample:unsigned-32", 32, false),
        ("sample:signed-64", 64, true),
    ] {
        for (point, expected) in [
            (44, false),
            (299, false),
            (300, true),
            (4_464, true),
            (69_999, true),
            (70_000, false),
        ] {
            check(typed(&range(point), ty), Some(expected));
        }
    }
}

#[test]
fn the_type_and_the_profile_must_agree_on_width_and_sign() {
    for (key, bits, signed) in TYPES {
        let other = if bits == 64 { 32 } else { bits * 2 };
        check(typed(&window(4), (key, bits, signed)), Some(true));
        check(typed(&window(4), (key, other, signed)), None);
        check(typed(&window(4), (key, bits, !signed)), None);
    }
    check(typed(&window(4), ("sample:unknown", 16, false)), None);
}

/// The parser gives the digits and the sign separately. A signed point is not
/// a literal, so comparing its digits alone would be wrong.
#[test]
fn a_negated_literal_has_no_result() {
    let mut doc = typed(&window(4), ("sample:signed-16", 16, true));
    check(doc.clone(), Some(true));
    let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
    let mut digits = nodes[4].clone();
    digits["id"] = json!("digits");
    nodes[4]["kind"] = json!("operator");
    nodes[4]["operator"] = json!("neg");
    nodes[4]["children"] = json!(["digits"]);
    nodes[4].as_object_mut().unwrap().remove("value");
    nodes.push(digits);
    check(doc, None);
}
