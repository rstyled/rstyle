//! Independently constructed positional assignments, with reordered markers.

use super::fixtures::{Form, document, literal, node};
use super::verify;
use serde_json::{Value, json};

fn binding(id: &str) -> Value {
    let mut item = node(id, "pattern_binding", Some("scalar"), &[]);
    item["binding_mode"] = json!("value");
    item
}

fn nodes(after: bool) -> Vec<Value> {
    let parts = if after {
        ["skip", "gap", "to"]
    } else {
        ["skip", "to", "gap"]
    };
    let mut nodes = vec![
        node(
            "top.block",
            "block",
            Some("scalar"),
            &["declare", "effect", "result"],
        ),
        node("declare", "local_declaration", Some("scalar"), &["slot"]),
        binding("slot"),
        node("effect", "expression_statement", None, &["assign"]),
        node(
            "assign",
            "assignment",
            Some("type:unit"),
            &["lhs", "rhs", "lower", "stmt"],
        ),
        node("lhs", "array", Some("product"), &parts),
        node("rhs", "array", Some("product"), &["a", "b", "c", "d"]),
        node("skip", "pattern_wildcard", Some("scalar"), &[]),
        node("gap", "pattern_wildcard", Some("gap-type"), &[]),
        node("to", "identifier", Some("scalar"), &[]),
        node("result", "identifier", Some("scalar"), &[]),
        literal("a", "scalar", 8),
        literal("b", "scalar", 13),
        literal("c", "scalar", 17),
        literal("d", "scalar", 21),
        node("lower", "local_declaration", Some("product"), &["temp"]),
        binding("temp"),
        node("stmt", "expression_statement", None, &["store"]),
        node("store", "assignment", Some("type:unit"), &["use"]),
        node("use", "identifier", Some("scalar"), &[]),
    ];
    spans(&mut nodes, after);
    nodes
}

fn spans(nodes: &mut [Value], after: bool) {
    for (i, part) in nodes.iter_mut().enumerate() {
        let (start, end) = match i {
            0 => (0, 100),
            3..=4 | 15 => (10, 80),
            5 => (10, 30),
            6 => (31, 80),
            7 => (11, 12),
            8 if after => (13, 15),
            8 => (20, 22),
            9 | 16.. if after => (20, 21),
            9 | 16.. => (13, 14),
            10 => (90, 91),
            11..=14 => (30 + i, 31 + i),
            _ => (i, i + 1),
        };
        part["span"] = json!({"file":"file:lib", "start":start, "end":end});
        part["synthetic"] = json!(i >= 15);
    }
}

fn fixture(after: bool) -> Value {
    let mut doc = document(Form::Array, 0);
    let unit = &mut doc["unit"];
    let types = unit["types"].as_array_mut().unwrap();
    let array = types.iter_mut().find(|t| t["id"] == "product").unwrap();
    array["length"] = json!(4);
    types.push(json!({"id":"gap-type","spelling":"pair","kind":"sequence",
        "element":"scalar","length":2,"fixed":true}));
    let f = &mut unit["functions"][1];
    f["nodes"] = json!(nodes(after));
    f["symbols"] = json!([
        {"id":"s","name":"slot","kind":"local","scope":"scope","mutable":false,"node":"slot","type":"scalar"},
        {"id":"t","name":"temp","kind":"local","scope":"scope","mutable":false,"node":"temp","type":"scalar"}
    ]);
    f["places"] = json!([{"id":"dest","node":"to","root":{"symbol":"s"},"path":[],
        "mode":"value","access":"write","type":"scalar","escapes":false}]);
    f["refs"] = json!([
        {"node":"to","status":"resolved","target":{"kind":"symbol","id":"s"}},
        {"node":"use","status":"resolved","target":{"kind":"symbol","id":"t"}},
        {"node":"result","status":"resolved","target":{"kind":"symbol","id":"s"}}
    ]);
    f["accesses"] = json!([
        {"node":"slot","symbol":"s","mode":"write"},
        {"node":"temp","symbol":"t","mode":"write"},
        {"node":"use","symbol":"t","mode":"read"},
        {"node":"to","symbol":"s","mode":"write"},
        {"node":"result","symbol":"s","mode":"read"}
    ]);
    f["cfg"]["edges"] = path(after);
    f["extensions"] = json!({"example:node-data":{"assign":{"transfers":links(after)}}});
    doc
}

fn path(after: bool) -> Value {
    let pair = if after { ["gap", "to"] } else { ["to", "gap"] };
    let steps = [
        ["in", "declare", "slot", "a", "b", "c", "d", "rhs", "skip"].as_slice(),
        &pair,
        &["lhs", "assign", "effect", "result", "top.block", "out"],
    ]
    .concat();
    let edges: Vec<_> = steps
        .windows(2)
        .enumerate()
        .map(|(i, e)| json!({"id":format!("edge{i}"),"source":e[0],"target":e[1],"kind":"normal"}))
        .collect();
    json!(edges)
}

fn links(after: bool) -> Value {
    let discard = json!({"input":"a","discard":"skip"});
    let mut store = json!({"input":"b","target":"to","binding":"temp",
        "read":"use","assignment":"store","statement":"stmt"});
    if after {
        store["input"] = json!("d");
        json!([discard, {"rest":"gap","omitted":["b","c"]}, store])
    } else {
        json!([discard, store, {"rest":"gap","omitted":["c","d"]}])
    }
}

#[test]
fn the_gap_moves_the_source_component_without_creating_a_runtime_write() {
    verify(fixture(false), true, false, Some(13));
    verify(fixture(true), true, false, Some(21));
    verify(fixture(false), false, false, None);
}

#[test]
fn incomplete_or_stale_component_maps_cannot_supply_values() {
    for (path, bad) in [
        ("/0/input", json!("b")),
        ("/1/input", json!("d")),
        ("/1/target", json!("result")),
        ("/1/binding", json!("slot")),
        ("/1/read", json!("to")),
        ("/1/assignment", json!("assign")),
        ("/1/statement", json!("effect")),
        ("/2/rest", json!("skip")),
        ("/2/omitted", json!(["d", "c"])),
        ("/2/omitted", json!(["c", "c"])),
        ("/2/omitted", json!(["c"])),
    ] {
        let mut doc = fixture(false);
        let data = &mut doc["unit"]["functions"][1]["extensions"]["example:node-data"]["assign"]["transfers"];
        *data.pointer_mut(path).unwrap() = bad;
        verify(doc, true, false, None);
    }
}

#[test]
fn literal_snapshot_and_unique_direct_lowering_are_required() {
    for (key, bad) in [
        ("/cfg/edges", path(true)),
        ("/cfg/edges/3/id", json!("edge0")),
        ("/refs/1/target/id", json!("s")),
        ("/refs/1/status", json!("unresolved")),
        ("/accesses/2/mode", json!("write")),
        ("/accesses/3/symbol", json!("t")),
        ("/symbols/1/mutable", json!(true)),
        ("/places/0/escapes", json!(true)),
        ("/places/0/mode", json!("exclusive")),
        ("/places/0/root/symbol", json!("t")),
        ("/nodes/8/type", json!("scalar")),
        ("/nodes/13/span/start", json!(41)),
        ("/nodes/11/value/value", json!("128")),
        ("/nodes/16/span/start", json!(7)),
        ("/nodes/19/kind", json!("pattern_binding")),
        ("/nodes/5/span/start", json!(9)),
        ("/nodes/6/span/end", json!(81)),
        ("/nodes/19/synthetic", json!(false)),
        ("/extensions", Value::Null),
    ] {
        let mut doc = fixture(false);
        *doc["unit"]["functions"][1].pointer_mut(key).unwrap() = bad;
        verify(doc, true, false, None);
    }
}

#[test]
fn only_the_observed_assignment_can_supply_a_transfer_map() {
    let mut doc = fixture(false);
    let rows = &mut doc["unit"]["functions"][1]["extensions"]["example:node-data"];
    rows["store"] = rows["assign"].clone();
    verify(doc, true, false, None);
    let mut doc = fixture(false);
    let f = &mut doc["unit"]["functions"][1];
    f["extensions"]["example:node-data"]["assign"]["other"] = json!(true);
    verify(doc, true, false, None);
    let mut doc = fixture(false);
    let f = &mut doc["unit"]["functions"][1];
    f["symbols"][1]["declared"] = f["nodes"][2]["span"].clone();
    verify(doc, true, false, None);
}

mod evidence;
