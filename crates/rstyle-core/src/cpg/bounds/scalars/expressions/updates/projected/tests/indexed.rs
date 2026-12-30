use super::fixtures::{Form, document, literal, node};
use super::verify;
use serde_json::{Value, json};

fn path(rhs_first: bool) -> Value {
    let rhs = ["next", "write-offset", "move", "change", "rhs", "block"].as_slice();
    let target = ["write-base", "write-index", "part"].as_slice();
    let (first, second) = if rhs_first {
        (rhs, target)
    } else {
        (target, rhs)
    };
    let steps = [
        ["in", "left", "right", "initial", "decl", "binding"].as_slice(),
        &["start", "offset-decl", "offset"],
        first,
        second,
        &["assignment", "store", "read-base", "read-index", "read"],
        &["body", "top.block", "out"],
    ]
    .concat();
    let edges: Vec<_> = steps.windows(2).enumerate().map(|(i, edge)| {
        json!({"id":format!("edge{i}"),"source":edge[0],"target":edge[1],"kind":"normal"})
    }).collect();
    json!(edges)
}

fn body(nodes: &mut Vec<Value>, position: u32) {
    nodes[1]["children"] = json!(["decl", "offset-decl", "store", "read"]);
    nodes[8]["kind"] = json!("compound_assignment");
    nodes[8]["operator"] = json!("add");
    nodes[8]["children"] = json!(["part", "block"]);
    nodes[14] = node("write-index", "identifier", Some("index"), &[]);
    let mut binding = node("offset", "pattern_binding", Some("index"), &[]);
    binding["binding_mode"] = json!("value");
    nodes.extend([
        binding,
        node(
            "offset-decl",
            "local_declaration",
            Some("index"),
            &["offset", "start"],
        ),
        literal("start", "index", 0),
        node("block", "block", Some("scalar"), &["change", "rhs"]),
        node("change", "expression_statement", None, &["move"]),
        node(
            "move",
            "assignment",
            Some("type:unit"),
            &["write-offset", "next"],
        ),
        node("write-offset", "identifier", Some("index"), &[]),
        literal("next", "index", position),
    ]);
}

pub(super) fn example(position: u32) -> Value {
    let mut doc = document(Form::Array, 0);
    let f = &mut doc["unit"]["functions"][1];
    body(f["nodes"].as_array_mut().unwrap(), position);
    f["cfg"]["edges"] = path(true);
    f["symbols"].as_array_mut().unwrap().push(json!({
        "id":"cursor","kind":"local","name":"position","node":"offset",
        "scope":"top","type":"index","mutable":true
    }));
    f["places"].as_array_mut().unwrap().push(json!({
        "id":"set","node":"write-offset","root":{"symbol":"cursor"},"path":[],
        "mode":"value","access":"write","type":"index","escapes":false
    }));
    for id in ["write-offset", "write-index"] {
        f["refs"].as_array_mut().unwrap().push(json!({
            "node":id,"status":"resolved","target":{"kind":"symbol","id":"cursor"}
        }));
    }
    f["accesses"].as_array_mut().unwrap().extend([
        json!({"node":"offset","symbol":"cursor","mode":"write"}),
        json!({"node":"write-offset","symbol":"cursor","mode":"write"}),
        json!({"node":"write-index","symbol":"cursor","mode":"read"}),
    ]);
    doc
}

#[test]
fn rhs_effect_selects_the_slot_before_the_compound_update() {
    verify(example(0), true, true, Some(4));
    verify(example(1), true, true, Some(1));
    verify(example(2), true, true, None);
    verify(example(0), true, false, None);
    let mut doc = example(1);
    let f = &mut doc["unit"]["functions"][1];
    f["nodes"][15]["value"]["value"] = json!("1");
    f["places"].as_array_mut().unwrap().reverse();
    f["symbols"].as_array_mut().unwrap().reverse();
    verify(doc, true, true, Some(5));
}

#[test]
fn order_accesses_types_and_operator_all_need_evidence() {
    for (path, value) in [
        ("/cfg/edges", path(false)),
        ("/refs/3/target/id", json!("object")),
        ("/places/0/path/0/index", json!("read-index")),
        (
            "/places/0",
            json!({"id":"target","node":"part","root":{"symbol":"cursor"},
            "path":[],"mode":"value","access":"write","type":"index","escapes":false}),
        ),
        ("/places/1/escapes", json!(true)),
        ("/places/1/root/symbol", json!("object")),
        ("/accesses/2/symbol", json!("cursor")),
        ("/accesses/5/mode", json!("read_write")),
        ("/nodes/14/type", json!("scalar")),
        ("/nodes/8/operator", json!("unknown")),
        ("/nodes/9/value/value", json!("127")),
    ] {
        let mut doc = example(0);
        *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = value;
        verify(doc, true, true, None);
    }
}
