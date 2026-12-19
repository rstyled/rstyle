//! Synthetic assignment plans supplement the source CFG without executing twice.

use super::{Value, captured_and_emitted, function, json, one_crate, parsed};

const CASES: &str = r#"
pub fn before() -> i32 { let a; [_,a,..]=[1,2,3,4]; a }
pub fn after() -> i32 { let a; [_,..,a]=[1,2,3,4]; a }
pub fn zero() -> i32 { let a; [_,..,a]=[1,2]; a }
pub fn tuple_gap() -> i32 { let a; (_,..,a)=(1,2,3,4); a }
pub fn indexed() -> i32 {
    let mut a=[0,0];
    let mut i=0;
    (a[{i=1;0}],a[i])=(1,2);
    a[1]
}
pub fn nested() -> i32 { let a; let b; (_, (a,b))=(1,(2,3)); a+b }
pub fn indirect(pair: (i32,i32)) -> i32 { let a; (_,a)=pair; a }
"#;

fn node<'a>(body: &'a Value, key: &Value) -> &'a Value {
    let mut matches = body["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["id"] == *key);
    let result = matches.next().unwrap();
    assert!(matches.next().is_none());
    result
}

fn assignment(body: &Value) -> &Value {
    body["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["kind"] == "assignment" && n["children"].as_array().unwrap().len() > 2)
        .unwrap()
}

fn links(body: &Value) -> &Value {
    let id = assignment(body)["id"].as_str().unwrap();
    &body["extensions"]["rust:node-observations"][id]["assignment_transfers"]
}

fn transfer(body: &Value, ordinal: usize, input: &Value, target: &Value) -> Value {
    let children = &assignment(body)["children"];
    let binding = &node(body, &children[2])["children"][ordinal];
    let statement = &children[3 + ordinal];
    let write = &node(body, statement)["children"][0];
    let read = &node(body, write)["children"][0];
    let symbol = body["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["node"] == *binding)
        .unwrap();
    let reference = body["refs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["node"] == *read)
        .unwrap();
    assert_eq!(reference["target"]["id"], symbol["id"]);
    assert_eq!(reference["status"], "resolved");
    json!({"input":input, "target":target, "binding":binding,
           "read":read, "assignment":write, "statement":statement})
}

fn check_omitted(body: &Value, marker: Option<usize>) {
    let children = &assignment(body)["children"];
    let lhs = node(body, &children[0])["children"].as_array().unwrap();
    let rhs = node(body, &children[1])["children"].as_array().unwrap();
    let rest = marker.map(|i| &lhs[i]);
    let discard = json!({"input":rhs[0], "discard":lhs[0]});
    let expected = if marker == Some(2) {
        let value = transfer(body, 0, &rhs[1], &lhs[1]);
        json!([discard, value, {"omitted":&rhs[2..], "rest":rest}])
    } else {
        let last = rhs.len() - 1;
        let value = transfer(body, 0, &rhs[last], lhs.last().unwrap());
        json!([discard, {"omitted":&rhs[1..last], "rest":rest}, value])
    };
    assert_eq!(links(body), &expected);
}

fn check_indexed(body: &Value) {
    let children = &assignment(body)["children"];
    let lhs = &node(body, &children[0])["children"];
    let rhs = &node(body, &children[1])["children"];
    let expected: Vec<_> = (0..2)
        .map(|i| transfer(body, i, &rhs[i], &lhs[i]))
        .collect();
    assert_eq!(links(body), &json!(expected));
    let mut cursor = &body["cfg"]["entry"];
    let edges = body["cfg"]["edges"].as_array().unwrap();
    let mut path = Vec::new();
    for _ in 0..edges.len() {
        let edge = edges.iter().find(|e| e["source"] == *cursor).unwrap();
        cursor = &edge["target"];
        path.push(cursor);
    }
    let at = |id: &Value| path.iter().position(|n| *n == id).unwrap();
    assert!(at(&children[1]) < at(&lhs[0]) && at(&lhs[0]) < at(&lhs[1]));
    for n in body["nodes"].as_array().unwrap() {
        if n["synthetic"] == true {
            assert!(!path.contains(&&n["id"]));
        }
    }
}

#[test]
fn preserve_compiler_links_across_capture_and_publication() {
    let dir = one_crate(CASES);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for docs in [parsed(&captured), parsed(&emitted)] {
        check_omitted(function(&docs, "before"), Some(2));
        check_omitted(function(&docs, "after"), Some(1));
        check_omitted(function(&docs, "zero"), Some(1));
        check_omitted(function(&docs, "tuple_gap"), None);
        check_indexed(function(&docs, "indexed"));
        for name in ["nested", "indirect"] {
            assert!(links(function(&docs, name)).is_null());
        }
    }
}
