use super::super::tests::{expression, profile};
use super::super::{ExactValue, result};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::SliceMetadata;
use serde_json::{Value, json};

fn types(count: u64) -> Value {
    json!([
        {"id":"size","kind":"integer","spelling":"size","key":"example:number",
         "bits":64,"signed":false,"pointer_sized":true},
        {"id":"small","kind":"integer","spelling":"small","key":"example:small","bits":8,"signed":false},
        {"id":"large","kind":"integer","spelling":"large","key":"example:large","bits":32,"signed":false},
        {"id":"array","kind":"sequence","spelling":"fixed","element":"small","fixed":true,"length":count},
        {"id":"ref","kind":"reference","spelling":"view","mode":"shared","target":"array"},
        {"id":"address","kind":"pointer","spelling":"pointer","mode":"raw","target":"array"},
        {"id":"left","kind":"sequence","spelling":"sequence","key":"example:slice","element":"small"},
        {"id":"right","length":null,"fixed":null,"kind":"sequence","spelling":"sequence","key":"example:slice","element":"large"},
        {"id":"input","kind":"pointer","spelling":"pointer","mode":"raw","target":"left"},
        {"id":"output","kind":"pointer","spelling":"pointer","mode":"raw","target":"right"}
    ])
}

fn nodes() -> Value {
    let source = json!({"origin":"source"});
    json!([
        {"id":"top.block","kind":"block","original_kind":"block","children":["length"],"type":"size",
         "provenance":source},
        {"id":"length","kind":"call","original_kind":"method","children":["outer"],"type":"size",
         "provenance":source},
        {"id":"outer","kind":"cast","original_kind":"convert","children":["inner"],"type":"output",
         "provenance":source},
        {"id":"inner","adjustments":null,"kind":"cast","original_kind":"convert","children":["borrow"],"type":"input",
         "provenance":source},
        {"id":"borrow","kind":"reference","original_kind":"share","children":["fixed"],"type":"ref",
         "provenance":source,"adjustments":[
            {"kind":"auto_deref","target":"array"},
            {"kind":"auto_ref","mode":"raw","target":"address"},
            {"kind":"unsize","target":"input"}
         ]},
        {"id":"fixed","kind":"array","original_kind":"repeat","children":["init"],"type":"array",
         "provenance":source},
        {"id":"init","kind":"literal","original_kind":"integer","children":[],"type":"small",
         "provenance":source,"value":{"kind":"integer","value":"1"}}
    ])
}

fn read(count: u64) -> Value {
    let mut doc = expression("add", 0, 0);
    let unit = &mut doc["unit"];
    unit["types"] = types(count);
    unit["definitions"] = json!([{
        "id":"length","name":"length","stable_identity":"length","kind":"method",
        "standard":true,"scope":"library","operation":"example:pointer.length"
    }]);
    let body = &mut unit["functions"][1];
    body["nodes"] = nodes();
    body["refs"] = json!([{
        "node":"length","dispatch":"method","status":"resolved",
        "target":{"kind":"definition","id":"length"},"instance_arguments":["large"],
        "signature":{"parameters":["output"],"result":"size"},
        "calls_back":{"value":false,"reason":"example"}
    }]);
    doc
}

fn check(doc: Value, enabled: bool, expected: Option<u64>) {
    let doc: Document = serde_json::from_value(doc).unwrap();
    let mut contract = profile();
    contract
        .types
        .extend(["example:small".to_owned(), "example:large".to_owned()]);
    contract.slice_metadata = enabled.then(|| SliceMetadata {
        length: "example:pointer.length".into(),
        count_type: "example:number".into(),
        slice_type: "example:slice".into(),
        cast: "convert".into(),
        borrow: "share".into(),
        repeat: "repeat".into(),
    });
    with_facts(&doc, "top", |facts| {
        let want = expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
        assert_eq!(result(facts, &contract), want);
    });
}

#[test]
fn changing_element_width_preserves_the_count_without_rescaling_it() {
    for count in [0, 4, 7] {
        check(read(count), true, Some(count));
    }
    check(read(7), false, None);
}

#[test]
fn the_count_must_fit_the_producer_target_width() {
    let mut doc = read(7);
    doc["unit"]["target"]["pointer_width"] = json!(32);
    doc["unit"]["types"][0]["bits"] = json!(32);
    check(doc.clone(), true, Some(7));
    doc["unit"]["types"][3]["length"] = json!(1u64 << 32);
    check(doc, true, None);
}

fn reject(changes: &[(&str, Value)]) {
    for (path, value) in changes {
        let mut doc = read(7);
        *doc["unit"].pointer_mut(path).unwrap() = value.clone();
        check(doc, true, None);
    }
}

#[test]
fn method_spelling_without_identity_and_signature_is_insufficient() {
    reject(&[
        ("/definitions/0/operation", Value::Null),
        ("/definitions/0/operation", json!("example:slice.length")),
        ("/definitions/0/standard", json!(false)),
        ("/functions/1/refs/0/calls_back/value", json!(true)),
        ("/functions/1/refs/0/signature/parameters/0", json!("input")),
        ("/functions/1/refs/0/signature/result", json!("large")),
        ("/functions/1/refs/0/instance_arguments", Value::Null),
        ("/functions/1/refs/0/instance_arguments", json!(["small"])),
        ("/types/0/pointer_sized", Value::Null),
        ("/types/0/signed", json!(true)),
        ("/types/0/bits", json!(32)),
    ]);
}

#[test]
fn every_adjustment_must_preserve_the_source_and_destination_identities() {
    reject(&[
        ("/functions/1/nodes/4/adjustments", Value::Null),
        (
            "/functions/1/nodes/4/adjustments/0/kind",
            json!("overloaded_deref"),
        ),
        ("/functions/1/nodes/4/adjustments/0/target", json!("left")),
        ("/functions/1/nodes/4/adjustments/1/mode", json!("shared")),
        ("/functions/1/nodes/4/adjustments/1/target", json!("input")),
        ("/functions/1/nodes/4/adjustments/2/target", json!("output")),
        ("/functions/1/nodes/4/adjustments/2/kind", json!("other")),
        ("/functions/1/nodes/2/original_kind", json!("other")),
        (
            "/functions/1/nodes/3/adjustments",
            json!([{"kind":"other"}]),
        ),
        ("/types/4/target", json!("left")),
        ("/types/5/target", json!("left")),
        ("/types/8/mode", json!("owned")),
        ("/types/9/target", json!("small")),
    ]);
}

#[test]
fn the_original_sequence_and_initializer_must_be_known() {
    reject(&[
        ("/types/3/length", Value::Null),
        ("/types/3/fixed", json!(false)),
        ("/types/3/element", json!("large")),
        ("/types/6/key", Value::Null),
        ("/types/7/key", json!("example:unknown")),
        ("/types/7/length", json!(2)),
        ("/types/7/fixed", json!(true)),
        ("/functions/1/nodes/5/original_kind", json!("list")),
        ("/functions/1/nodes/6/type", json!("large")),
        ("/functions/1/nodes/6/kind", json!("call")),
        ("/functions/1/nodes/6/value/value", json!("bad")),
    ]);
}

#[test]
fn raw_borrow_adjustments_and_each_conversion_are_exactly_unary() {
    check(read(7), true, Some(7));
    let mut doc = read(7);
    let adjustments = &mut doc["unit"]["functions"][1]["nodes"][4]["adjustments"];
    let chain = adjustments.as_array_mut().unwrap();
    let unsize = chain.pop().unwrap();
    let shortened = json!(chain);
    chain.extend([unsize.clone(), unsize]);
    check(doc, true, None);
    reject(&[
        ("/functions/1/nodes/4/adjustments", shortened),
        ("/functions/1/nodes/2/children", json!([])),
        ("/functions/1/nodes/4/children", json!([])),
        ("/functions/1/nodes/5/children", json!([])),
    ]);
}
