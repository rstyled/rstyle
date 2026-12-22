//! Minimal typed calls on a neutral family of standard library records.

use super::super::super::tests::expression;
use serde_json::{Value, json};

fn definition(id: &str, kind: &str, name: &str) -> Value {
    json!({"id":id,"kind":kind,"name":name,"stable_identity":format!("base::{name}"),
        "scope":"library","standard":true,"compilation":"base"})
}

fn definitions(form: &str, ends: usize) -> Value {
    let (owner, kind) = if form == "All" {
        ("Bounds", "trait")
    } else {
        (form, "other")
    };
    let mut method = definition("test", "method", &format!("{owner}::test"));
    method["owner"] = json!("implementation");
    method["operation"] = json!(format!("sample:{owner}.test"));
    method["callable"] = json!({
        "generics":1,"parameters":["borrow-input"],"result":"flag",
        "receiver":"borrow-owner","modifiers":["pure"]
    });
    if form != "All" {
        method["callable"]["owner_type"] = json!("generic");
    }
    let mut defs = vec![
        definition("nominal", "type", form),
        definition("implementation", kind, owner),
        method,
    ];
    if form == "Closed" {
        let mut ctor = definition("start", "function", "Closed::start");
        ctor["owner"] = json!("implementation");
        ctor["operation"] = json!("sample:Closed.start");
        ctor["callable"] = json!({
            "generics":0,"parameters":vec!["item"; ends],"result":"generic",
            "owner_type":"generic","modifiers":["pure"]
        });
        defs.push(ctor);
    }
    Value::Array(defs)
}

fn record(form: &str, ends: &[(&str, u128)], id: &str, element: &str) -> Value {
    let mut ty = json!({"id":id,"kind":"record","spelling":form,"definition":"nominal",
        "key":format!("sample:{form}"),"arguments":[element]});
    if form == "All" {
        ty["arguments"] = json!([]);
    }
    if id == "range" && matches!(form, "All" | "Through") {
        ty["modifiers"] = json!(["sealed"]);
    }
    if matches!(form, "Window" | "Head" | "Tail" | "Through") {
        let fields = ends
            .iter()
            .map(|(name, _)| json!({"name":name,"type":element}));
        ty["fields"] = Value::Array(fields.collect());
    }
    ty
}

fn loan(id: &str, target: &str) -> Value {
    json!({"id":id,"kind":"reference","mode":"shared","spelling":"borrow","target":target})
}

fn types(form: &str, ends: &[(&str, u128)]) -> Value {
    let full = form == "All";
    let mut types = vec![
        record(form, ends, "range", "byte"),
        json!({"id":"flag","kind":"bool","spelling":"flag","key":"sample:flag"}),
        json!({"id":"byte","kind":"integer","spelling":"byte","key":"sample:byte","bits":8,"signed":false}),
        json!({"id":"item","kind":"parameter","spelling":"T","index":0}),
        json!({"id":"input","kind":"parameter","spelling":"U","index":if full {2} else {1}}),
        loan("borrow-range", "range"),
        loan("borrow-byte", "byte"),
        loan("borrow-input", "input"),
        loan("borrow-owner", if full { "item" } else { "generic" }),
    ];
    if !full {
        types.push(record(form, ends, "generic", "item"));
    }
    if form == "Closed" {
        types.push(json!({"id":"factory","kind":"function","spelling":"start",
            "definition":"start","parameters":vec!["byte"; ends.len()],"result":"range"}));
    }
    Value::Array(types)
}

fn references(form: &str) -> Value {
    let callbacks = json!({"value":false,"reason":"primitive comparison"});
    let mut method = json!({
        "node":"call","status":"resolved","dispatch":"method","calls_back":callbacks,
        "target":{"kind":"definition","id":"test"},"instance_arguments":["byte","byte"],
        "signature":{"parameters":["borrow-range","borrow-byte"],"result":"flag"}
    });
    if form == "All" {
        method["instance_arguments"] = json!(["range", "byte", "byte"]);
        method["selected_arguments"] = method["instance_arguments"].clone();
        method["selected"] = method["target"].clone();
    }
    let mut refs = vec![method];
    if form == "Closed" {
        let target = json!({"kind":"definition","id":"start"});
        refs.push(json!({"node":"factory","status":"resolved","target":target}));
        refs.push(
            json!({"node":"interval","status":"resolved","dispatch":"static",
            "target":target,"calls_back":callbacks,"instance_arguments":["byte"]}),
        );
    }
    Value::Array(refs)
}

fn node(id: &str, kind: &str, ty: &str, children: &[&str]) -> Value {
    json!({"id":id,"kind":kind,"children":children,"type":ty,
        "original_kind":kind,"provenance":{"origin":"source"}})
}

pub(super) fn number(id: &str, n: u128) -> Value {
    let mut literal = node(id, "literal", "byte", &[]);
    literal["value"] = json!({"kind":"integer","value":n.to_string()});
    literal
}

fn nodes(form: &str, ends: &[(&str, u128)], point: u128) -> Value {
    let keys: Vec<_> = ends.iter().map(|&(key, _)| key).collect();
    let mut receiver = node("interval", "record_construction", "range", &keys);
    receiver["members"] = json!(keys);
    if form == "Closed" {
        let children: Vec<_> = std::iter::once("factory").chain(keys).collect();
        receiver = node("interval", "call", "range", &children);
    }
    receiver["adjustments"] = json!([{"kind":"auto_ref","target":"borrow-range","mode":"shared"}]);
    let mut argument = node("loan", "reference", "borrow-byte", &["point"]);
    argument["adjustments"] = json!([
        {"kind":"auto_deref","target":"byte"},
        {"kind":"auto_ref","target":"borrow-byte","mode":"shared"}
    ]);
    let mut nodes = vec![
        node("top.block", "block", "flag", &["call"]),
        node("call", "call", "flag", &["interval", "loan"]),
        receiver,
        argument,
        number("point", point),
    ];
    nodes.extend(ends.iter().map(|&(id, n)| number(id, n)));
    if form == "Closed" {
        nodes.push(node("factory", "identifier", "factory", &[]));
    }
    Value::Array(nodes)
}

pub(super) fn call(form: &str, ends: &[(&str, u128)], point: u128) -> Value {
    let mut doc = expression("add", 0, 0);
    doc["producer"] = json!({"name":"example","version":"1","namespace":"sample"});
    let unit = &mut doc["unit"];
    unit["language"] = json!({"name":"sample","version":"1"});
    unit["definitions"] = definitions(form, ends.len());
    unit["types"] = types(form, ends);
    let f = &mut unit["functions"][1];
    f["signature"]["result"] = json!("flag");
    f["nodes"] = nodes(form, ends, point);
    f["refs"] = references(form);
    doc
}
