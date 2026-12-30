//! Independent typed trees and explicit CFG paths for a neutral producer.

use crate::cpg::bounds::scalars::expressions::tests::expression;
use serde_json::{Value, json};

pub(super) const NUMBER: &str = "type:u32";
pub(super) const UNIT: &str = "type:unit";
pub(super) const BOOL: &str = "type:bool";
pub(super) const BOTTOM: &str = "bottom";

pub(super) fn node(id: &str, kind: &str, ty: &str, children: &[&str]) -> Value {
    json!({"id":id,"kind":kind,"type":ty,"children":children,"original_kind":kind,
           "provenance":{"origin":"source"}})
}

pub(super) fn number(id: &str, value: i32) -> Value {
    let mut n = node(id, "literal", NUMBER, &[]);
    n["value"] = json!({"kind":"integer", "value":value.to_string()});
    n
}

pub(super) fn read(id: &str) -> Value {
    node(id, "identifier", NUMBER, &[])
}

pub(super) fn statement(id: &str, child: &str) -> Value {
    let mut n = node(id, "expression_statement", UNIT, &[child]);
    n["type"] = Value::Null;
    n
}

pub(super) fn label(mut node: Value, name: &str) -> Value {
    node["label"] = json!(name);
    node
}

pub(super) fn operator(mut node: Value, op: &str) -> Value {
    node["operator"] = json!(op);
    node
}

pub(super) fn coerce(mut node: Value) -> Value {
    node["adjustments"] = json!([{"kind":"example:coerce","target":UNIT}]);
    node
}

pub(super) fn local_nodes(tail: &[&str], extra: i32) -> Vec<Value> {
    let mut binding = node("slot", "pattern_binding", NUMBER, &[]);
    binding["binding_mode"] = json!("value");
    vec![
        node("top.block", "block", NUMBER, tail),
        node("declare", "local_declaration", NUMBER, &["slot", "zero"]),
        binding,
        number("zero", 0),
        statement("inc", "add"),
        operator(
            node("add", "compound_assignment", UNIT, &["first", "one"]),
            "add",
        ),
        read("first"),
        number("one", 1),
        operator(
            node("extra", "compound_assignment", UNIT, &["second", "amount"]),
            "add",
        ),
        read("second"),
        number("amount", extra),
    ]
}

fn place(id: &str) -> Value {
    json!({"id":format!("place-{id}"),"node":id,"type":NUMBER,"mode":"value","access":"write",
        "root":{"symbol":"x"},"path":[],"escapes":false})
}

fn storage(function: &mut Value, reads: &[&str]) {
    let mut refs = vec![];
    let mut accesses = vec![json!({"node":"slot","mode":"write","symbol":"x"})];
    for &id in reads.iter().chain(["first", "second"].iter()) {
        let mode = if reads.contains(&id) {
            "read"
        } else {
            "read_write"
        };
        refs.push(json!({"node":id,"status":"resolved","target":{"id":"x","kind":"symbol"}}));
        accesses.push(json!({"node":id,"symbol":"x","mode":mode}));
    }
    function["symbols"] = json!([{"id":"x","node":"slot","scope":"fn:top","name":"x",
        "kind":"local","type":NUMBER,"mutable":true}]);
    function["accesses"] = json!(accesses);
    function["refs"] = json!(refs);
    function["places"] = json!([place("first"), place("second")]);
}

pub(super) type Link<'s> = (&'s str, &'s str, &'s str, Option<&'s str>);

fn graph(paths: &[&[&str]], links: &[Link<'_>]) -> Value {
    let mut edges = vec![];
    for path in paths {
        for pair in path.windows(2) {
            edges.push(json!({"id":format!("e{}",edges.len()),"kind":"normal",
                "source":pair[0],"target":pair[1]}));
        }
    }
    for (from, to, kind, role) in links {
        edges.push(
            json!({"id":format!("e{}",edges.len()),"kind":kind,"loop_role":role,
            "source":from,"target":to}),
        );
    }
    json!({"entry":"entry","exits":[{"id":"exit","kind":"normal"}],"edges":edges})
}

pub(super) fn document(
    nodes: Vec<Value>,
    paths: &[&[&str]],
    links: &[Link<'_>],
    reads: &[&str],
) -> Value {
    let mut doc = expression("add", 0, 0);
    let unit = &mut doc["unit"];
    unit["types"][2]["key"] = json!("example:bool");
    unit["types"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":BOTTOM,"spelling":"never","kind":"bottom"}));
    let f = &mut unit["functions"][1];
    f["nodes"] = json!(nodes);
    f["cfg"] = graph(paths, links);
    f["signature"]["parameters"] = json!([]);
    for key in ["symbols", "refs", "accesses", "places", "values"] {
        f[key] = json!([]);
    }
    if !reads.is_empty() {
        storage(f, reads);
    }
    doc
}
