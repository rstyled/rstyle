//! What a body says about the calls that release its unnamed values.
use super::super::assignments::{path, released};
use super::super::{Value, find, json, target};

/// The source text of a node.
pub(super) fn text<'a>(source: &'a str, node: &Value) -> &'a str {
    let at = |side: &str| node["span"][side].as_u64().unwrap() as usize;
    &source[at("start")..at("end")]
}

fn unnamed(body: &Value, symbol: &Value) -> bool {
    let node = &symbol["node"];
    symbol["name"] == "_"
        && node.is_string()
        && find(&body["nodes"], "id", node)["kind"] != "pattern_wildcard"
}

/// The node that has this child.
fn above<'a>(body: &'a Value, child: &Value) -> &'a Value {
    let nodes = body["nodes"].as_array().unwrap().iter();
    let mut found = nodes.filter(|n| n["children"].as_array().unwrap().contains(child));
    let result = found.next().unwrap();
    assert!(found.next().is_none());
    result
}

/// The released place. A place in an unnamed value starts with the source text of the
/// expression that makes it.
fn receiver(source: &str, (unit, body): (&Value, &Value), call: &Value) -> String {
    let mut root = find(&body["nodes"], "id", &call["children"][1]);
    while let Some(base) = root["children"].get(0) {
        root = find(&body["nodes"], "id", base);
    }
    let symbol = find(&body["symbols"], "id", &target(body, root)["id"]);
    let place = released(unit, body, call);
    if !unnamed(body, symbol) {
        return place;
    }
    let made = find(&body["nodes"], "id", &symbol["node"]);
    format!("{}{}", text(source, made), place.strip_prefix('_').unwrap())
}

/// A call around an expression has its value, runs after it, and says which of its
/// children is the receiver. Returns the expression that a program wrote, and the call
/// as it would be anywhere else.
fn unwrapped<'a>(body: &'a Value, steps: &[&Value], call: &Value) -> (&'a Value, Value) {
    let [callee, inner, receiver] = call["children"].as_array().unwrap().as_slice() else {
        panic!("{call}");
    };
    let at = |id: &Value| steps.iter().position(|step| &step["id"] == id).unwrap();
    assert!(at(callee) < at(inner) && at(inner) < at(receiver) && at(receiver) < at(&call["id"]));
    let reference = find(&body["refs"], "node", &call["id"]);
    assert_eq!(reference["arguments"], json!([{}, {"position":0}]));
    let mut wrapped = find(&body["nodes"], "id", inner);
    assert_eq!(call["type"], wrapped["type"]);
    while wrapped["synthetic"] == true {
        wrapped = find(&body["nodes"], "id", &wrapped["children"][1]);
    }
    assert_eq!(call["provenance"]["call_site"], wrapped["span"]);
    let mut plain = call.clone();
    plain["children"] = json!([callee, receiver]);
    plain["type"] = json!("type:()");
    (wrapped, plain)
}

/// One release: `=` for the target of an assignment, `after` for a wrapped expression.
fn spelled(source: &str, (unit, body): (&Value, &Value), steps: &[&Value], call: &Value) -> String {
    if call["children"].as_array().unwrap().len() == 3 {
        let (wrapped, plain) = unwrapped(body, steps, call);
        let place = receiver(source, (unit, body), &plain);
        return format!("{place} after {}", text(source, wrapped));
    }
    assert_eq!(
        find(&body["refs"], "node", &call["id"]).get("arguments"),
        None
    );
    let place = receiver(source, (unit, body), call);
    let parent = above(body, &call["id"]);
    match parent["kind"].as_str() {
        Some("assignment") => format!("={place}"),
        _ => place,
    }
}

pub(super) fn schedule(
    source: &str,
    (unit, body): (&Value, &Value),
    returning: bool,
) -> Vec<String> {
    let steps = path(body, returning);
    let generated = |n: &&Value| n["original_kind"] == "scope_call";
    let calls = steps.iter().copied().filter(generated);
    let found: Vec<_> = calls
        .map(|call| spelled(source, (unit, body), &steps, call))
        .collect();
    let nodes = body["nodes"].as_array().unwrap();
    assert_eq!(nodes.iter().filter(generated).count(), found.len());
    found
}

/// The unnamed values as in `NAMELESS`, sorted by their text.
pub(super) fn nameless(source: &str, body: &Value) -> Vec<[String; 3]> {
    let symbols = body["symbols"].as_array().unwrap().iter();
    let mut found: Vec<_> = symbols
        .filter(|symbol| unnamed(body, symbol))
        .map(|symbol| {
            let made = find(&body["nodes"], "id", &symbol["node"]);
            let end = find(&body["nodes"], "id", &symbol["scope"]);
            assert_eq!(symbol["kind"], "local");
            assert_eq!(symbol["mutable"], false);
            assert_eq!(symbol["type"], made["type"]);
            assert_eq!(symbol.get("declared"), None);
            let accesses = body["accesses"].as_array().unwrap().iter();
            let own = accesses.filter(|a| a["symbol"] == symbol["id"]);
            let (written, used): (Vec<_>, Vec<_>) = own
                .filter(|a| a["mode"] != "read_write")
                .partition(|a| a["mode"] == "write");
            assert_eq!(written.len(), 1);
            assert_eq!(written[0]["node"], made["id"]);
            assert!(used.len() < 2);
            let user = used.first().map(|access| {
                let user = find(&body["nodes"], "id", &access["node"]);
                assert_eq!(above(body, &made["id"])["id"], user["id"]);
                user["kind"].as_str().unwrap()
            });
            let end = end["kind"].as_str().unwrap();
            [text(source, made), user.unwrap_or_default(), end].map(str::to_owned)
        })
        .collect();
    found.sort();
    found
}
