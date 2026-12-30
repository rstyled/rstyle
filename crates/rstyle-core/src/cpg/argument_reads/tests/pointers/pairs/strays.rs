//! Graphs in the supported form except for one fact. Where another fact repeats it, both change.

use super::{BOUND, FREE, Value, compare, fixture, json};
use crate::cpg::argument_reads::tests::{outcomes, sample};

type Edit = (&'static str, Value);

const READER: &str = "/unit/functions/0";
const CALLER: &str = "/unit/functions/1";
const TYPES: &str = "/unit/types";

/// Set a field, or add to a list whose place ends in `-`.
fn edit(data: &mut Value, path: &str, change: &Value) {
    let (parent, name) = path.rsplit_once('/').unwrap();
    match data.pointer_mut(parent).unwrap() {
        Value::Array(rows) if name == "-" => rows.push(change.clone()),
        Value::Object(fields) => {
            fields.insert(name.to_owned(), change.clone());
        }
        other => panic!("{path} is inside {other}"),
    }
}

fn refused(root: &str, cases: &[&[Edit]]) {
    for edits in cases {
        let mut data = fixture(FREE, BOUND);
        assert!(compare(data.clone()).is_some());
        for (path, change) in *edits {
            edit(&mut data, &format!("{root}/{path}"), change);
        }
        assert_eq!(compare(data), None, "{edits:?}");
    }
}

fn span(start: u32, end: u32) -> Value {
    json!({"file":"file:f", "start":start, "end":end})
}

#[test]
fn a_plain_function_type_has_only_parameters_and_a_result() {
    refused(
        TYPES,
        &[
            &[("9/kind", json!("closure"))],
            &[("9/id", json!("")), ("7/target", json!(""))],
            &[("9/key", json!("sample:other"))],
            &[("9/mode", json!("raw"))],
            &[("9/target", json!("unit"))],
            &[("9/items", json!([]))],
            &[("9/normalized", json!("second"))],
            &[("9/signed", json!(false))],
            &[("9/pointer_sized", json!(false))],
            &[("9/region", json!("other"))],
            &[("9/bounds", json!([]))],
        ],
    );
}

#[test]
fn a_registered_pointer_and_an_unnamed_input_have_no_other_parts() {
    refused(
        TYPES,
        &[
            &[("7/kind", json!("reference"))],
            &[("7/items", json!([]))],
            &[("7/definition", json!("reader"))],
            &[("7/arguments", json!([]))],
            &[("7/modifiers", json!(["foreign"]))],
            &[("11/kind", json!("pointer"))],
            &[("11/parameters", json!(["unit"]))],
            &[("11/result", json!("unit"))],
        ],
    );
}

#[test]
fn a_parameter_is_written_inside_its_signature_in_order() {
    let elsewhere = json!({"file":"file:g", "start":154, "end":155});
    refused(
        CALLER,
        &[
            &[("symbols/0/declared", span(153, 155))],
            // The function's own file differs from every place in its signature.
            &[
                ("signature/span/file", json!("file:g")),
                ("symbols/0/declared", elsewhere.clone()),
                ("signature/parameters/0/span", elsewhere.clone()),
                ("signature/parameters/0/annotation/file", json!("file:g")),
            ],
            &[
                ("symbols/0/declared", elsewhere.clone()),
                ("signature/parameters/0/span", elsewhere),
            ],
            &[("signature/parameters/0/annotation/file", json!("file:g"))],
            &[("signature/span/start", json!(150))],
            &[("signature/span/start", json!(155))],
            &[
                ("symbols/0/declared", span(155, 155)),
                ("signature/parameters/0/span", span(155, 155)),
            ],
            &[("signature/parameters/0/annotation/start", json!(154))],
            &[("signature/parameters/0/annotation/end", json!(156))],
            &[("signature/span/end", json!(167))],
            &[("signature/span/end", json!(214))],
        ],
    );
}

#[test]
fn a_caller_evaluates_its_arguments_as_they_are_written() {
    let mut data = fixture(FREE, BOUND);
    let nodes = &mut data["unit"]["functions"][1]["nodes"];
    let [prefix, operand] = [1, 2].map(|at| nodes[at]["id"].clone());
    nodes[1]["span"] = span(204, 208);
    nodes[2]["span"] = span(190, 195);
    nodes[3]["children"][1] = operand;
    nodes[3]["children"][2] = prefix;
    assert_eq!(compare(data), None);
}

#[test]
fn a_caller_only_passes_its_parameter_on() {
    let place = json!({
        "id":"p", "node":"f6e17d950.10", "root":{"symbol":"p"}, "path":[], "type":"left",
        "mode":"shared", "access":"read", "escapes":false
    });
    let symbol = json!({
        "id":"unused", "kind":"local", "name":"unused", "scope":"caller", "mutable":false,
        "type":"left"
    });
    let reference = json!({
        "node":"f6e17d950.7", "status":"resolved", "target":{"kind":"symbol", "id":"p"}
    });
    refused(
        CALLER,
        &[
            &[("nodes/2/kind", json!("return"))],
            &[("nodes/2/adjustments", json!([]))],
            &[("nodes/4/adjustments", json!([]))],
            &[("nodes/5/adjustments", json!([]))],
            &[("places/-", place)],
            &[("symbols/-", symbol)],
            &[("refs/-", reference)],
            &[(
                "signature/constants",
                json!([{"name":"N", "definition":"reader", "type":"signed"}]),
            )],
        ],
    );
}

#[test]
fn a_caller_returns_what_its_call_returns() {
    let signature: Edit = ("functions/1/signature/result", json!("signed"));
    let callable: Edit = ("definitions/2/callable/result", json!("signed"));
    let root: Edit = ("functions/1/nodes/5/type", json!("signed"));
    let block: Edit = ("functions/1/nodes/4/type", json!("signed"));
    refused(
        "/unit",
        &[
            &[signature.clone(), callable.clone()],
            &[signature.clone(), callable.clone(), root.clone()],
            &[signature, callable, root, block],
        ],
    );
}

#[test]
fn a_caller_has_exactly_the_modifiers_of_the_profile() {
    refused(
        "/unit",
        &[&[
            ("functions/1/signature/modifiers", json!(["marked", "tail"])),
            (
                "definitions/2/callable/modifiers",
                json!(["marked", "tail"]),
            ),
        ]],
    );
}

#[test]
fn a_reader_only_makes_its_request() {
    let [mut place, mut access, mut reference] = ["places/0", "accesses/0", "refs/0"].map(|at| {
        let data = fixture(FREE, BOUND);
        data.pointer(&format!("{READER}/{at}")).unwrap().clone()
    });
    place["id"] = json!("second");
    access["node"] = json!("f5e330881.7");
    reference["node"] = json!("f5e330881.7");
    refused(
        READER,
        &[
            &[("nodes/5/kind", json!("tuple"))],
            &[("nodes/5/type", json!("signed"))],
            &[("nodes/5/adjustments", json!([]))],
            &[("places/-", place)],
            &[("accesses/-", access)],
            &[("refs/-", reference)],
        ],
    );
}

/// Evaluate one more node, which no other node contains, before the reader ends.
#[test]
fn a_reader_evaluates_nothing_outside_its_statement() {
    let mut data = fixture(FREE, BOUND);
    let reader = &mut data["unit"]["functions"][0];
    let mut node = reader["nodes"][0].clone();
    node["id"] = json!("outside");
    node["span"] = span(110, 111);
    reader["nodes"].as_array_mut().unwrap().insert(5, node);
    let edges = reader["cfg"]["edges"].as_array_mut().unwrap();
    let root = edges[5]["target"].clone();
    edges[5]["target"] = json!("outside");
    edges.push(json!({"id":"more", "kind":"normal", "source":"outside", "target":root}));
    assert_eq!(compare(data), None);
}

/// Both reads are evaluated, but the body lists only the first as its statement.
#[test]
fn every_read_belongs_to_a_statement_of_the_reader() {
    let mut data = sample();
    assert!(outcomes(data.clone()).is_some());
    let reader = &mut data["unit"]["functions"][0];
    for (at, kept) in [
        ("/nodes/10/children", 1),
        ("/places", 1),
        ("/accesses", 1),
        ("/refs", 2),
    ] {
        let rows = reader.pointer_mut(at).unwrap().as_array_mut().unwrap();
        rows.truncate(kept);
    }
    assert!(outcomes(data).is_none());
}
