//! A path can initialize a local between two reads, or overwrite every earlier writer.

use super::fixture::{PROFILE, example, node, observe, observe_with};
use crate::cpg::flow::Derived;
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn integer() -> Value {
    let mut f = example(true);
    f["signature"]["result"] = json!("byte");
    f["symbols"][1]["type"] = json!("byte");
    f["places"][0]["type"] = json!("byte");
    let nodes = f["nodes"].as_array_mut().unwrap();
    for index in [0, 1, 3, 4, 10, 11, 12] {
        nodes[index]["type"] = json!("byte");
    }
    nodes[3]["value"] = json!({"kind":"integer","value":"9"});
    nodes[12]["value"] = json!({"kind":"integer","value":"3"});
    nodes[1]["children"] = json!(["bind", "annotation", "seed"]);
    nodes.push(node("annotation", "type_annotation", &[], "byte"));
    f
}

fn observe_integer(f: Value) -> Derived {
    let policy = PROFILE
        .replace(
            r#"types = ["example:flag"]"#,
            r#"types = ["example:flag", "example:byte"]"#,
        )
        .replace(
            r#"{ kind = "bool" } }"#,
            r#"{ kind = "bool" }, "example:byte" = { kind="integer", bits=8, signed=false } }"#,
        );
    observe_with(f, &policy, |unit| {
        unit["definitions"][0]["callable"]["result"] = json!("byte");
        unit["types"].as_array_mut().unwrap().push(json!({
            "id":"byte","key":"example:byte","kind":"integer",
            "spelling":"byte","bits":8,"signed":false
        }));
    })
}

#[test]
fn an_annotation_is_inert_and_must_agree_with_the_initialized_binding() {
    let sample = integer();
    let facts = observe_integer(sample.clone());
    let read = &facts.local_initialization["read"];
    assert_eq!(read.initializer.as_deref(), Some("seed"));
    assert_eq!(
        read.before_read.writes,
        BTreeSet::from(["bind".into(), "target".into()])
    );
    assert!(!read.before_read.may_be_uninitialized);
    for (index, key, value) in [
        (13, "type", json!("flag")),
        (13, "synthetic", json!(true)),
        (3, "value", json!({"kind":"integer","value":"9x"})),
        (12, "value", json!({"kind":"bool","value":"true"})),
        (1, "children", json!(["bind", "seed", "annotation"])),
    ] {
        let mut f = sample.clone();
        f["nodes"][index][key] = value;
        assert!(
            observe_integer(f).local_initialization.is_empty(),
            "{index}"
        );
    }
}

fn add_read(f: &mut Value) {
    f["nodes"].as_array_mut().unwrap().extend([
        node("first", "identifier", &[], "flag"),
        node("discard", "expression_statement", &["first"], "unit"),
    ]);
    f["refs"].as_array_mut().unwrap().push(json!({
        "node":"first","status":"resolved","target":{"kind":"symbol","id":"local"}
    }));
    f["accesses"].as_array_mut().unwrap().push(json!({
        "node":"first","symbol":"local","mode":"read"
    }));
    f["nodes"][11]["children"] = json!(["decl", "discard", "join", "read"]);
    let edges = f["cfg"]["edges"].as_array_mut().unwrap();
    edges[2]["target"] = json!("first");
    edges.extend([
        json!({"id":"a","source":"first","kind":"normal","target":"discard"}),
        json!({"id":"b","source":"discard","kind":"normal","target":"test"}),
    ]);
}

#[test]
fn a_later_store_is_never_a_writer_of_an_earlier_read() {
    for seeded in [false, true] {
        let mut f = example(seeded);
        add_read(&mut f);
        let reads = observe(f, PROFILE).local_initialization;
        assert_eq!(reads.len(), 2);
        let first = &reads["first"];
        let last = &reads["read"];
        assert_eq!(first.before_read, first.after_binding);
        assert_eq!(first.before_read.may_be_uninitialized, !seeded);
        assert_eq!(last.before_read.may_be_uninitialized, !seeded);
        let mut writers = first.before_read.writes.clone();
        assert!(writers.insert("target".into()));
        assert_eq!(last.before_read.writes, writers);
    }
}

fn overwrite(f: &mut Value) {
    let mut last = node("last", "literal", &[], "flag");
    last["value"] = json!({"kind":"bool","value":"true"});
    f["nodes"].as_array_mut().unwrap().extend([
        last,
        node("final", "identifier", &[], "flag"),
        node("replace", "assignment", &["final", "last"], "unit"),
        node("again", "expression_statement", &["replace"], "unit"),
    ]);
    f["refs"].as_array_mut().unwrap().push(json!({
        "node":"final","status":"resolved","target":{"kind":"symbol","id":"local"}
    }));
    f["accesses"].as_array_mut().unwrap().push(json!({
        "node":"final","symbol":"local","mode":"write"
    }));
    let mut place = f["places"][0].clone();
    place["id"] = json!("replacement");
    place["node"] = json!("final");
    f["places"].as_array_mut().unwrap().push(place);
    f["nodes"][11]["children"] = json!(["decl", "join", "again", "read"]);
    let edges = f["cfg"]["edges"].as_array_mut().unwrap();
    edges[11]["target"] = json!("last");
    for (from, to) in [
        ("last", "final"),
        ("final", "replace"),
        ("replace", "again"),
        ("again", "read"),
    ] {
        edges.push(json!({"id":from,"source":from,"kind":"normal","target":to}));
    }
}

#[test]
fn a_whole_store_after_the_join_kills_both_the_seed_and_conditional_writer() {
    for seeded in [false, true] {
        let mut f = example(seeded);
        overwrite(&mut f);
        let result = observe(f.clone(), PROFILE);
        let read = &result.local_initialization["read"];
        assert_eq!(read.after_binding.may_be_uninitialized, !seeded);
        assert_eq!(read.before_read.writes, BTreeSet::from(["final".into()]));
        assert!(!read.before_read.may_be_uninitialized);
        f["places"][1]["id"] = json!("place");
        assert!(observe(f, PROFILE).local_initialization.is_empty());
    }
}
