//! Independent branch edges include both the taken path and its alternative.
use super::super::fixtures::*;
use serde_json::{Value, json};

pub(super) const SUM: &str = "optional";

pub(super) fn binding(id: &str) -> Value {
    let mut n = node(id, "pattern_binding", NUMBER, &[]);
    n["binding_mode"] = json!("value");
    n
}

fn wrapper(id: &str, kind: &str, children: &[&str]) -> Value {
    let mut n = node(id, kind, UNIT, children);
    n["type"] = Value::Null;
    n
}

fn library(doc: &mut Value) {
    let unit = &mut doc["unit"];
    let definition = |id: &str, kind: &str, links: Value| {
        json!({
        "id":id,"name":"same","stable_identity":id,"kind":kind,"scope":"library","standard":true,
        "compilation":"source","extensions":{"example:links":links}})
    };
    unit["definitions"] = json!([
        definition("owner", "type", json!({})),
        definition("full", "variant", json!({"owner":"owner"})),
        definition("empty", "variant", json!({"owner":"owner"})),
        definition("create", "other", json!({"owner":"owner","variant":"full"})),
        definition(
            "absent",
            "other",
            json!({"owner":"owner","variant":"empty"})
        ),
    ]);
    unit["types"].as_array_mut().unwrap().extend([
        json!({"id":SUM,"kind":"sum","key":"example:sum","definition":"owner",
            "spelling":"container","arguments":[NUMBER]}),
        json!({"id":"factory","kind":"function","spelling":"make","definition":"create",
            "parameters":[NUMBER],"result":SUM}),
    ]);
}

pub(super) fn reference(f: &mut Value, site: &str, kind: &str, id: &str) {
    f["refs"]
        .as_array_mut()
        .unwrap()
        .push(json!({"node":site,"status":"resolved","target":{"kind":kind,"id":id}}));
}

fn call(f: &mut Value, name: &str, site: &str) {
    reference(f, name, "constructor", "create");
    f["refs"].as_array_mut().unwrap().push(
        json!({"node":site,"status":"resolved","dispatch":"static",
        "target":{"kind":"definition","id":"create"},"instance_arguments":[NUMBER],
        "calls_back":{"value":false,"reason":"construction"}}),
    );
}

pub(super) fn local(f: &mut Value, id: &str, mutable: bool, reads: &[&str]) {
    f["symbols"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":id,"name":id,"scope":"top","kind":"local",
        "node":id,"type":NUMBER,"mutable":mutable}));
    f["accesses"]
        .as_array_mut()
        .unwrap()
        .push(json!({"node":id,"symbol":id,"mode":"write"}));
    local_reads(f, id, reads);
}

fn local_reads(f: &mut Value, id: &str, reads: &[&str]) {
    for site in reads {
        reference(f, site, "symbol", id);
        f["accesses"]
            .as_array_mut()
            .unwrap()
            .push(json!({"node":site,"symbol":id,"mode":"read"}));
    }
}

fn setup_input(f: &mut Value, present: bool) {
    reference(f, "extract", "constructor", "create");
    if present {
        call(f, "make", "input");
    } else {
        reference(f, "input", "constructor", "absent");
    }
}

fn chain(present: bool, value: Value, check: &str) -> Vec<Value> {
    let mut nodes = vec![
        operator(node("chain", "operator", BOOL, &["test", check]), "and"),
        node("test", "pattern_condition", BOOL, &["extract", "input"]),
    ];
    nodes.extend(subject(present, value));
    nodes
}

fn subject(present: bool, value: Value) -> Vec<Value> {
    let mut nodes = vec![
        node("extract", "pattern_constructor", SUM, &["y"]),
        binding("y"),
    ];
    if present {
        nodes.extend([
            node("input", "call", SUM, &["make", "value"]),
            node("make", "identifier", "factory", &[]),
            value,
        ]);
    } else {
        nodes.push(node("input", "identifier", SUM, &[]));
    }
    nodes
}

fn selected_nodes(value: i32) -> Vec<Value> {
    let mut nodes = chain(true, number("value", value), "compare");
    nodes.extend([
        node("top.block", "block", NUMBER, &["choice"]),
        node(
            "choice",
            "match",
            NUMBER,
            &["subject", "candidate", "fallback"],
        ),
        node("subject", "call", SUM, &["constructor", "one"]),
        node("constructor", "identifier", "factory", &[]),
        number("one", 1),
        wrapper("candidate", "match_arm", &["outer", "guard", "sum"]),
        node("outer", "pattern_constructor", SUM, &["x"]),
        binding("x"),
        wrapper("guard", "match_guard", &["chain"]),
        operator(node("compare", "operator", BOOL, &["left", "right"]), "gt"),
        read("left"),
        read("right"),
        operator(node("sum", "operator", NUMBER, &["a", "b"]), "add"),
        read("a"),
        read("b"),
        wrapper("fallback", "match_arm", &["any", "miss"]),
        node("any", "pattern_wildcard", SUM, &[]),
        number("miss", 0),
    ]);
    nodes
}

pub(super) fn selected(value: i32) -> Value {
    let nodes = selected_nodes(value);
    let paths: &[&[&str]] = &[
        &["entry", "constructor", "one", "subject"],
        &["x", "outer", "make", "value", "input", "test"],
        &["y", "extract", "left", "right", "compare"],
        &["a", "b", "sum", "choice", "top.block", "exit"],
        &["any", "miss", "choice"],
    ];
    let links = [
        ("subject", "x", "case", None),
        ("subject", "any", "default", None),
        ("test", "y", "true", None),
        ("test", "any", "false", None),
        ("compare", "a", "true", None),
        ("compare", "any", "false", None),
    ];
    let mut doc = document(nodes, paths, &links, &[]);
    library(&mut doc);
    let f = &mut doc["unit"]["functions"][1];
    selected_calls(f);
    local(f, "x", false, &["right", "a"]);
    local(f, "y", false, &["left", "b"]);
    doc
}

fn selected_calls(f: &mut Value) {
    setup_input(f, true);
    call(f, "constructor", "subject");
    reference(f, "outer", "constructor", "create");
}

fn effects(nodes: &mut Vec<Value>, result: bool) {
    let mut test = node("flag", "literal", BOOL, &[]);
    test["value"] = json!({"kind":"bool","value":result.to_string()});
    nodes.extend([
        node("decl", "local_declaration", NUMBER, &["counter", "zero"]),
        binding("counter"),
        number("zero", 0),
        node("effects", "block", BOOL, &["write", "flag"]),
        statement("write", "add"),
        operator(
            node("add", "compound_assignment", UNIT, &["target", "amount"]),
            "add",
        ),
        read("target"),
        read("amount"),
        test,
        read("result"),
    ]);
}

pub(super) fn slots(doc: &mut Value, present: bool) {
    library(doc);
    let f = &mut doc["unit"]["functions"][1];
    setup_input(f, present);
    locals(f);
    target(f);
}

fn locals(f: &mut Value) {
    local(f, "y", false, &["amount"]);
    local(f, "counter", true, &["result"]);
}

fn target(f: &mut Value) {
    reference(f, "target", "symbol", "counter");
    f["accesses"]
        .as_array_mut()
        .unwrap()
        .push(json!({"node":"target","symbol":"counter","mode":"read_write"}));
    f["places"] = json!([{"id":"write-site","node":"target","root":{"symbol":"counter"},
        "type":NUMBER,"access":"write","mode":"value","path":[],"escapes":false}]);
}

fn fallback_nodes(present: bool) -> Vec<Value> {
    let mut nodes = chain(present, read("value"), "effects");
    effects(&mut nodes, false);
    nodes.extend([
        node("top.block", "block", NUMBER, &["decl", "choice"]),
        node(
            "choice",
            "match",
            NUMBER,
            &["subject", "candidate", "fallback"],
        ),
        number("subject", 1),
        wrapper("candidate", "match_arm", &["x", "guard", "hit"]),
        binding("x"),
        wrapper("guard", "match_guard", &["chain"]),
        number("hit", 0),
        wrapper("fallback", "match_arm", &["any", "result"]),
        node("any", "pattern_wildcard", NUMBER, &[]),
    ]);
    nodes
}

pub(super) fn fallthrough(present: bool) -> Value {
    let nodes = fallback_nodes(present);
    let mut paths: Vec<&[&str]> = vec![
        &["entry", "zero", "decl", "counter", "subject"],
        &[
            "y", "extract", "amount", "target", "add", "write", "flag", "effects",
        ],
        &["any", "result", "choice", "top.block", "exit"],
        &["hit", "choice"],
    ];
    paths.push(if present {
        &["x", "make", "value", "input", "test"]
    } else {
        &["x", "input", "test"]
    });
    let links = [
        ("subject", "x", "case", None),
        ("subject", "any", "default", None),
        ("test", "y", "true", None),
        ("test", "any", "false", None),
        ("effects", "hit", "true", None),
        ("effects", "any", "false", None),
    ];
    let mut doc = document(nodes, &paths, &links, &[]);
    slots(&mut doc, present);
    let f = &mut doc["unit"]["functions"][1];
    local(f, "x", false, if present { &["value"] } else { &[] });
    doc
}

fn conditional_nodes(present: bool, repeat: bool) -> Vec<Value> {
    let mut nodes = chain(present, number("value", 1), "effects");
    effects(&mut nodes, !repeat);
    nodes.extend([
        node(
            "top.block",
            "block",
            NUMBER,
            &["decl", "statement", "result"],
        ),
        statement("statement", "branch"),
        node(
            "branch",
            if repeat { "while" } else { "if" },
            UNIT,
            &["chain", "body"],
        ),
        node("body", "block", UNIT, &[]),
    ]);
    nodes
}

pub(super) fn conditional(present: bool, repeat: bool) -> Value {
    let nodes = conditional_nodes(present, repeat);
    let mut paths: Vec<&[&str]> = vec![
        &[
            "y", "extract", "amount", "target", "add", "write", "flag", "effects",
        ],
        &["branch", "statement", "result", "top.block", "exit"],
    ];
    paths.push(if present {
        &[
            "entry", "zero", "decl", "counter", "make", "value", "input", "test",
        ]
    } else {
        &["entry", "zero", "decl", "counter", "input", "test"]
    });
    let exit = repeat.then_some("loop_exit");
    let mut links = vec![
        ("test", "y", "true", None),
        ("test", "branch", "false", exit),
        ("effects", "body", "true", None),
        ("effects", "branch", "false", exit),
    ];
    if repeat {
        links.push((
            "body",
            if present { "make" } else { "input" },
            "normal",
            Some("back_edge"),
        ));
    } else {
        paths.push(&["body", "branch"]);
    }
    let mut doc = document(nodes, &paths, &links, &[]);
    slots(&mut doc, present);
    doc
}

fn repeating_nodes(limit: i32) -> Vec<Value> {
    let mut nodes = chain(true, number("value", 1), "positive");
    nodes[0]["children"] = json!(["first", "positive"]);
    nodes.extend([
        node(
            "top.block",
            "block",
            NUMBER,
            &["decl", "statement", "result"],
        ),
        node("decl", "local_declaration", NUMBER, &["counter", "zero"]),
        binding("counter"),
        number("zero", 0),
        statement("statement", "branch"),
        node("branch", "while", UNIT, &["chain", "body"]),
        operator(node("first", "operator", BOOL, &["bounded", "test"]), "and"),
        operator(
            node("bounded", "operator", BOOL, &["current", "limit"]),
            "lt",
        ),
        read("current"),
        number("limit", limit),
        operator(
            node("positive", "operator", BOOL, &["bound", "minimum"]),
            "gt",
        ),
        read("bound"),
        number("minimum", 0),
        node("body", "block", UNIT, &["write"]),
        statement("write", "add"),
        operator(
            node("add", "compound_assignment", UNIT, &["target", "amount"]),
            "add",
        ),
        read("target"),
        read("amount"),
        read("result"),
    ]);
    nodes
}

pub(super) fn repeating(limit: i32) -> Value {
    let nodes = repeating_nodes(limit);
    let paths: &[&[&str]] = &[
        &[
            "entry", "zero", "decl", "counter", "current", "limit", "bounded",
        ],
        &["make", "value", "input", "test"],
        &["y", "extract", "bound", "minimum", "positive"],
        &["amount", "target", "add", "write", "body"],
        &["branch", "statement", "result", "top.block", "exit"],
    ];
    let links = [
        ("bounded", "make", "true", None),
        ("test", "y", "true", None),
        ("positive", "amount", "true", None),
        ("bounded", "branch", "false", Some("loop_exit")),
        ("test", "branch", "false", Some("loop_exit")),
        ("positive", "branch", "false", Some("loop_exit")),
        ("body", "current", "normal", Some("back_edge")),
    ];
    let mut doc = document(nodes, paths, &links, &[]);
    slots(&mut doc, true);
    let f = &mut doc["unit"]["functions"][1];
    local_reads(f, "y", &["bound"]);
    local_reads(f, "counter", &["current"]);
    doc
}

pub(super) fn declaration(present: bool) -> Value {
    let mut nodes = subject(present, number("value", 4));
    nodes.extend([
        node("top.block", "block", NUMBER, &["decl", "result"]),
        node(
            "decl",
            "local_declaration",
            SUM,
            &["extract", "input", "fallback"],
        ),
        node("fallback", "block", BOTTOM, &["leave"]),
        node("leave", "return", BOTTOM, &["miss"]),
        number("miss", 7),
        read("result"),
    ]);
    let prefix: &[&str] = if present {
        &["entry", "make", "value", "input", "decl"]
    } else {
        &["entry", "input", "decl"]
    };
    let paths: &[&[&str]] = &[
        prefix,
        &["y", "extract", "result", "top.block", "exit"],
        &["miss", "leave"],
    ];
    let links = [
        ("decl", "y", "true", None),
        ("decl", "miss", "false", None),
        ("leave", "exit", "return", None),
    ];
    let mut doc = document(nodes, paths, &links, &[]);
    library(&mut doc);
    let f = &mut doc["unit"]["functions"][1];
    setup_input(f, present);
    local(f, "y", false, &["result"]);
    doc
}
