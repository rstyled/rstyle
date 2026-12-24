use super::fixture::{PROFILE, example, observe, observe_with, returning};
use serde_json::json;
use std::collections::BTreeSet;

#[test]
fn malformed_scalar_payloads_scopes_and_hidden_transfers_abstain() {
    for (at, key, added) in [
        ("/nodes/3/value", "items", json!([])),
        ("/nodes/3/value", "fields", json!([])),
        ("/nodes/12/value", "variant", json!("v")),
        ("/nodes/4", "value", json!({"kind":"bool","value":"false"})),
        ("/nodes/4", "adjustments", json!([{"kind":"borrow"}])),
        ("/nodes/0", "definition", json!("other")),
        (
            "/nodes/7",
            "adjustments",
            json!([{"kind":"example:never","target":"unit"}]),
        ),
        ("/nodes/11", "adjustments", json!([{"kind":"other"}])),
        ("/nodes/8", "modifiers", json!(["other"])),
        ("/places/0", "region", json!("conflict")),
        ("/symbols/1", "scope", json!("other")),
        ("/symbols/1", "node", json!("target")),
        ("/signature/parameters/0", "symbol", json!("local")),
        ("/signature/parameters/0", "position", json!(1)),
        ("/signature", "modifiers", json!(["other"])),
        ("/refs/0", "instance", json!("ambiguous")),
        ("/refs/1", "selected_arguments", json!(["flag"])),
    ] {
        let mut f = example(true);
        f.pointer_mut(at).unwrap()[key] = added;
        assert!(
            observe(f, PROFILE).local_initialization.is_empty(),
            "{at}/{key}"
        );
    }
}

#[test]
fn the_name_of_a_primitive_cannot_override_its_shape_or_signature() {
    for (at, key, added) in [
        ("/types/0", "bits", json!(32)),
        ("/types/0", "kind", json!("integer")),
        ("/types/0", "modifiers", json!(["other"])),
        ("/types/0", "key", json!("example:other")),
        ("/types/0", "target", json!("unit")),
        ("/types/0", "pointer_sized", json!(true)),
        ("/definitions/0", "scope", json!("library")),
        ("/definitions/0/callable", "parameters", json!([])),
        ("/definitions/0/callable", "result", json!("unit")),
    ] {
        let observed = observe_with(example(true), PROFILE, |unit| {
            unit.pointer_mut(at).unwrap()[key] = added;
        });
        assert!(observed.local_initialization.is_empty(), "{at}/{key}");
    }
}

#[test]
fn only_a_typed_return_arm_can_leave_before_the_join() {
    let facts = observe(returning(), PROFILE);
    let read = &facts.local_initialization["read"];
    assert_eq!(read.before_read.writes, BTreeSet::from(["target".into()]));
    assert!(!read.before_read.may_be_uninitialized);

    for change in [
        json!([]),
        json!([{"kind":"other","target":"unit"}]),
        json!([{"kind":"example:never","target":"flag"}]),
        json!([{"kind":"example:never","target":"unit","mode":"exclusive"}]),
    ] {
        let mut f = returning();
        f["nodes"].as_array_mut().unwrap().last_mut().unwrap()["adjustments"] = change;
        assert!(observe(f, PROFILE).local_initialization.is_empty());
    }
    let mut malformed = returning();
    let edges = malformed["cfg"]["edges"].as_array_mut().unwrap();
    edges.last_mut().unwrap()["kind"] = json!("normal");
    assert!(observe(malformed, PROFILE).local_initialization.is_empty());
}

fn shadowed() -> serde_json::Value {
    let mut f = example(true);
    f["nodes"][11]["children"] = json!(["decl", "join", "discard", "inner", "tail"]);
    let nodes = f["nodes"].as_array_mut().unwrap();
    for (index, id, children) in [
        (9, "discard", json!(["read"])),
        (1, "inner", json!(["new", "literal"])),
        (0, "new", json!([])),
        (12, "literal", json!([])),
        (10, "tail", json!([])),
    ] {
        let mut node = nodes[index].clone();
        node["id"] = json!(id);
        node["children"] = children;
        nodes.push(node);
    }
    let mut symbol = f["symbols"][1].clone();
    symbol["id"] = json!("shadow");
    symbol["node"] = json!("new");
    symbol["mutable"] = json!(false);
    f["symbols"].as_array_mut().unwrap().push(symbol);
    f["refs"].as_array_mut().unwrap().push(json!({
        "node":"tail","status":"resolved","target":{"kind":"symbol","id":"shadow"}
    }));
    f["accesses"].as_array_mut().unwrap().extend([
        json!({"node":"new","mode":"write","symbol":"shadow"}),
        json!({"node":"tail","mode":"read","symbol":"shadow"}),
    ]);
    let edges = f["cfg"]["edges"].as_array_mut().unwrap();
    edges[12]["target"] = json!("discard");
    let path = ["discard", "literal", "inner", "new", "tail", "root"];
    for pair in path.windows(2) {
        edges.push(json!({"id":pair[0],"kind":"normal","source":pair[0],"target":pair[1]}));
    }
    f
}

#[test]
fn a_second_declaration_with_the_same_name_has_separate_writers() {
    let mut f = shadowed();
    let result = observe(f.clone(), PROFILE);
    let reads = result.local_initialization;
    assert_eq!(reads.len(), 2);
    let first = &reads["read"];
    let second = &reads["tail"];
    assert_eq!(first.symbol, "local");
    assert_eq!(
        first.before_read.writes,
        BTreeSet::from(["bind".into(), "target".into()])
    );
    assert_eq!(second.symbol, "shadow");
    assert_eq!(second.declaration, "inner");
    assert_eq!(second.binding, "new");
    assert_eq!(second.initializer.as_deref(), Some("literal"));
    assert_eq!(second.before_read.writes, BTreeSet::from(["new".into()]));
    assert_eq!(second.after_binding, second.before_read);
    f["refs"][3]["target"]["id"] = json!("local");
    assert!(observe(f, PROFILE).local_initialization.is_empty());
}

#[test]
fn nested_returns_exclude_only_the_returning_path() {
    let sample = super::fixture::nested();
    let run = |f| {
        observe_with(f, PROFILE, |unit| {
            unit["definitions"][0]["callable"]["parameters"] = json!(["flag", "flag"]);
        })
    };
    let facts = run(sample.clone());
    let read = &facts.local_initialization["read"];
    assert_eq!(
        read.before_read.writes,
        BTreeSet::from(["bind".into(), "target".into()])
    );
    assert!(!read.before_read.may_be_uninitialized);

    let mut broken = sample;
    broken["cfg"]["edges"][16]["target"] = json!("outside");
    assert!(run(broken).local_initialization.is_empty());
}

#[test]
fn a_parameter_pattern_cannot_also_declare_a_body_local() {
    let mut f = example(true);
    f["signature"]["parameters"][0]["pattern"] = json!("argument");
    let direct = observe(f.clone(), PROFILE);
    assert_eq!(direct.local_initialization.len(), 1);
    for conflict in ["bind", ""] {
        f["signature"]["parameters"][0]["pattern"] = json!(conflict);
        let changed = observe(f.clone(), PROFILE);
        assert_eq!(direct.data, changed.data);
        assert!(changed.local_initialization.is_empty());
    }
}

#[test]
fn two_guard_arguments_cannot_share_a_single_pattern() {
    let run = |sample| {
        observe_with(sample, PROFILE, |unit| {
            unit["definitions"][0]["callable"]["parameters"] = json!(["flag", "flag"]);
        })
    };
    let mut f = super::fixture::nested();
    f["signature"]["parameters"][0]["pattern"] = json!("first");
    f["signature"]["parameters"][1]["pattern"] = json!("second");
    assert_eq!(run(f.clone()).local_initialization.len(), 1);
    f["signature"]["parameters"][1]["pattern"] = json!("first");
    assert!(run(f).local_initialization.is_empty());
}
