use super::{
    Document, ExactValue, PureExpressions, Value, document, json, local_reference, node, number,
    profile, result, with_facts,
};
use crate::runtime_bounds::contracts::ExclusiveAlias;

fn typed(id: &str, kind: &str, ty: &str, children: &[&str]) -> Value {
    let mut n = node(id, kind, children);
    n["type"] = json!(ty);
    n
}

fn binding(id: &str, ty: &str) -> Value {
    let mut n = typed(id, "pattern_binding", ty, &[]);
    n["binding_mode"] = json!("value");
    n
}

fn nodes(replacement: i32) -> Value {
    let mut borrow = typed("borrow", "reference", "handle", &["source"]);
    borrow["modifiers"] = json!(["take-exclusive"]);
    let mut target = node("target", "operator", &["holder"]);
    target["operator"] = json!("indirect");
    json!([
        node("top.block", "block", &["body"]),
        node("body", "block", &["declare", "link", "statement", "result"]),
        node("declare", "local_declaration", &["slot", "initial"]),
        binding("slot", "scalar"),
        number("initial", 1),
        typed("link", "local_declaration", "handle", &["alias", "borrow"]),
        binding("alias", "handle"),
        borrow,
        node("source", "identifier", &[]),
        node("statement", "expression_statement", &["assign"]),
        typed(
            "assign",
            "assignment",
            "type:unit",
            &["target", "replacement"]
        ),
        target,
        typed("holder", "identifier", "handle", &[]),
        number("replacement", replacement),
        node("result", "identifier", &[]),
    ])
}

fn graph() -> Value {
    let path = [
        "in",
        "initial",
        "declare",
        "slot",
        "source",
        "borrow",
        "link",
        "alias",
        "replacement",
        "holder",
        "target",
        "assign",
        "statement",
        "result",
        "body",
        "top.block",
        "out",
    ];
    let edges:Vec<_>=path.windows(2).enumerate().map(|(n,step)|{
        json!({"id":format!("edge{n}"),"source":step[0],"target":step[1],"kind":"normal"})
    }).collect();
    json!({"entry":"in","exits":[{"id":"out","kind":"normal"}],"edges":edges})
}

fn evidence(f: &mut Value) {
    f["refs"] = json!([
        local_reference("source"),
        {"node":"holder","status":"resolved","target":{"kind":"symbol","id":"link-symbol"}},
        local_reference("result"),
    ]);
    f["places"] = json!([
        {"id":"loan","node":"source","root":{"symbol":"local"},"path":[],
         "mode":"exclusive","access":"read","type":"scalar","escapes":false},
        {"id":"store","node":"target","root":{"symbol":"link-symbol"},"path":[{"deref":true}],
         "mode":"value","access":"write","type":"scalar","escapes":true},
    ]);
    f["accesses"] = json!([
        {"node":"slot","symbol":"local","mode":"write"},
        {"node":"source","symbol":"local","mode":"read_write"},
        {"node":"alias","symbol":"link-symbol","mode":"write"},
        {"node":"holder","symbol":"link-symbol","mode":"read"},
        {"node":"target","symbol":"link-symbol","mode":"read_write"},
        {"node":"result","symbol":"local","mode":"read"},
    ]);
}

fn fixture(replacement: i32) -> Value {
    let mut doc = document(false);
    let unit = &mut doc["unit"];
    unit["types"].as_array_mut().unwrap().push(
        json!({"id":"handle","kind":"reference","spelling":"handle","target":"scalar","mode":"unique"}));
    let f = &mut unit["functions"][1];
    f["signature"]["parameters"] = json!([]);
    f["signature"]["result"] = json!("scalar");
    populate(f, replacement);
    doc
}

fn populate(f: &mut Value, replacement: i32) {
    f["symbols"].as_array_mut().unwrap().push(
        json!({"id":"link-symbol","node":"alias","name":"p","kind":"local","scope":"top",
        "mutable":false,"type":"handle"}),
    );
    f["nodes"] = nodes(replacement);
    graph_facts(f);
}

fn graph_facts(f: &mut Value) {
    f["cfg"] = graph();
    evidence(f);
}

fn roles(enabled: bool) -> PureExpressions {
    PureExpressions {
        local_bindings: true,
        mutable_locals: true,
        exclusive_alias: enabled.then(|| ExclusiveAlias {
            modifiers: Default::default(),
            reference_mode: "unique".into(),
            borrow_modifier: "take-exclusive".into(),
            dereference: "indirect".into(),
        }),
        ..profile()
    }
}

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    let parsed: Document = serde_json::from_value(doc).unwrap();
    let roles = roles(enabled);
    with_facts(&parsed, "top", |facts| {
        let want = expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
        assert_eq!(result(facts, &roles), want);
    });
}

fn reject(path: &str, bad: Value) {
    let mut doc = fixture(2);
    *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = bad;
    check(doc, true, None);
}

#[test]
fn an_exclusive_local_write_updates_the_original_binding() {
    check(fixture(2), true, Some(2));
    check(fixture(3), true, Some(3));
    check(fixture(2), false, None);
    let mut doc = fixture(2);
    for table in ["symbols", "places", "refs", "accesses"] {
        doc["unit"]["functions"][1][table]
            .as_array_mut()
            .unwrap()
            .reverse();
    }
    check(doc, true, Some(2));
}

#[test]
fn both_place_roots_and_the_exact_reference_boundary_are_required() {
    for (path, bad) in [
        ("/places/0/escapes", json!(true)),
        ("/places/0/escapes", Value::Null),
        ("/places/0/mode", json!("shared")),
        ("/places/0/root/symbol", json!("link-symbol")),
        ("/places/1/root/symbol", json!("local")),
        ("/places/1/escapes", json!(false)),
        ("/places/1/escapes", Value::Null),
        ("/places/1/type", json!("handle")),
        ("/places/1/path", json!([])),
        ("/places/1/path", json!([{"deref":true},{"deref":true}])),
        ("/places/1/path/0/deref", json!(false)),
        ("/places/1/id", json!("loan")),
    ] {
        reject(path, bad);
    }
}

#[test]
fn raw_or_ambiguous_handles_cannot_establish_alias_identity() {
    for (key, bad) in [
        ("kind", json!("pointer")),
        ("target", json!("type:unit")),
        ("mode", json!("shared")),
        ("mode", Value::Null),
    ] {
        let mut doc = fixture(2);
        doc["unit"]["types"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap()[key] = bad;
        check(doc, true, None);
    }
    let mut overloaded = fixture(2);
    overloaded["unit"]["functions"][1]["refs"][1]["dispatch"] = json!("overloaded");
    check(overloaded, true, None);
    for (path, bad) in [
        ("/refs/0/target/id", json!("link-symbol")),
        ("/refs/1/target/id", json!("local")),
        ("/refs/2/status", json!("unresolved")),
        ("/nodes/7/modifiers", json!([])),
        ("/nodes/11/operator", json!("other")),
        ("/symbols/1/mutable", json!(true)),
        ("/symbols/1/scope", json!("other")),
    ] {
        reject(path, bad);
    }
}

#[test]
fn unknown_work_and_incomplete_paths_are_not_exact() {
    check(fixture(128), true, None);
    for (path, bad) in [
        ("/nodes/4/value/value", json!("128")),
        ("/nodes/13/type", json!("handle")),
        ("/nodes/10/kind", json!("compound_assignment")),
        ("/accesses/1/mode", json!("read")),
        ("/accesses/4/symbol", json!("local")),
        ("/accesses/5/symbol", json!("link-symbol")),
        ("/cfg/edges/7/target", json!("holder")),
        ("/cfg/edges/8/kind", json!("false")),
        ("/cfg/exits/0/kind", json!("exception")),
    ] {
        reject(path, bad);
    }
}

#[test]
fn a_whole_local_loan_needs_one_owner_and_an_exact_borrow_site() {
    for (path, bad) in [
        ("/cfg/exits", json!([])),
        ("/nodes/1/type", json!("handle")),
        ("/nodes/2/kind", json!("block")),
        ("/nodes/5/type", json!("scalar")),
        ("/nodes/6/binding_mode", json!("shared")),
        ("/accesses/3/node", json!("absent")),
        ("/accesses/3/node", json!("replacement")),
        ("/places/0/access", json!("write")),
        ("/places/1/access", json!("read")),
    ] {
        reject(path, bad);
    }
    let mut projection = fixture(2);
    projection["unit"]["functions"][1]["nodes"][8]["member_index"] = json!(0);
    check(projection, true, None);
    let mut missing = fixture(2);
    missing["unit"]["functions"][1]["places"]
        .as_array_mut()
        .unwrap()
        .pop()
        .unwrap();
    check(missing, true, None);
}

fn loan_possible(edit: impl FnOnce(&mut Value)) -> bool {
    use crate::cpg::bounds::scalars::expressions::Evaluator;

    let mut doc = fixture(2);
    edit(&mut doc["unit"]["functions"][1]["symbols"]);
    let parsed: Document = serde_json::from_value(doc).unwrap();
    let mut available = false;
    with_facts(&parsed, "top", |facts| {
        let evaluator = Evaluator {
            facts,
            profile: &roles(true),
            locals: Default::default(),
            parameters: Default::default(),
        };
        let root = facts.body.root().unwrap();
        available = evaluator.alias_result(root, 32).is_some();
    });
    available
}

#[test]
fn the_loan_analysis_itself_rejects_missing_and_ambiguous_ownership() {
    // Exercise the proof independently of the quicker dispatcher guard.
    assert!(loan_possible(|_| {}));
    assert!(!loan_possible(|symbols| {
        symbols.as_array_mut().unwrap().pop().unwrap();
    }));
    for mutable in [true, false] {
        assert!(!loan_possible(|symbols| {
            for symbol in symbols.as_array_mut().unwrap() {
                symbol["mutable"] = json!(mutable);
            }
        }));
    }
}
