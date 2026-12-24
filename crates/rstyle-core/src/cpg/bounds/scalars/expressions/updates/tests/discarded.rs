use super::{
    Document, ExactValue, PureExpressions, Value, compound, document, json, local_reference, node,
    number, place, profile, result, with_facts,
};
use crate::runtime_bounds::contracts::DiscardedAggregates;

#[derive(Clone, Copy)]
enum Form {
    Repeat(u64),
    Tuple,
}

use Form::*;

fn typed(id: &str, kind: &str, ty: &str, children: &[&str]) -> Value {
    let mut n = node(id, kind, children);
    n["type"] = json!(ty);
    n
}

fn nodes(form: Form, amount: i32) -> Vec<Value> {
    let mut slot = node("slot", "pattern_binding", &[]);
    slot["binding_mode"] = json!("value");
    let ty = if matches!(form, Tuple) {
        "scalar"
    } else {
        "aggregate"
    };
    let mut nodes = vec![
        node("top.block", "block", &["declare", "discard", "result"]),
        node("declare", "local_declaration", &["slot", "start"]),
        slot,
        number("start", 0),
        typed("discard", "local_declaration", ty, &["ignore", "initial"]),
        typed("ignore", "pattern_wildcard", ty, &[]),
        node("sum", "expression_statement", &["add"]),
        compound("add", "target", "delta"),
        node("target", "identifier", &[]),
        number("delta", amount),
        node("result", "identifier", &[]),
    ];
    append_aggregate(&mut nodes, form);
    nodes
}

fn append_aggregate(nodes: &mut Vec<Value>, form: Form) {
    match form {
        Repeat(_) => {
            let mut array = typed("initial", "array", "aggregate", &["block"]);
            array["original_kind"] = json!("example:repeat");
            nodes.extend([
                array,
                node("block", "block", &["sum", "tail"]),
                node("tail", "identifier", &[]),
            ]);
        }
        Tuple => {
            let mut read = node("initial", "field_access", &["block"]);
            read["member"] = json!("1");
            read["member_index"] = json!(1);
            nodes.extend([
                read,
                typed("block", "block", "aggregate", &["sum", "tail"]),
                typed("tail", "tuple", "aggregate", &["first", "last"]),
                number("first", 1),
                number("last", 2),
            ]);
        }
    }
}

fn graph(form: Form) -> Value {
    let items: &[&str] = if matches!(form, Tuple) {
        &["first", "last"]
    } else {
        &[]
    };
    let path = [
        [
            "entry", "start", "declare", "slot", "delta", "target", "add", "sum",
        ]
        .as_slice(),
        items,
        &[
            "tail",
            "block",
            "initial",
            "discard",
            "ignore",
            "result",
            "top.block",
            "exit",
        ],
    ]
    .concat();
    let edges: Vec<_> = path.windows(2).enumerate().map(|(idx,pair)|{
        json!({"id":format!("edge{idx}"), "source":pair[0],"target":pair[1],"kind":"normal"})
    }).collect();
    json!({"entry":"entry","exits":[{"id":"exit","kind":"normal"}],"edges":edges})
}

fn evidence(f: &mut Value, form: Form) {
    let mut refs = vec![local_reference("target"), local_reference("result")];
    let mut accesses = vec![
        json!({"node":"slot","symbol":"local","mode":"write"}),
        json!({"node":"target","symbol":"local","mode":"read_write"}),
        json!({"node":"result","symbol":"local","mode":"read"}),
    ];
    if matches!(form, Repeat(_)) {
        refs.push(local_reference("tail"));
        accesses.push(json!({"node":"tail","symbol":"local","mode":"read"}));
    }
    f["refs"] = json!(refs);
    f["accesses"] = json!(accesses);
    f["places"] = json!([place("target")]);
}

fn fixture(form: Form, amount: i32) -> Value {
    let mut doc = document(false);
    let unit = &mut doc["unit"];
    let ty = match form {
        Repeat(length) => json!({"id":"aggregate","kind":"sequence","spelling":"fixed",
            "element":"scalar","length":length,"fixed":true}),
        Tuple => {
            json!({"id":"aggregate","kind":"tuple","spelling":"pair","items":["scalar","scalar"]})
        }
    };
    unit["types"].as_array_mut().unwrap().push(ty);
    let f = &mut unit["functions"][1];
    f["signature"]["parameters"] = json!([]);
    f["signature"]["result"] = json!("scalar");
    populate(f, form, amount);
    doc
}

fn populate(f: &mut Value, form: Form, amount: i32) {
    f["nodes"] = json!(nodes(form, amount));
    f["cfg"] = graph(form);
    evidence(f, form);
}

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    let parsed: Document = serde_json::from_value(doc).unwrap();
    let contract = PureExpressions {
        local_bindings: true,
        mutable_locals: true,
        discarded_aggregates: enabled.then(|| DiscardedAggregates {
            modifiers: Default::default(),
            runtime_repeat: "example:repeat".into(),
        }),
        projections: ["tuple_field".to_owned(), "array_repeat".to_owned()].into(),
        ..profile()
    };
    with_facts(&parsed, "top", |facts| {
        let want = expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
        assert_eq!(result(facts, &contract), want);
    });
}

#[test]
fn runtime_initializer_runs_once_even_for_an_empty_result() {
    check(fixture(Repeat(0), 1), true, Some(1));
    for length in [0, 1, 4] {
        check(fixture(Repeat(length), 2), true, Some(2));
        check(fixture(Repeat(length), 2), false, None);
    }
    let mut changed = fixture(Repeat(0), 1);
    changed["unit"]["functions"][1]["nodes"][11]["original_kind"] = json!("example:deferred");
    check(changed, true, None);
    let mut changed = fixture(Repeat(0), 1);
    changed["unit"]["types"]
        .as_array_mut()
        .unwrap()
        .last_mut()
        .unwrap()["fixed"] = json!(false);
    check(changed, true, None);
}

#[test]
fn zero_length_still_requires_the_initializer_tail() {
    let mut doc = fixture(Repeat(0), 1);
    let f = &mut doc["unit"]["functions"][1];
    f["nodes"][13] = number("tail", 128);
    f["refs"].as_array_mut().unwrap().pop();
    f["accesses"].as_array_mut().unwrap().pop();
    check(doc, true, None);
    reject(Repeat(0), "/nodes/13/type", json!("type:unit"));
}

#[test]
fn tuple_prefix_writes_survive_and_every_component_must_be_valid() {
    check(fixture(Tuple, 1), true, Some(1));
    check(fixture(Tuple, 2), true, Some(2));
    check(fixture(Tuple, 2), false, None);
    for (path, bad) in [
        ("/nodes/11/member", json!("0")),
        ("/nodes/11/member_index", json!(2)),
        ("/nodes/12/type", json!("scalar")),
        ("/nodes/14/value/value", json!("128")),
        ("/nodes/15/value/value", json!("128")),
        ("/nodes/13/children", json!(["last", "first"])),
    ] {
        reject(Tuple, path, bad);
    }
}

fn reject(form: Form, path: &str, bad: Value) {
    let mut doc = fixture(form, 1);
    *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = bad;
    check(doc, true, None);
}

#[test]
fn effects_require_a_matching_linear_path_and_exact_direct_storage() {
    for form in [Repeat(0), Tuple] {
        for (path, bad) in [
            ("/nodes/3/value/value", json!("127")),
            ("/nodes/5/kind", json!("pattern_binding")),
            ("/nodes/5/type", json!("type:unit")),
            ("/places/0/escapes", json!(true)),
            ("/refs/0/target/id", json!("other")),
            ("/accesses/1/mode", json!("read")),
            ("/cfg/edges/3/target", json!("tail")),
            ("/cfg/edges/4/target", json!("add")),
            ("/cfg/edges/7/kind", json!("false")),
            ("/cfg/edges/4/id", json!("edge0")),
            ("/signature/result", json!("type:unit")),
        ] {
            reject(form, path, bad);
        }
    }
}

#[test]
fn a_discarded_prefix_has_one_runtime_block_and_no_hidden_members() {
    for (path, bad) in [
        ("/nodes/11/children", json!([])),
        ("/nodes/6/kind", json!("block")),
        ("/nodes/11/kind", json!("tuple")),
    ] {
        reject(Repeat(0), path, bad);
    }
    reject(Tuple, "/nodes/14/type", json!("type:unit"));
    let mut doc = fixture(Repeat(0), 1);
    doc["unit"]["functions"][1]["nodes"][12]["members"] = json!(["other"]);
    check(doc, true, None);
    let mut doc = fixture(Tuple, 1);
    doc["unit"]["types"][1]["modifiers"] = json!(["opaque"]);
    check(doc, true, None);
}

#[test]
fn conflicting_place_ids_and_excess_reference_evidence_invalidate_the_path() {
    let mut doc = fixture(Repeat(0), 1);
    let places = doc["unit"]["functions"][1]["places"]
        .as_array_mut()
        .unwrap();
    let mut extra = place("result");
    extra["id"] = places[0]["id"].clone();
    places.push(extra);
    check(doc, true, None);

    let mut doc = fixture(Tuple, 1);
    let refs = doc["unit"]["functions"][1]["refs"].as_array_mut().unwrap();
    refs.extend((refs.len()..=super::super::LIMIT).map(|i| local_reference(&format!("other{i}"))));
    check(doc, true, None);
}

mod operands;
