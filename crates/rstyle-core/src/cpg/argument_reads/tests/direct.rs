//! The direct query needs a complete frame, even for an otherwise matching first read.

use super::{Document, Outcome, Value, inspect, json, outcomes, sample};

fn matched() -> Value {
    let data = sample();
    assert_eq!(
        outcomes(data.clone()),
        Some(vec![Outcome::Matched, Outcome::Matched])
    );
    data
}

#[test]
fn a_literal_cannot_supply_a_negated_value_after_conversion() {
    let mut data = matched();
    let magnitude = &mut data["unit"]["functions"][1]["nodes"][2];
    magnitude["adjustments"] = json!([{"kind":"other","target":"unsigned"}]);
    assert_eq!(outcomes(data), None);

    let mut data = matched();
    data["unit"]["functions"][1]["nodes"][2]["type"] = json!("unsigned");
    assert_eq!(outcomes(data), None);
}

#[test]
fn fixed_arguments_must_match_the_declared_prefix() {
    let mut data = matched();
    data["unit"]["functions"][1]["nodes"][1]["type"] = json!("unsigned");
    assert_eq!(outcomes(data), None);

    let mut data = matched();
    data["unit"]["functions"][0]["symbols"][0]["mutable"] = json!(true);
    assert_eq!(outcomes(data), None);
}

#[test]
fn caller_signature_and_operand_must_be_direct_source_evidence() {
    let mut data = matched();
    let sig = &mut data["unit"]["functions"][1]["signature"];
    sig["provenance"] = json!({"origin":"desugaring","construct":"sample:wrapper"});
    assert_eq!(outcomes(data), None);

    let mut data = matched();
    let span = &mut data["unit"]["functions"][1]["nodes"][4]["span"];
    span["end"] = span["start"].clone();
    assert_eq!(outcomes(data), None);
}

#[test]
fn a_complete_frame_requires_one_normal_exit() {
    let mut data = matched();
    data["unit"]["functions"][1]["cfg"]["exits"] = json!([]);
    assert_eq!(outcomes(data), None);

    let mut data = matched();
    data["unit"]["functions"][1]["cfg"]["exits"][0]["kind"] = json!("exceptional");
    assert_eq!(outcomes(data), None);
}

#[test]
fn an_empty_block_cannot_borrow_requests_from_another_body() {
    let mut doc: Document = serde_json::from_value(matched()).unwrap();
    let caller = &mut doc.unit.as_mut().unwrap().functions.as_mut().unwrap()[1];
    // Keep the nested blocks and their exits, with no invocation between them.
    caller.nodes.drain(..6);
    caller.nodes[0].children.clear();
    caller.refs.clear();
    caller.cfg.edges.drain(1..7);
    caller.cfg.edges[0].target = caller.nodes[0].id.clone();
    assert!(inspect(&doc).is_none());
}

#[test]
fn both_requests_need_a_place_and_a_discarded_initializer() {
    let mut data = matched();
    let places = &mut data["unit"]["functions"][0]["places"];
    places.as_array_mut().unwrap().pop();
    assert_eq!(outcomes(data), None);

    let mut data = matched();
    let discard = &mut data["unit"]["functions"][0]["nodes"][9];
    discard["children"].as_array_mut().unwrap().pop();
    assert_eq!(outcomes(data), None);
}

#[test]
fn an_unresolved_or_unborrowed_second_receiver_invalidates_the_frame() {
    let mut data = matched();
    let method = &mut data["unit"]["functions"][0]["refs"][3];
    method["signature"]["parameters"] = json!([null]);
    assert_eq!(outcomes(data), None);

    let mut data = matched();
    data["unit"]["functions"][0]["nodes"][6]["adjustments"] = json!([]);
    assert_eq!(outcomes(data), None);
}
