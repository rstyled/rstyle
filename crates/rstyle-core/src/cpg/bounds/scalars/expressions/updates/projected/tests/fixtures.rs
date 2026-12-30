use crate::cpg::bounds::scalars::expressions::tests::expression;
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    Array,
    Tuple,
    Record,
}

use Form::*;

pub(super) fn node(id: &str, kind: &str, ty: Option<&str>, children: &[&str]) -> Value {
    json!({"id":id,"kind":kind,"original_kind":kind,"type":ty,"children":children,
        "provenance":{"origin":"source"}})
}

pub(super) fn literal(id: &str, ty: &str, value: u32) -> Value {
    let mut n = node(id, "literal", Some(ty), &[]);
    n["value"] = json!({"kind":"integer","value":value.to_string()});
    n
}

fn graph(form: Form) -> Value {
    let mut path = vec![
        "in",
        "left",
        "right",
        "initial",
        "decl",
        "binding",
        "rhs",
        "write-base",
    ];
    if form == Array {
        path.push("write-index");
    }
    path.extend(["part", "assignment", "store", "read-base"]);
    if form == Array {
        path.push("read-index");
    }
    path.extend(["read", "body", "top.block", "out"]);
    let edges:Vec<_>=path.windows(2).enumerate().map(|(n,pair)|
        json!({"id":format!("edge{n}"),"source":pair[0],"target":pair[1],"kind":"normal"})).collect();
    json!({"entry":"in","exits":[{"id":"out","kind":"normal"}],"edges":edges})
}

fn types(unit: &mut Value, form: Form) {
    unit["types"][1]["id"] = json!("scalar");
    unit["values"][0]["type"] = json!("scalar");
    let ty = match form {
        Array => json!({"id":"product","kind":"sequence","spelling":"fixed",
            "element":"scalar","length":2,"fixed":true}),
        Tuple => {
            json!({"id":"product","kind":"tuple","spelling":"pair","items":["scalar","scalar"]})
        }
        Record => {
            json!({"id":"product","kind":"record","spelling":"product","definition":"def:product",
            "fields":[{"name":"a","type":"scalar"},{"name":"b","type":"scalar"}]})
        }
    };
    unit["types"].as_array_mut().unwrap().extend([
        ty,
        json!({"id":"index","kind":"integer","spelling":"offset","bits":32,"signed":false,
            "key":"example:index"}),
    ]);
    unit["definitions"].as_array_mut().unwrap().push(json!({
        "id":"def:product","scope":"unit","name":"Pair","kind":"type","stable_identity":"pair",
        "extensions":{"example:identity":{"shape":"product"}}}));
}

fn name(form: Form, index: u32) -> String {
    if form == Record {
        return if index == 0 { "a".into() } else { "b".into() };
    }
    index.to_string()
}

fn part(form: Form, id: &str, base: &str, index: u32) -> Value {
    if form == Array {
        let offset = if id == "part" {
            "write-index"
        } else {
            "read-index"
        };
        return node(id, "index_access", Some("scalar"), &[base, offset]);
    }
    let mut n = node(id, "field_access", Some("scalar"), &[base]);
    n["member"] = json!(name(form, index));
    n["member_index"] = json!(index);
    n
}

fn nodes(form: Form, index: u32) -> Vec<Value> {
    let mut binding = node("binding", "pattern_binding", Some("product"), &[]);
    binding["binding_mode"] = json!("value");
    let kind = match form {
        Array => "array",
        Tuple => "tuple",
        Record => "record_construction",
    };
    let mut initial = node("initial", kind, Some("product"), &["left", "right"]);
    let mut body = node("body", "block", Some("scalar"), &["decl", "store", "read"]);
    if form == Record {
        initial["members"] = json!(["b", "a"]);
        body["children"] = json!(["item", "decl", "store", "read"]);
    }
    let mut result = vec![
        node("top.block", "block", Some("scalar"), &["body"]),
        body,
        node(
            "decl",
            "local_declaration",
            Some("product"),
            &["binding", "initial"],
        ),
        binding,
        initial,
        literal("left", "scalar", 1),
        literal("right", "scalar", 2),
        node("store", "expression_statement", None, &["assignment"]),
        node(
            "assignment",
            "assignment",
            Some("type:unit"),
            &["part", "rhs"],
        ),
        literal("rhs", "scalar", 3),
        node("write-base", "identifier", Some("product"), &[]),
        part(form, "part", "write-base", index),
        node("read-base", "identifier", Some("product"), &[]),
        part(form, "read", "read-base", 0),
    ];
    if form == Array {
        result.extend([
            literal("write-index", "index", index),
            literal("read-index", "index", 0),
        ]);
    }
    if form == Record {
        result.push(node("item", "item_declaration", None, &[]));
    }
    result
}

pub(super) fn document(form: Form, index: u32) -> Value {
    let mut doc = expression("add", 0, 0);
    let unit = &mut doc["unit"];
    types(unit, form);
    let f = &mut unit["functions"][1];
    f["nodes"] = json!(nodes(form, index));
    f["cfg"] = graph(form);
    f["values"] = json!([]);
    f["signature"]["parameters"] = json!([]);
    f["signature"]["result"] = json!("scalar");
    f["symbols"] = json!([{"id":"object","kind":"local","mutable":true,"name":"value",
        "node":"binding","type":"product","scope":"top"}]);
    let reference =
        |id: &str| json!({"node":id,"status":"resolved","target":{"kind":"symbol","id":"object"}});
    f["refs"] = json!([reference("write-base"), reference("read-base")]);
    f["accesses"] = json!([
        {"node":"binding","symbol":"object","mode":"write"},
        {"node":"write-base","symbol":"object","mode":"read"},
        {"node":"part","symbol":"object","mode":"read_write"},
        {"node":"read-base","symbol":"object","mode":"read"},
    ]);
    let path = if form == Array {
        json!([{"index":null}])
    } else {
        json!([{"field":name(form,index)}])
    };
    f["places"] = json!([{"id":"target","node":"part","root":{"symbol":"object"},"path":path,
        "mode":"value","access":"write","type":"scalar","escapes":false}]);
    doc
}
