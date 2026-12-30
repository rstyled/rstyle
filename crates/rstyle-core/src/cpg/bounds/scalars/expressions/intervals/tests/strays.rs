//! A graph that states a fact which the accepted shape leaves out can mean
//! something else. Each such fact alone removes the result.

use super::{Value, call, check, closed, json, window, with};

/// Every document gives a result without the added fact.
fn refuse(docs: &[Value], parents: &[&str], facts: &[(&str, Value)]) {
    for doc in docs {
        for parent in parents {
            assert!(doc.pointer(parent).is_some(), "{parent}");
            for (field, value) in facts {
                let path = format!("{parent}/{field}");
                check(with(doc, &[(path.as_str(), value.clone())]), None);
            }
        }
    }
}

fn node_facts() -> Vec<(&'static str, Value)> {
    let source = json!({"file":"file:top","start":0,"end":1});
    vec![
        ("synthetic", json!(true)),
        ("provenance", json!({"origin":"macro_expansion"})),
        ("provenance", json!({"origin":"analysis"})),
        ("label", json!("outer")),
        ("definition", json!("nominal")),
        ("literal", json!("7")),
        ("modifiers", json!(["pure"])),
        ("captures", json!([])),
        ("binding_mode", json!("move")),
        ("member", json!("first")),
        ("member_index", json!(0)),
        ("operator", json!("+")),
        ("token", source),
        ("reason", json!("unknown")),
        ("extension", json!("sample:other")),
    ]
}

#[test]
fn a_node_states_only_what_its_kind_needs() {
    let window = [window(7)];
    let all = ["1", "2", "3", "4", "5", "6"].map(|at| format!("/unit/functions/1/nodes/{at}"));
    let all = all.each_ref().map(String::as_str);
    refuse(&window, &all, &node_facts());
    refuse(
        &window,
        &all[..3],
        &[("value", json!({"kind":"integer","value":"7"}))],
    );
    refuse(
        &window,
        &[all[0], all[2], all[3], all[4]],
        &[("members", json!([]))],
    );
    refuse(
        &window,
        &[all[0], all[3], all[4]],
        &[("adjustments", json!([]))],
    );
    let factory = ["/unit/functions/1/nodes/7"];
    let closed = [closed(4, 9, 9)];
    refuse(&closed, &factory, &node_facts());
    refuse(&closed, &factory, &[("adjustments", json!([]))]);
    refuse(
        &closed,
        &["/unit/functions/1/nodes/2"],
        &[("members", json!([]))],
    );
}

#[test]
fn a_reference_names_its_target_and_nothing_else() {
    let target = json!({"kind":"definition","id":"test"});
    let facts = [
        ("status", json!("dependent")),
        ("closure", json!("point")),
        ("via", json!("nominal")),
        ("instance", json!("nominal")),
        ("arguments", json!([])),
        ("bounds", json!([])),
        ("drives", json!([])),
        ("item", json!("byte")),
        ("reason", json!("unknown")),
        (
            "target",
            json!({"kind":"definition","id":"test","operation":"sample:other"}),
        ),
        ("target", json!({"kind":"symbol","id":"test"})),
    ];
    let at = [
        "/unit/functions/1/refs/0",
        "/unit/functions/1/refs/1",
        "/unit/functions/1/refs/2",
    ];
    let docs = [window(7), call("All", &[], 7)];
    refuse(&docs, &at[..1], &facts);
    let closed = [closed(4, 9, 9)];
    refuse(&closed, &at, &facts);
    let selected = [
        ("selected", target),
        ("selected_arguments", json!(["byte"])),
    ];
    refuse(&closed, &at, &selected);
    refuse(
        &closed,
        &at[1..2],
        &[
            ("dispatch", json!("static")),
            ("calls_back", json!({"value":false,"reason":"none"})),
            ("instance_arguments", json!([])),
        ],
    );
    let signature = json!({"parameters":["byte","byte"],"result":"range"});
    refuse(&closed, &at[1..], &[("signature", signature)]);
    let runs = json!({"value":false,"reason":"none","runs":[]});
    refuse(&closed, &[at[0], at[2]], &[("calls_back", runs)]);
}

#[test]
fn a_child_that_should_be_a_value_has_no_reference_of_its_own() {
    for node in ["interval", "loan", "point", "first", "limit"] {
        let mut doc = window(7);
        let target = json!({"kind":"definition","id":"nominal"});
        let refs = doc["unit"]["functions"][1]["refs"].as_array_mut().unwrap();
        refs.push(json!({"node":node,"status":"resolved","target":target}));
        check(doc, None);
    }
}

#[test]
fn a_type_states_only_what_its_kind_needs() {
    let common = [
        ("normalized", json!("byte")),
        ("pointer_sized", json!(false)),
        ("element", json!("byte")),
        ("length", json!(1)),
        ("fixed", json!(false)),
        ("key_type", json!("byte")),
        ("value_type", json!("byte")),
        ("region", json!("byte")),
        ("items", json!([])),
        ("variants", json!([])),
        ("environment", json!("byte")),
        ("bounds", json!([])),
    ];
    let paths: Vec<_> = (0..11).map(|at| format!("/unit/types/{at}")).collect();
    let paths: Vec<_> = paths.iter().map(String::as_str).collect();
    let docs = [closed(4, 9, 9)];
    let except = |used: &[usize]| {
        let kept = (0..11).filter(|at| !used.contains(at));
        kept.map(|at| paths[at]).collect::<Vec<_>>()
    };
    refuse(&docs, &paths, &common);
    refuse(&docs, &paths, &[("kind", json!("string"))]);
    // 0 and 9 are records, 1 a boolean, 2 an integer, 3 and 4 parameters, 5 to
    // 8 references and 10 the function item.
    refuse(
        &docs,
        &except(&[2]),
        &[("bits", json!(8)), ("signed", json!(false))],
    );
    let borrows = [("target", json!("byte")), ("mode", json!("shared"))];
    refuse(&docs, &except(&[5, 6, 7, 8]), &borrows);
    let calls = [("parameters", json!([])), ("result", json!("byte"))];
    refuse(&docs, &except(&[10]), &calls);
    refuse(&docs, &except(&[3, 4]), &[("index", json!(0))]);
    refuse(
        &docs,
        &except(&[0, 9, 10]),
        &[("definition", json!("nominal"))],
    );
    refuse(
        &docs,
        &except(&[0, 1, 2, 9]),
        &[("key", json!("sample:other"))],
    );
    let records = [
        ("modifiers", json!(["sealed"])),
        ("arguments", json!([])),
        ("fields", json!([])),
    ];
    refuse(&docs, &except(&[0, 9]), &records);
}

#[test]
fn a_library_definition_is_whole_and_ordinary() {
    let docs = [closed(4, 9, 9), call("All", &[], 7)];
    let facts = [
        ("kind", json!("constant")),
        ("stable_identity", json!("")),
        ("standard", json!(false)),
        ("scope", json!("unit")),
        ("compilation", Value::Null),
        ("compilation", json!("")),
        ("compilation", json!("other")),
        ("modifiers", json!(["pure"])),
        ("destructor", json!(true)),
        ("iteration", json!(true)),
        ("implements", json!("nominal")),
    ];
    let paths = [0, 1, 2, 3].map(|at| format!("/unit/definitions/{at}"));
    let paths = paths.each_ref().map(String::as_str);
    refuse(&docs, &paths[..3], &facts);
    refuse(&docs[..1], &paths[3..], &facts);
    let callable = json!({"generics":0,"parameters":[],"result":"flag"});
    let owners = [
        ("owner", json!("test")),
        ("operation", json!("sample:other")),
        ("callable", callable),
    ];
    refuse(&docs, &paths[..2], &owners);
}
