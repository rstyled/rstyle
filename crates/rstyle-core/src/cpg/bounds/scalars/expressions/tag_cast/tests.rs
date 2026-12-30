use super::super::tests::{expression, profile};
use super::super::{ExactValue, PureExpressions, observations, result};
use super::{Integer, convert, decode};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::SumConstructors;
use serde_json::{Value, json};

fn contracts() -> PureExpressions {
    let mut roles = profile();
    roles.casts.insert("tag_to_integer".to_owned());
    roles.types.insert("example:repr".to_owned());
    PureExpressions {
        constructors: Some(SumConstructors {
            identity: "example:links".into(),
            nominal: "owner".into(),
            variant: "built".into(),
            single_payload: Default::default(),
        }),
        node_observations: Some(observations::roles()),
        ..roles
    }
}

fn definitions() -> Value {
    let entry = |id: &str, kind: &str, links: Value| {
        json!({"id":id,"name":"same","stable_identity":id,"compilation":"unit","scope":"unit",
               "kind":kind,"extensions":{"example:links":links}})
    };
    json!([
        entry("choice", "type", json!({})),
        entry("first", "variant", json!({"owner":"choice"})),
        entry("second", "variant", json!({"owner":"choice"})),
        entry(
            "make.first",
            "other",
            json!({"owner":"choice","built":"first"})
        ),
        entry(
            "make.second",
            "other",
            json!({"owner":"choice","built":"second"})
        )
    ])
}

fn variant(id: &str, value: Option<i64>) -> Value {
    let mut row = json!({"definition":id,"name":id,"shape":"unit","fields":[]});
    if let Some(n) = value {
        row["discriminant"] = json!(n);
    }
    row
}

fn document(member: &str, text: &str, repr: Integer, target: Integer) -> Value {
    let mut doc = expression("add", 0, 0);
    let constructor = format!("make.{member}");
    let unit = &mut doc["unit"];
    unit["definitions"] = definitions();
    let legacy = text.parse::<i64>().ok();
    unit["types"] = json!([
        {"id":"sum","kind":"sum","definition":"choice","spelling":"choice","variants":[
            variant("first", if member == "first" { legacy } else { Some(257) }),
            variant("second", if member == "second" { legacy } else { Some(0) })
        ]},
        {"id":"repr","kind":"integer","key":"example:repr","spelling":"tag",
         "bits":repr.bits,"signed":repr.signed},
        {"id":"target","kind":"integer","key":"example:number","spelling":"integer",
         "bits":target.bits,"signed":target.signed}
    ]);
    let body = &mut unit["functions"][1];
    let source = json!({"origin":"source"});
    body["nodes"] = json!([
        {"id":"top.block","type":"target","kind":"block","original_kind":"block",
         "children":["cast"],"provenance":source},
        {"id":"cast","type":"target","kind":"cast","original_kind":"conversion",
         "children":["value"],"provenance":source},
        {"id":"value","adjustments":null,"type":"sum","kind":"identifier","original_kind":"path",
         "children":[],"provenance":source}
    ]);
    body["refs"] = json!([{"node":"value","status":"resolved",
                          "target":{"kind":"constructor","id":constructor}}]);
    body["extensions"] = json!({"example:node-data":{"cast":{"tag":{
        "variant":member,"constructor":constructor,"type":"repr","bits":repr.bits,
        "signed":repr.signed,"value":text
    }}}});
    doc
}

fn check(doc: Value, roles: &PureExpressions, expected: Option<&str>) {
    let doc: Document = serde_json::from_value(doc).unwrap();
    with_facts(&doc, "top", |facts| {
        let want = expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_owned())));
        assert_eq!(result(facts, roles), want);
    });
}

fn signed(bits: u8) -> Integer {
    Integer { bits, signed: true }
}

#[test]
fn explicit_and_implicit_tags_are_converted_after_resolving_the_constructor() {
    for (member, value, want) in [("first", "257", "1"), ("second", "258", "2")] {
        let doc = document(member, value, signed(64), Integer::unsigned(8));
        check(doc, &contracts(), Some(want));
    }
}

#[test]
fn preserve_signed_and_unsigned_values_through_the_final_conversion() {
    let byte = Integer::unsigned(8);
    let huge = Integer::unsigned(128);
    let max = u128::MAX.to_string();
    let min = i128::MIN.to_string();
    for (value, repr, target, expected) in [
        ("-1", signed(8), signed(32), "-1"),
        ("-1", signed(8), byte, "255"),
        ("-1", signed(8), huge, max.as_str()),
        ("255", byte, signed(8), "-1"),
        (max.as_str(), huge, huge, max.as_str()),
        (max.as_str(), huge, byte, "255"),
        (max.as_str(), huge, signed(128), "-1"),
        (min.as_str(), signed(128), signed(128), min.as_str()),
    ] {
        let doc = document("first", value, repr, target);
        check(doc, &contracts(), Some(expected));
    }
}

#[test]
fn a_pointer_sized_tag_uses_the_target_width() {
    let mut doc = document("first", "-2", signed(32), Integer::unsigned(8));
    doc["unit"]["types"][1]["pointer_sized"] = json!(true);
    check(doc.clone(), &contracts(), None);
    doc["unit"]["target"]["pointer_width"] = json!(32);
    check(doc, &contracts(), Some("254"));
}

fn base() -> Value {
    document("first", "257", signed(64), Integer::unsigned(8))
}

fn reject(changes: &[(&str, Value)]) {
    for (path, bad) in changes {
        let mut doc = base();
        *doc["unit"].pointer_mut(path).unwrap() = bad.clone();
        check(doc, &contracts(), None);
    }
}

#[test]
fn every_producer_role_and_each_declaration_link_must_be_present() {
    let mut roles = contracts();
    roles.casts.remove("tag_to_integer");
    check(base(), &roles, None);
    let mut roles = contracts();
    roles.casts.remove("integer_to_integer");
    check(base(), &roles, None);
    let mut roles = contracts();
    roles.node_observations = None;
    check(base(), &roles, None);
    reject(&[
        ("/functions/1/refs/0/status", json!("unresolved")),
        ("/functions/1/refs/0/target/id", json!("make.second")),
        ("/functions/1/refs/0/target/kind", json!("variant")),
        (
            "/definitions/3/extensions/example:links/built",
            json!("second"),
        ),
        (
            "/definitions/1/extensions/example:links/owner",
            json!("other"),
        ),
        ("/definitions/3/compilation", json!("different")),
        ("/types/0/kind", json!("record")),
        ("/types/0/variants/0/discriminant", Value::Null),
        ("/types/0/variants/0/discriminant", json!(1)),
        ("/types/0/variants/1/definition", json!("first")),
        ("/types/0/variants/0/shape", json!("tuple")),
        (
            "/functions/1/nodes/2/adjustments",
            json!([{"kind":"other"}]),
        ),
        ("/functions/1/extensions", Value::Null),
    ]);
}

#[test]
fn reject_stale_or_inconsistent_cast_metadata() {
    for (key, value) in [
        ("value", json!("258")),
        ("value", json!(257)),
        ("type", json!("missing")),
        ("bits", json!(32)),
        ("signed", json!(false)),
        ("constructor", json!("make.second")),
        ("variant", json!("second")),
        ("extra", json!(42)),
    ] {
        let mut doc = base();
        doc["unit"]["functions"][1]["extensions"]["example:node-data"]["cast"]["tag"][key] = value;
        check(doc, &contracts(), None);
    }
    reject(&[
        ("/types/1/key", json!("example:other")),
        ("/types/1/signed", json!(false)),
        ("/types/1/bits", json!(32)),
        ("/types/2/bits", json!(7)),
    ]);
}

#[test]
fn reject_overflow_noncanonical_text_and_lossy_legacy_values() {
    let byte = Integer::unsigned(8);
    for text in ["-0", "+1", "01", " 1", "1 ", "1.0", "-1", "256"] {
        assert_eq!(decode(text, byte, text.parse().ok()), None);
    }
    assert_eq!(decode("255", signed(8), Some(255)), None);
    assert_eq!(decode("-129", signed(8), Some(-129)), None);
    assert_eq!(decode("255", byte, None), None);
    let wide = Integer::unsigned(128);
    assert_eq!(decode(&u128::MAX.to_string(), wide, Some(-1)), None);
    assert_eq!(decode(&format!("{}0", u128::MAX), wide, None), None);
    assert_eq!(
        convert(u128::MAX, Integer::unsigned(64)),
        u64::MAX.to_string()
    );
}

fn plus_one(mut doc: Value) -> Value {
    let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
    nodes[0]["children"] = json!(["sum"]);
    nodes.push(
        json!({"id":"sum","type":"target","kind":"operator","original_kind":"op",
        "operator":"add","children":["cast","one"],"provenance":{"origin":"source"}}),
    );
    nodes.push(
        json!({"id":"one","type":"target","kind":"literal","original_kind":"integer",
        "children":[],"provenance":{"origin":"source"},"value":{"kind":"integer","value":"1"}}),
    );
    doc
}

#[test]
fn a_nested_tag_is_narrowed_before_arithmetic() {
    check(plus_one(base()), &contracts(), Some("2"));
    let negative = document("first", "-2", signed(64), signed(8));
    check(plus_one(negative), &contracts(), Some("-1"));
}

#[test]
fn nested_tags_require_the_same_identity_and_a_representable_operand() {
    let mut wrong = base();
    wrong["unit"]["functions"][1]["refs"][0]["target"]["id"] = json!("make.second");
    check(plus_one(wrong), &contracts(), None);
    let mut roles = contracts();
    roles.casts.remove("tag_to_integer");
    check(plus_one(base()), &roles, None);
    let wide = Integer::unsigned(128);
    let doc = document("first", &u128::MAX.to_string(), wide, wide);
    check(plus_one(doc), &contracts(), None);
}

#[test]
fn signed_wide_tags_are_sign_extended_before_adding_the_next_operand() {
    let max = u128::MAX.to_string();
    let mut doc = plus_one(document("first", &max, Integer::unsigned(128), signed(128)));
    // A direct expression root has no wrapping block around the arithmetic.
    let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
    let mut sum = nodes.remove(3);
    sum["id"] = json!("top.block");
    nodes[0] = sum;
    check(doc, &contracts(), Some("0"));
}

#[test]
fn pointer_sized_tag_and_destination_widths_must_match_the_target() {
    let mut native = document("first", "257", signed(64), Integer::unsigned(64));
    native["unit"]["types"][1]["pointer_sized"] = json!(true);
    native["unit"]["types"][2]["pointer_sized"] = json!(true);
    check(native.clone(), &contracts(), Some("257"));

    let mut narrow_tag = native.clone();
    narrow_tag["unit"]["types"][1]["bits"] = json!(32);
    let table = &mut narrow_tag["unit"]["functions"][1]["extensions"]["example:node-data"];
    table["cast"]["tag"]["bits"] = json!(32);
    check(narrow_tag.clone(), &contracts(), None);
    narrow_tag["unit"]["types"][1]["pointer_sized"] = json!(false);
    check(narrow_tag, &contracts(), Some("257"));

    native["unit"]["types"][2]["bits"] = json!(32);
    check(native.clone(), &contracts(), None);
    native["unit"]["types"][2]["pointer_sized"] = json!(false);
    check(native, &contracts(), Some("257"));
}
