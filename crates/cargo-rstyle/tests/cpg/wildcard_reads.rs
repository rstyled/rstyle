//! A direct wildcard keeps the name and its evaluation site without a value read.

use super::{Value, captured_and_emitted, function, one_crate, parsed};

const USES: &str = r#"
#![feature(never_type)]
pub fn read(x: !) -> ! { let _x = x; }
pub fn ignore(x: !) { let _ = x; }
pub fn discard(x: String) -> String { let _ = x; x }
pub fn reborrow(x: &mut u8) { let _: &u8 = x; }
pub fn annotated(x: u8) { let _: u8 = x; }
pub fn nested(x: u8) { let f = move || { let _: u8 = x; }; f(); }
pub fn bind(x: u8) { let _x = x; }
pub fn argument(x: u8) { let _ = std::hint::black_box(x); }
pub fn call() -> ! { let _ = std::process::abort(); }
"#;

fn has_successor(body: &Value, node: &Value) -> bool {
    body["cfg"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .any(|edge| edge["source"] == node["id"])
}

fn reads(body: &Value) -> Vec<bool> {
    let mut names = body["refs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["target"]["kind"] == "symbol")
        .collect::<Vec<_>>();
    let nodes = body["nodes"].as_array().unwrap();
    let sites = |item: &&Value| {
        nodes
            .iter()
            .find(|node| node["id"] == item["node"])
            .unwrap()
    };
    names.sort_by_key(|item| sites(item)["span"]["start"].as_u64());
    let accesses = body["accesses"].as_array().unwrap();
    names
        .iter()
        .map(|item| {
            accesses.iter().any(|access| {
                access["node"] == item["node"]
                    && access["symbol"] == item["target"]["id"]
                    && access["mode"] == "read"
            })
        })
        .collect()
}

fn assert_normal_edge(body: &Value, kind: &str, continued: bool) {
    let nodes = body["nodes"].as_array().unwrap();
    let site = nodes.iter().find(|node| node["kind"] == kind).unwrap();
    let edges = body["cfg"]["edges"].as_array().unwrap();
    assert!(edges.iter().any(|edge| edge["target"] == site["id"]));
    assert_eq!(has_successor(body, site), continued);
}

#[test]
fn wildcard_reads_distinguish_local_places_from_values() {
    let dir = one_crate(USES);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        let get = |name| function(&documents, name);
        assert_eq!(reads(get("read")), [true]);
        assert_eq!(reads(get("ignore")), [false]);
        assert_eq!(reads(get("reborrow")), [true]);
        assert_eq!(reads(get("annotated")), [false]);
        assert_eq!(reads(get("nested")), [false, true]);
        assert_eq!(reads(get("bind")), [true]);
        assert_eq!(reads(get("argument")), [true]);
        assert_eq!(reads(get("discard")), [false, true]);
        assert_normal_edge(get("read"), "identifier", false);
        assert_normal_edge(get("ignore"), "identifier", true);
        assert_normal_edge(get("call"), "call", false);
    }
}
