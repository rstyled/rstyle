use super::super::representations::{Representation, Validity, representations};
use super::super::{Evaluator, ExactValue, Scalar, result};
use super::{Byte, Fragment, Kind, mask, scalar};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::Integer;
use crate::runtime_bounds::contracts::PureExpressions;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const INIT: &str = include_str!("../../../../testdata/byte-states-init-rust.cpg.json");
const UNINIT: &str = include_str!("../../../../testdata/byte-states-uninit-rust.cpg.json");
const OUTSIDE: &str = include_str!("../../../../testdata/byte-states-outside-rust.cpg.json");
const PROVENANCE: &str = include_str!("../../../../testdata/byte-states-provenance-rust.cpg.json");

type Edit = fn(&mut PureExpressions);

struct Outcome {
    entries: BTreeMap<String, Representation>,
    root: Option<ExactValue>,
}

fn graph(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn observe(doc: &Value, function: &str) -> Outcome {
    let doc: Document = serde_json::from_value(doc.clone()).unwrap();
    let mut outcome = None;
    with_facts(&doc, function, |facts| {
        let profile = facts.tables.pure_expressions().unwrap();
        outcome = Some(Outcome {
            entries: representations(facts),
            root: result(facts, profile).map(|(_, value)| value),
        });
    });
    outcome.unwrap()
}

/// The single entry with byte states, under a profile changed by `edit`.
fn edited(doc: &Value, function: &str, edit: Edit) -> Option<Representation> {
    let doc: Document = serde_json::from_value(doc.clone()).unwrap();
    let mut found = None;
    with_facts(&doc, function, |facts| {
        let mut profile = facts.tables.pure_expressions().unwrap().clone();
        edit(&mut profile);
        let reader = Evaluator {
            facts,
            profile: &profile,
            locals: Default::default(),
            parameters: Default::default(),
        };
        let mut reads = facts.body.function.refs.iter().filter_map(|r| {
            let call = facts.body.node(&r.node).ok()?;
            reader.byte_representation(call)
        });
        found = reads.next();
        assert!(reads.next().is_none(), "{function} has one read");
    });
    found
}

fn summary(bytes: &[Byte]) -> String {
    let byte = |b: &Byte| match b {
        Byte::Init {
            value: Some(v),
            provenance: None,
        } => v.to_string(),
        Byte::Init {
            value: None,
            provenance: Some(f),
        } => format!("p{}", f.index),
        Byte::Uninit => "u".into(),
        Byte::Unknown => "?".into(),
        Byte::Init { .. } => "invalid".into(),
    };
    bytes.iter().map(byte).collect::<Vec<_>>().join(" ")
}

/// The function's one byte-state entry as (status, word, bytes).
fn single(outcome: &Outcome) -> (Validity, Option<&str>, String) {
    let [(_, entry)] = outcome.entries.iter().collect::<Vec<_>>()[..] else {
        panic!("one entry expected, found {:?}", outcome.entries.keys());
    };
    let bytes = summary(entry.bytes.as_deref().expect("byte states"));
    (entry.status, entry.word.as_deref(), bytes)
}

fn integer(n: i64) -> Option<ExactValue> {
    Some(ExactValue::Integer(n.to_string()))
}

#[test]
fn initialized_bytes_decode_in_target_order_and_publish_the_root() {
    let doc = graph(INIT);
    for (function, word, bytes, root) in [
        ("pair", 513_u64, "1 2", integer(513)),
        ("reversed", 258, "2 1", integer(258)),
        ("signed", 65534, "254 255", integer(-2)),
        ("word", 0x1234_5678, "120 86 52 18", integer(0x1234_5678)),
        (
            "wide",
            0x0100_0000_0000_0001,
            "1 0 0 0 0 0 0 1",
            integer(0x0100_0000_0000_0001),
        ),
        ("repeated", 0x0101_0101, "1 1 1 1", integer(0x0101_0101)),
        ("flag", 1, "1", Some(ExactValue::Boolean(true))),
        ("kept", 7, "7", integer(7)),
        ("zero", 0, "0 0 0 0", integer(0)),
        ("wrapped", 257, "1 1", integer(257)),
        ("local", 3, "3 0", integer(3)),
        ("local_new", 9, "9", integer(9)),
        ("number", 1, "1 0 0 0 0 0 0 0", integer(1)),
    ] {
        let outcome = observe(&doc, function);
        let word = word.to_string();
        let expected = (Validity::Valid, Some(word.as_str()), bytes.to_owned());
        assert_eq!(single(&outcome), expected, "{function}");
        assert_eq!(outcome.root, root, "{function}");
    }
}

#[test]
fn uninitialized_and_invalid_bytes_are_invalid_and_unknown_ones_unknown() {
    let doc = graph(UNINIT);
    for (function, status, word, bytes) in [
        ("hole", Validity::Invalid, None, "u"),
        ("half", Validity::Invalid, None, "1 u"),
        ("bad_flag", Validity::Invalid, Some("2"), "2"),
        ("local_hole", Validity::Invalid, None, "u"),
        ("kept_hole", Validity::Invalid, None, "u"),
        ("opaque", Validity::Unknown, None, "?"),
        ("opaque_pair", Validity::Unknown, None, "? 0"),
    ] {
        let outcome = observe(&doc, function);
        assert_eq!(single(&outcome), (status, word, bytes.into()), "{function}");
        assert_eq!(outcome.root, None, "{function}");
    }
}

#[test]
fn address_bytes_are_initialized_fragments_of_the_named_storage_without_a_number() {
    let doc = graph(PROVENANCE);
    let fragments = "p0 p1 p2 p3 p4 p5 p6 p7";
    let local = doc["unit"]["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "local_address")
        .unwrap()["symbols"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for (function, base) in [
        ("address", "def:witness::X"),
        ("local_address", local.as_str()),
    ] {
        let outcome = observe(&doc, function);
        assert_eq!(
            single(&outcome),
            (Validity::Unknown, None, fragments.into())
        );
        assert_eq!(outcome.root, None, "{function}");
        let entry = outcome.entries.values().next().unwrap();
        for (i, byte) in entry.bytes.as_ref().unwrap().iter().enumerate() {
            let fragment = Fragment {
                base: base.into(),
                index: i.try_into().unwrap(),
            };
            let expected = Byte::Init {
                value: None,
                provenance: Some(fragment),
            };
            assert_eq!(byte, &expected);
        }
    }
    let outcome = observe(&doc, "number");
    assert_eq!(single(&outcome).1, Some("1"));
    assert_eq!(outcome.root, integer(1));
}

#[test]
fn other_layouts_have_no_entry_and_a_word_source_keeps_its_classification() {
    let doc = graph(OUTSIDE);
    for function in ["padded", "overlay", "tuple", "changed", "real"] {
        let outcome = observe(&doc, function);
        assert!(outcome.entries.is_empty(), "{function}");
        assert_eq!(outcome.root, None, "{function}");
    }
    let outcome = observe(&doc, "scalar");
    let [(_, entry)] = outcome.entries.iter().collect::<Vec<_>>()[..] else {
        panic!("the word entry");
    };
    assert_eq!(entry.status, Validity::Valid);
    assert_eq!(entry.word.as_deref(), Some("1"));
    assert_eq!(entry.bytes, None);
    let text = serde_json::to_value(entry).unwrap();
    assert!(text.get("bytes").is_none(), "{text}");
    assert_eq!(outcome.root, None);
}

fn with_layout(text: &str, layout: Option<&str>) -> Value {
    let mut doc = graph(text);
    let target = doc["unit"]["target"].as_object_mut().unwrap();
    match layout {
        Some(layout) => target.insert("data_layout".into(), json!(layout)),
        None => target.remove("data_layout"),
    };
    doc
}

#[test]
fn only_one_stated_byte_order_decodes_a_multi_byte_word() {
    let big = with_layout(INIT, Some("E-m:e-i64:64"));
    let outcome = observe(&big, "pair");
    assert_eq!(single(&outcome).1, Some("258"));
    assert_eq!(outcome.root, integer(258));
    let outcome = observe(&big, "zero");
    assert_eq!(
        single(&outcome),
        (Validity::Valid, Some("0"), "0 0 0 0".into())
    );
    for layout in [None, Some("m:e-i64:64"), Some("e-E"), Some("e-m:e-e")] {
        let doc = with_layout(INIT, layout);
        let outcome = observe(&doc, "pair");
        assert_eq!(single(&outcome), (Validity::Unknown, None, "1 2".into()));
        assert_eq!(outcome.root, None, "{layout:?}");
        // An exact multi-byte value has no bytes without an order.
        let outcome = observe(&doc, "zero");
        assert_eq!(single(&outcome).0, Validity::Valid, "zeroed needs no order");
        let outcome = observe(&doc, "flag");
        assert_eq!(single(&outcome).1, Some("1"));
        assert_eq!(outcome.root, Some(ExactValue::Boolean(true)));
    }
    let doc = with_layout(UNINIT, None);
    assert_eq!(single(&observe(&doc, "half")).0, Validity::Invalid);
}

#[test]
fn pointer_sized_reads_need_the_target_width() {
    let mut doc = graph(INIT);
    doc["unit"]["target"]["pointer_width"] = json!(32);
    assert!(observe(&doc, "wide").entries.is_empty());
    assert!(observe(&doc, "number").entries.is_empty());
    assert_eq!(single(&observe(&doc, "word")).1, Some("305419896"));
    let mut doc = graph(PROVENANCE);
    doc["unit"]["target"]["pointer_width"] = json!(32);
    assert!(observe(&doc, "address").entries.is_empty());
}

/// Replace one field of every matching type, definition, symbol or access.
fn replace(doc: &mut Value, table: &str, select: (&str, &str), field: (&str, Value)) {
    let rows = if table == "types" || table == "definitions" {
        doc["unit"][table].as_array_mut().unwrap()
    } else {
        let functions = doc["unit"]["functions"].as_array_mut().unwrap();
        let function = functions.iter_mut().find(|f| f["name"] == select.0);
        function.unwrap()[table].as_array_mut().unwrap()
    };
    let (key, exact) = match table {
        "accesses" => ("mode", true),
        "symbols" => ("id", false),
        _ => ("id", true),
    };
    let mut changed = 0;
    for row in rows.iter_mut().filter(|row| {
        let v = row[key].as_str().unwrap_or_default();
        if exact {
            v == select.1
        } else {
            v.contains(select.1)
        }
    }) {
        row[field.0] = field.1.clone();
        changed += 1;
    }
    assert!(changed > 0, "{table} {select:?}");
}

const WRAPPED: &str = "type:std::mem::MaybeUninit<u8>";

const ASSUME: &str = "def:core::mem::maybe_uninit::{impl#3}::assume_init";
const NEW: &str = "def:core::mem::maybe_uninit::{impl#3}::new";
const ZEROED: &str = "def:core::mem::maybe_uninit::{impl#3}::zeroed";

#[test]
fn wrapper_facts_must_be_standard_and_instantiated() {
    let base = graph(INIT);
    for (function, table, select, field) in [
        ("kept", "types", ("", WRAPPED), ("arguments", json!([]))),
        ("kept", "types", ("", WRAPPED), ("key", json!("rust:other"))),
        (
            "kept",
            "definitions",
            ("", "def:core::mem::maybe_uninit::MaybeUninit"),
            ("standard", json!(false)),
        ),
        (
            "kept",
            "definitions",
            ("", ASSUME),
            ("standard", json!(false)),
        ),
        (
            "kept",
            "definitions",
            ("", NEW),
            ("operation", json!("rust:maybe_uninit.from")),
        ),
        (
            "zero",
            "definitions",
            ("", ZEROED),
            ("scope", json!("unit")),
        ),
        ("local", "symbols", ("local", "s"), ("mutable", json!(true))),
        (
            "local_new",
            "accesses",
            ("local_new", "read"),
            ("mode", json!("read_write")),
        ),
        (
            "local",
            "accesses",
            ("local", "read"),
            ("mode", json!("write")),
        ),
    ] {
        let mut doc = base.clone();
        replace(&mut doc, table, select, field.clone());
        let outcome = observe(&doc, function);
        assert!(outcome.entries.is_empty(), "{function} {field:?}");
        assert_eq!(outcome.root, None, "{function} {field:?}");
    }
}

#[test]
fn call_shapes_must_name_the_contracted_operation() {
    let base = graph(INIT);
    let refs = |doc: &mut Value, function: &str| -> Vec<Value> {
        let functions = doc["unit"]["functions"].as_array_mut().unwrap();
        let f = functions
            .iter_mut()
            .find(|f| f["name"] == function)
            .unwrap();
        f["refs"].as_array().unwrap().clone()
    };
    for (function, at, field, value) in [
        (
            "kept",
            0,
            "target",
            json!({"kind":"definition","id":"def:core::intrinsics::transmute"}),
        ),
        ("kept", 1, "instance_arguments", json!(["type:u32"])),
        ("kept", 1, "dispatch", json!("dynamic")),
        ("kept", 2, "instance_arguments", json!([])),
        (
            "pair",
            1,
            "instance_arguments",
            json!(["type:u16", "type:[u8; 2]"]),
        ),
        ("local", 1, "target", json!({"kind":"symbol","id":"other"})),
    ] {
        let mut doc = base.clone();
        let mut rows = refs(&mut doc, function);
        rows[at][field] = value.clone();
        let functions = doc["unit"]["functions"].as_array_mut().unwrap();
        let f = functions
            .iter_mut()
            .find(|f| f["name"] == function)
            .unwrap();
        f["refs"] = json!(rows);
        let outcome = observe(&doc, function);
        assert!(outcome.entries.is_empty(), "{function} {field} {value}");
        assert_eq!(outcome.root, None, "{function} {field}");
    }
}

#[test]
fn every_role_is_an_explicit_contract() {
    let init = graph(INIT);
    let off: [(&str, Edit); 4] = [
        ("repeated", |p| p.byte_states = None),
        ("repeated", |p| {
            p.projections.remove("array_repeat");
        }),
        ("pair", |p| p.reinterpretation = None),
        ("kept", |p| {
            p.byte_states.as_mut().unwrap().assume_init = "rust:maybe_uninit.read".into();
        }),
    ];
    for (function, edit) in off {
        assert_eq!(edited(&init, function, edit), None, "{function}");
    }
    let keep: Edit = |_| {};
    assert_eq!(
        edited(&init, "repeated", keep).unwrap().status,
        Validity::Valid
    );
    let doc = graph(PROVENANCE);
    let exclusive: Edit = |p| p.byte_states.as_mut().unwrap().reference_mode = "exclusive".into();
    assert_eq!(edited(&doc, "address", exclusive), None);
    let swapped: Edit = |p| {
        let states = p.byte_states.as_mut().unwrap();
        std::mem::swap(&mut states.uninit, &mut states.zeroed);
    };
    let fact = edited(&graph(UNINIT), "hole", swapped).unwrap();
    assert_eq!(fact.status, Validity::Valid);
    assert_eq!(fact.word.as_deref(), Some("0"));
}

#[test]
fn words_and_values_keep_their_width_and_sign() {
    assert_eq!(mask(1), Some(0xff));
    assert_eq!(mask(8), Some(u64::MAX));
    assert_eq!(mask(0), None);
    assert_eq!(mask(9), None);
    let signed = Kind::Int(Integer {
        bits: 16,
        signed: true,
    });
    assert_eq!(scalar(signed, 0xfffe), Some(Scalar::Int(-2)));
    assert_eq!(scalar(signed, 0x7fff), Some(Scalar::Int(0x7fff)));
    assert_eq!(scalar(Kind::Bool, 1), Some(Scalar::Bool(true)));
    assert_eq!(scalar(Kind::Real(32), 1), None);
}

#[test]
fn byte_states_serialize_with_an_explicit_state() {
    let bytes = [
        Byte::known(7),
        Byte::Uninit,
        Byte::Unknown,
        Byte::Init {
            value: None,
            provenance: Some(Fragment {
                base: "def:X".into(),
                index: 3,
            }),
        },
    ];
    let expected = json!([
        {"state":"init","value":7}, {"state":"uninit"}, {"state":"unknown"},
        {"state":"init","provenance":{"base":"def:X","index":3}}
    ]);
    assert_eq!(serde_json::to_value(&bytes).unwrap(), expected);
    let back: Vec<Byte> = serde_json::from_value(expected).unwrap();
    assert_eq!(back, bytes);
}

const GUARDED: &str = include_str!("../../../../testdata/byte-states-guarded-rust.cpg.json");

#[test]
fn empty_repeats_never_expand_or_certify_an_ordinary_operand() {
    let doc: Document = serde_json::from_str(GUARDED).unwrap();
    for name in ["huge", "zero"] {
        with_facts(&doc, name, |facts| {
            let profile = facts.tables.pure_expressions().unwrap();
            let reader = Evaluator {
                facts,
                profile,
                locals: Default::default(),
                parameters: Default::default(),
            };
            let arrays: Vec<_> = facts
                .body
                .function
                .nodes
                .iter()
                .filter(|n| n.kind == super::super::NodeKind::Array)
                .collect();
            assert!(!arrays.is_empty());
            for array in arrays {
                assert_eq!(reader.bytes(array, 32), None);
            }
        });
    }
}

#[test]
fn no_word_survives_an_unchecked_typed_transfer() {
    let doc = graph(GUARDED);
    for name in [
        "invalid",
        "valid_but_nested",
        "fragment",
        "assumed_array",
        "escaped",
        "moved",
    ] {
        let outcome = observe(&doc, name);
        assert!(outcome.entries.is_empty(), "{name}");
        assert_eq!(outcome.root, None, "{name}");
    }
}

#[test]
fn a_wrapper_identity_and_unescaped_copy_preserve_their_source() {
    let doc = graph(GUARDED);
    for (name, word) in [("through_wrapper", 13), ("copied", 7)] {
        let outcome = observe(&doc, name);
        assert_eq!(outcome.root, integer(word), "{name}");
        assert_eq!(single(&outcome).0, Validity::Valid);
    }
}

mod shapes;
