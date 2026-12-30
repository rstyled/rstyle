use super::fixtures::{literal, node};
use super::{indexed, verify};
use serde_json::{Value, json};

fn path(reverse: bool) -> Value {
    let changed = [
        "write-base",
        "next",
        "write-offset",
        "move",
        "change",
        "zero",
        "block",
        "part",
    ]
    .as_slice();
    let dependent = ["other-base", "write-index", "other"].as_slice();
    let (first, second) = if reverse {
        (dependent, changed)
    } else {
        (changed, dependent)
    };
    let steps = [
        ["in", "left", "right", "initial", "decl", "binding"].as_slice(),
        &["start", "offset-decl", "offset", "rhs", "second", "values"],
        first,
        second,
        &[
            "targets",
            "assignment",
            "store",
            "read-base",
            "read-index",
            "read",
            "body",
            "top.block",
            "out",
        ],
    ]
    .concat();
    let edges: Vec<_> = steps
        .windows(2)
        .enumerate()
        .map(|(i, e)| json!({"id":format!("edge{i}"),"source":e[0],"target":e[1],"kind":"normal"}))
        .collect();
    json!(edges)
}

fn temporary(f: &mut Value, target: &str, ord: usize) -> Value {
    let [binding, read, write, statement] = if ord == 0 {
        ["p", "u", "set-p", "first-step"]
    } else {
        ["q", "v", "set-q", "last-step"]
    };
    let mut pat = node(binding, "pattern_binding", Some("scalar"), &[]);
    pat["binding_mode"] = json!("value");
    let nodes = f["nodes"].as_array_mut().unwrap();
    let span = nodes.iter().find(|n| n["id"] == target).unwrap()["span"].clone();
    for mut part in [
        pat,
        node(read, "identifier", Some("scalar"), &[]),
        node(write, "assignment", Some("type:unit"), &[read]),
        node(statement, "expression_statement", None, &[write]),
    ] {
        part["synthetic"] = json!(true);
        part["span"] = span.clone();
        nodes.push(part);
    }
    f["symbols"].as_array_mut().unwrap().push(json!({
        "id":binding,"kind":"local","name":"temporary","node":binding,
        "scope":"top","type":"scalar","mutable":false
    }));
    f["refs"].as_array_mut().unwrap().push(json!({
        "node":read,"status":"resolved","target":{"kind":"symbol","id":binding}
    }));
    f["accesses"].as_array_mut().unwrap().extend([
        json!({"node":binding,"symbol":binding,"mode":"write"}),
        json!({"node":read,"symbol":binding,"mode":"read"}),
    ]);
    let input = if ord == 0 { "rhs" } else { "second" };
    json!({"input":input,"target":target,"binding":binding,
        "read":read,"assignment":write,"statement":statement})
}

fn tree(nodes: &mut Vec<Value>, order: &[&str]) {
    nodes[8] = node(
        "assignment",
        "assignment",
        Some("type:unit"),
        &["targets", "values", "lower", "first-step", "last-step"],
    );
    nodes[11]["children"] = json!(["write-base", "block"]);
    nodes[15]["value"]["value"] = json!("1");
    nodes[19] = node("block", "block", Some("index"), &["change", "zero"]);
    nodes.extend([
        literal("zero", "index", 0),
        literal("second", "scalar", 5),
        node("values", "tuple", Some("pair"), &["rhs", "second"]),
        node("targets", "tuple", Some("pair"), order),
        node("other-base", "identifier", Some("product"), &[]),
        node(
            "other",
            "index_access",
            Some("scalar"),
            &["other-base", "write-index"],
        ),
        node("lower", "local_declaration", Some("pair"), &["p", "q"]),
    ]);
    for n in nodes {
        let id = n["id"].as_str().unwrap();
        let (start, end) = match id {
            "assignment" | "lower" => (10, 50),
            "targets" => (10, 30),
            "values" => (31, 50),
            "rhs" => (33, 34),
            "second" => (40, 41),
            t if t == order[0] => (12, 19),
            t if t == order[1] => (21, 29),
            _ => (1, 2),
        };
        n["synthetic"] = json!(id == "lower");
        n["span"] = json!({"file":"file:lib","start":start,"end":end});
    }
}

fn fixture(reverse: bool) -> Value {
    let mut doc = indexed::example(1);
    let unit = &mut doc["unit"];
    unit["types"].as_array_mut().unwrap().push(json!({
        "id":"pair","kind":"tuple","spelling":"pair","items":["scalar","scalar"]
    }));
    let f = &mut unit["functions"][1];
    let order = if reverse {
        ["other", "part"]
    } else {
        ["part", "other"]
    };
    tree(f["nodes"].as_array_mut().unwrap(), &order);
    f["refs"].as_array_mut().unwrap().push(json!({
        "node":"other-base","status":"resolved","target":{"kind":"symbol","id":"object"}
    }));
    f["accesses"].as_array_mut().unwrap().extend([
        json!({"node":"other-base","symbol":"object","mode":"read"}),
        json!({"node":"other","symbol":"object","mode":"read_write"}),
    ]);
    f["places"].as_array_mut().unwrap().push(json!({
        "id":"other-place","node":"other","root":{"symbol":"object"},"path":[{"index":null}],
        "mode":"value","access":"write","type":"scalar","escapes":false
    }));
    let links = [temporary(f, order[0], 0), temporary(f, order[1], 1)];
    f["cfg"]["edges"] = path(reverse);
    f["extensions"] = json!({"example:node-data":{"assignment":{"transfers":links}}});
    doc
}

#[test]
fn the_next_index_reads_the_updated_offset_only_after_the_first_target() {
    verify(fixture(false), true, true, Some(5));
    verify(fixture(true), true, true, Some(2));
    verify(fixture(false), true, false, None);
}

#[test]
fn wrong_order_or_retargeted_temporary_cannot_drive_a_store() {
    for (key, bad) in [
        ("/cfg/edges", path(true)),
        ("/refs/5/target/id", json!("q")),
        ("/places/2/node", json!("part")),
        ("/places/2/escapes", json!(true)),
        ("/places/2/path/0/index", json!("zero")),
        ("/nodes/23/value/value", json!("2")),
        ("/nodes/30/children", json!(["q", "p"])),
        (
            "/extensions/example:node-data/assignment/transfers/0/target",
            json!("other"),
        ),
        (
            "/extensions/example:node-data/assignment/transfers/1/input",
            json!("rhs"),
        ),
    ] {
        let mut doc = fixture(false);
        *doc["unit"]["functions"][1].pointer_mut(key).unwrap() = bad;
        verify(doc, true, true, None);
    }
}

fn dependent_edges(reverse: bool) -> Value {
    let fixed = ["write-base", "zero", "part"].as_slice();
    let nested = [
        "other-base",
        "read-back",
        "offset-zero",
        "write-index",
        "other",
    ]
    .as_slice();
    let (first, second) = if reverse {
        (nested, fixed)
    } else {
        (fixed, nested)
    };
    let path = [
        [
            "in", "left", "right", "initial", "decl", "binding", "rhs", "second", "values",
        ]
        .as_slice(),
        first,
        second,
        &[
            "targets",
            "assignment",
            "store",
            "read-base",
            "read-index",
            "read",
            "body",
            "top.block",
            "out",
        ],
    ]
    .concat();
    let edges: Vec<_> = path
        .windows(2)
        .enumerate()
        .map(|(i, e)| json!({"id":format!("edge{i}"),"source":e[0],"target":e[1],"kind":"normal"}))
        .collect();
    json!(edges)
}

fn nested_nodes(nodes: &mut Vec<Value>) {
    let removed = [
        "offset",
        "start",
        "offset-decl",
        "write-offset",
        "move",
        "change",
        "block",
        "next",
    ];
    nodes.retain(|n| !removed.contains(&n["id"].as_str().unwrap()));
    for n in nodes.iter_mut() {
        if n["type"] == "scalar" {
            n["type"] = json!("index");
        }
        match n["id"].as_str().unwrap() {
            "body" => n["children"] = json!(["decl", "store", "read"]),
            "part" => n["children"] = json!(["write-base", "zero"]),
            "left" | "right" => n["value"]["value"] = json!("0"),
            "rhs" => n["value"]["value"] = json!("1"),
            "second" => n["value"]["value"] = json!("2"),
            "write-index" => {
                n["kind"] = json!("index_access");
                n["children"] = json!(["read-back", "offset-zero"]);
            }
            _ => {}
        }
    }
    for mut child in [
        node("read-back", "identifier", Some("product"), &[]),
        literal("offset-zero", "index", 0),
    ] {
        child["span"] = json!({"file":"file:lib","start":2,"end":3});
        nodes.push(child);
    }
}

fn dependent(reverse: bool) -> Value {
    let mut doc = fixture(reverse);
    let unit = &mut doc["unit"];
    for ty in unit["types"].as_array_mut().unwrap() {
        if ty["id"] == "product" {
            ty["element"] = json!("index");
        } else if ty["id"] == "pair" {
            ty["items"] = json!(["index", "index"]);
        }
    }
    let f = &mut unit["functions"][1];
    f["signature"]["result"] = json!("index");
    nested_nodes(f["nodes"].as_array_mut().unwrap());
    for key in ["places", "symbols", "accesses", "refs"] {
        let rows = f[key].as_array_mut().unwrap();
        rows.retain(|r| {
            r["id"] != "cursor"
                && r["root"]["symbol"] != "cursor"
                && r["symbol"] != "cursor"
                && r["target"]["id"] != "cursor"
        });
        for r in rows {
            if r["type"] == "scalar" {
                r["type"] = json!("index");
            }
        }
    }
    f["refs"].as_array_mut().unwrap().push(json!({
        "node":"read-back","status":"resolved","target":{"kind":"symbol","id":"object"}
    }));
    f["accesses"].as_array_mut().unwrap().push(json!({
        "node":"read-back","symbol":"object","mode":"read"
    }));
    f["cfg"]["edges"] = dependent_edges(reverse);
    doc
}

#[test]
fn second_place_reads_the_committed_first_value() {
    verify(dependent(false), true, true, Some(2));
    verify(dependent(true), true, true, Some(0));
    let mut doc = dependent(false);
    let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
    let rhs = nodes.iter_mut().find(|n| n["id"] == "rhs").unwrap();
    rhs["value"]["value"] = json!("2");
    verify(doc, true, true, None);
}

mod limits;
