//! Calls and readers that ask more or less than one question about one operand.

use super::{BOUND, FREE, Value, compare, fixture, json, request};
use crate::cpg::argument_reads::tests::sample;

fn caller(data: &mut Value) -> &mut Value {
    &mut data["unit"]["functions"][1]
}

/// Take out the node at `at` in evaluation order, with its place in the call and its uses.
fn without_argument(data: &mut Value, at: usize) {
    let body = caller(data);
    let edges = body["cfg"]["edges"].as_array_mut().unwrap();
    let next = edges.remove(at + 1);
    edges[at]["target"] = next["target"].clone();
    let node = body["nodes"].as_array_mut().unwrap().remove(at);
    for parent in body["nodes"].as_array_mut().unwrap() {
        parent["children"]
            .as_array_mut()
            .unwrap()
            .retain(|child| *child != node["id"]);
    }
    for table in ["refs", "accesses"] {
        body[table]
            .as_array_mut()
            .unwrap()
            .retain(|row| row["node"] != node["id"]);
    }
}

/// A literal after the operand, inside the call.
fn with_another_argument(data: &mut Value) {
    let body = caller(data);
    let mut literal = body["nodes"][1].clone();
    literal["id"] = json!("another");
    literal["span"]["start"] = json!(208);
    literal["span"]["end"] = json!(209);
    let nodes = body["nodes"].as_array_mut().unwrap();
    nodes.insert(3, literal);
    nodes[4]["children"]
        .as_array_mut()
        .unwrap()
        .push(json!("another"));
    let edges = body["cfg"]["edges"].as_array_mut().unwrap();
    let after = edges[3]["target"].clone();
    edges[3]["target"] = json!("another");
    let edge = json!({"id":"more", "kind":"normal", "source":"another", "target":after});
    edges.insert(4, edge);
}

#[test]
fn a_call_with_more_or_fewer_than_one_extra_argument_has_no_pair() {
    let data = fixture(FREE, BOUND);
    assert!(compare(data.clone()).is_some());
    let mut more = data.clone();
    with_another_argument(&mut more);
    assert_eq!(compare(more.clone()), None);
    // Without the added argument the edited graph answers again.
    without_argument(&mut more, 3);
    assert_eq!(compare(more), compare(data.clone()));
    let mut fewer = data;
    without_argument(&mut fewer, 2);
    assert_eq!(compare(fewer), None);
}

#[test]
fn the_reader_declares_one_parameter_before_its_open_tail() {
    for parameters in [json!([]), json!(["signed", "signed"])] {
        let mut data = fixture(FREE, BOUND);
        let unit = &mut data["unit"];
        unit["definitions"][3]["callable"]["parameters"] = parameters.clone();
        unit["types"][5]["parameters"] = parameters;
        assert_eq!(compare(data), None);
    }
}

#[test]
fn an_operator_around_the_only_argument_is_not_a_second_argument() {
    let mut data = fixture(FREE, BOUND);
    let body = caller(&mut data);
    let inner = body["nodes"][1]["id"].clone();
    let outer = body["nodes"][2]["id"].clone();
    body["nodes"][2]["kind"] = json!("operator");
    body["nodes"][2]["operator"] = json!("neg");
    body["nodes"][2]["children"] = json!([inner]);
    body["nodes"][2]["span"]["start"] = json!(190);
    let name = body["nodes"][0]["id"].clone();
    body["nodes"][3]["children"] = json!([name, outer]);
    assert_eq!(compare(data), None);
}

#[test]
fn a_reader_outside_the_supported_form_has_no_pair() {
    for (field, change) in [
        ("owner_type", json!("unit")),
        (
            "lifetimes",
            json!([{"id":"a", "name":"a"}, {"id":"b", "name":"b"}]),
        ),
    ] {
        let mut data = fixture(FREE, BOUND);
        data["unit"]["functions"][0]["signature"][field] = change;
        assert_eq!(compare(data), None, "{field}");
    }
}

#[test]
fn a_reader_with_a_second_request_has_no_pair() {
    let mut data = fixture(FREE, BOUND);
    let reader = &mut data["unit"]["functions"][0];
    *reader = sample()["unit"]["functions"][0].clone();
    request(reader, "right");
    for at in [1, 3] {
        reader["refs"][at]["calls_back"]["value"] = json!(true);
    }
    assert_eq!(compare(data), None);
}
