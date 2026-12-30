use super::fixtures::*;
use serde_json::{Value, json};

pub(super) fn block(flag: bool) -> Value {
    let mut nodes = local_nodes(&["declare", "closed", "result"], 2);
    let mut test = node("flag", "literal", BOOL, &[]);
    test["value"] = json!({"kind":"bool","value":flag.to_string()});
    nodes.extend([
        statement("closed", "scope"),
        label(
            node("scope", "block", UNIT, &["inc", "guarded", "after"]),
            "end",
        ),
        statement("guarded", "if"),
        node("if", "if", UNIT, &["flag", "then"]),
        test,
        coerce(node("then", "block", BOTTOM, &["leave"])),
        statement("leave", "stop"),
        label(node("stop", "break", BOTTOM, &[]), "end"),
        statement("after", "extra"),
        read("result"),
    ]);
    let paths: &[&[&str]] = &[
        &[
            "entry", "zero", "declare", "slot", "one", "first", "add", "inc", "flag",
        ],
        &[
            "if",
            "guarded",
            "amount",
            "second",
            "extra",
            "after",
            "scope",
            "closed",
            "result",
            "top.block",
            "exit",
        ],
    ];
    let links = [
        ("flag", "stop", "true", None),
        ("flag", "if", "false", None),
        ("stop", "scope", "break", None),
    ];
    document(nodes, paths, &links, &["result"])
}

pub(super) fn counted(limit: i32) -> Value {
    let mut nodes = local_nodes(&["declare", "outer"], 1);
    nodes.extend([
        node("outer", "loop", NUMBER, &["body"]),
        node("body", "block", UNIT, &["inc", "guarded", "extra"]),
        statement("guarded", "if"),
        node("if", "if", UNIT, &["test", "then"]),
        operator(node("test", "operator", BOOL, &["left", "limit"]), "eq"),
        read("left"),
        number("limit", limit),
        node("then", "block", UNIT, &["stop"]),
        coerce(node("stop", "break", BOTTOM, &["payload"])),
        operator(
            node("payload", "operator", NUMBER, &["inside", "bonus"]),
            "add",
        ),
        read("inside"),
        number("bonus", 1),
    ]);
    let paths: &[&[&str]] = &[
        &[
            "entry", "zero", "declare", "slot", "one", "first", "add", "inc", "left", "limit",
            "test",
        ],
        &["if", "guarded", "amount", "second", "extra", "body"],
        &["inside", "bonus", "payload", "stop"],
        &["outer", "top.block", "exit"],
    ];
    let links = [
        ("test", "inside", "true", None),
        ("test", "if", "false", None),
        ("body", "one", "normal", Some("back_edge")),
        ("stop", "outer", "break", Some("loop_exit")),
    ];
    document(nodes, paths, &links, &["left", "inside"])
}

pub(super) fn nested(outer: bool) -> Value {
    let mut nodes = vec![
        node("top.block", "block", NUMBER, &["outer"]),
        label(node("outer", "loop", NUMBER, &["body"]), "label"),
        node("body", "block", UNIT, &["nested", "last"]),
        statement("nested", "inner"),
        coerce(node("last", "break", BOTTOM, &["fallback"])),
        number("fallback", 5),
    ];
    if outer {
        nodes.extend([
            coerce(node("inner", "loop", BOTTOM, &["branch"])),
            node("branch", "block", UNIT, &["jump"]),
            label(coerce(node("jump", "break", BOTTOM, &["payload"])), "label"),
            number("payload", 3),
        ]);
        let paths: &[&[&str]] = &[
            &["entry", "payload", "jump"],
            &["outer", "top.block", "exit"],
        ];
        document(
            nodes,
            paths,
            &[("jump", "outer", "break", Some("loop_exit"))],
            &[],
        )
    } else {
        nodes.extend([
            node("inner", "loop", UNIT, &["branch"]),
            node("branch", "block", BOTTOM, &["leave"]),
            statement("leave", "jump"),
            node("jump", "break", BOTTOM, &[]),
        ]);
        let paths: &[&[&str]] = &[
            &["entry", "jump"],
            &["inner", "nested", "fallback", "last"],
            &["outer", "top.block", "exit"],
        ];
        let links = [
            ("jump", "inner", "break", Some("loop_exit")),
            ("last", "outer", "break", Some("loop_exit")),
        ];
        document(nodes, paths, &links, &[])
    }
}

fn suffix() -> Vec<Value> {
    let mut nodes = vec![
        node("scaffold", "block", UNIT, &["choice"]),
        node("choice", "if", UNIT, &["otherwise"]),
        coerce(node("otherwise", "block", BOTTOM, &["leave"])),
        statement("leave", "unused"),
        coerce(node("unused", "break", BOTTOM, &[])),
    ];
    for node in &mut nodes {
        node["synthetic"] = json!(true);
        node["provenance"] = json!({"origin":"desugaring","construct":"example:pretest"});
    }
    nodes
}

pub(super) fn pretest(restart: bool) -> Value {
    let mut nodes = local_nodes(&["declare", "closed", "result"], 4);
    nodes.extend([
        statement("closed", "outer"),
        label(
            node("outer", "while", UNIT, &["test", "body", "scaffold"]),
            "label",
        ),
        operator(node("test", "operator", BOOL, &["left", "limit"]), "lt"),
        read("left"),
        number("limit", 2),
        statement("nested", "inner"),
        node("branch", "block", BOTTOM, &["jump_stmt"]),
        statement("jump_stmt", "jump"),
        statement("after", "extra"),
        read("result"),
    ]);
    nodes.extend(suffix());
    let mut paths: Vec<&[&str]> = vec![
        &["entry", "zero", "declare", "slot", "left", "limit", "test"],
        &["one", "first", "add", "inc", "jump"],
        &["outer", "closed", "result", "top.block", "exit"],
    ];
    let mut links = vec![
        ("test", "one", "true", None),
        ("test", "outer", "false", Some("loop_exit")),
    ];
    if restart {
        nodes.extend([
            coerce(node("body", "block", BOTTOM, &["inc", "nested", "after"])),
            coerce(node("inner", "loop", BOTTOM, &["branch"])),
            label(node("jump", "continue", BOTTOM, &[]), "label"),
        ]);
        links.push(("jump", "left", "continue", Some("back_edge")));
    } else {
        nodes.extend([
            node("body", "block", UNIT, &["inc", "nested", "after"]),
            node("inner", "loop", UNIT, &["branch"]),
            node("jump", "break", BOTTOM, &[]),
        ]);
        paths.push(&[
            "inner", "nested", "amount", "second", "extra", "after", "body",
        ]);
        links.push(("jump", "inner", "break", Some("loop_exit")));
        links.push(("body", "left", "normal", Some("back_edge")));
    }
    document(nodes, &paths, &links, &["left", "result"])
}
