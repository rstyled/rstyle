//! A made-up language: nothing here comes from a real frontend.
use super::*;
use crate::cpg::model::Document;
use serde_json::{Value, json};

fn profile() -> Profile {
    let producer = json!({"name": "sample", "versions": ["1"]});
    serde_json::from_value(
        json!({"producer": producer, "shared_write": ["sample:slot"],
                                  "section": "sample:placed"}),
    )
    .unwrap()
}

fn span() -> Value {
    json!({"file": "f", "start": 0, "end": 1})
}

fn types() -> Value {
    json!([
        {"id": "byte", "kind": "integer", "spelling": "byte", "bits": 8, "signed": false},
        {"id": "slot", "kind": "record", "spelling": "slot", "key": "sample:slot"},
        {"id": "sealed", "kind": "record", "spelling": "sealed"},
        {"id": "to-slot", "kind": "reference", "spelling": "to-slot", "target": "slot"},
        {"id": "wrap", "kind": "record", "spelling": "wrap", "fields": [
            {"name": "a", "type": "byte"}, {"name": "b", "type": "row"}]},
        {"id": "row", "kind": "sequence", "spelling": "row", "element": "slot", "fixed": true, "length": 2},
        {"id": "many", "kind": "sequence", "spelling": "many", "element": "byte"},
        {"id": "mixed", "kind": "tuple", "spelling": "mixed", "items": ["sealed", "slot"]},
        {"id": "half", "kind": "tuple", "spelling": "half", "items": ["byte", "sealed"]},
        {"id": "pair", "kind": "tuple", "spelling": "pair", "items": ["byte", "to-slot"]},
        {"id": "loop", "kind": "record", "spelling": "loop", "fields": [{"name": "next", "type": "loop"}]},
        {"id": "sum", "kind": "sum", "spelling": "sum"},
    ])
}

/// A body that names the static twice, each time as a value of type `ty`.
fn body(ty: &str) -> Value {
    let node = |id: &str| {
        json!({"id": id, "kind": "identifier", "original_kind": "name",
        "children": [], "type": ty, "span": span(), "provenance": {"origin": "source"}})
    };
    let named = |node: &str| {
        json!({"node": node, "status": "resolved",
        "target": {"kind": "definition", "id": "store"}})
    };
    json!({
        "id": "fn", "definition": "body", "name": "body", "span": span(), "root": "n",
        "signature": {"span": span(), "parameters": [], "result": "byte", "generics": [],
                      "lifetimes": [], "outlives": [], "modifiers": []},
        "nodes": [node("n"), node("m")],
        "cfg": {"entry": "in", "exits": [], "edges": []},
        "symbols": [], "accesses": [], "places": [], "values": [],
        "refs": [named("n"), named("m")],
    })
}

/// One body that refers to one static of type `ty`.
fn document(ty: &str) -> Value {
    let declared = |id: &str, kind: &str| {
        json!({"id": id, "kind": kind, "name": id,
        "stable_identity": id, "scope": "unit", "modifiers": []})
    };
    let covered = json!({"status": "supported", "description": "test"});
    let unit = json!({
        "id": "u", "language": {"name": "sample", "version": "1"},
        "toolchain": {"name": "sample", "version": "1"},
        "target": {"triple": "example", "pointer_width": 64}, "configuration": [],
        "semantics": {"integer_overflow": "checked", "exceptions": "none"},
        "files": [], "namespaces": [], "imports": [], "values": [], "instances": [],
        "definitions": [declared("store", "static"), declared("body", "function")],
        "types": types(), "functions": [body(ty)],
    });
    json!({
        "schema_version": "0.1.0", "profile": {"id": "compat.cpg", "version": "0.1.0"},
        "layout": "bundled", "document": "unit",
        "producer": {"name": "sample", "version": "1", "namespace": "sample"},
        "coverage": {"capabilities": {"mutability": covered, "resolution": covered, "types": covered}, "layers": {}},
        "unit": unit,
    })
}

fn inspect(document: Value) -> Vec<Demand> {
    let doc: Document = serde_json::from_value(document).unwrap();
    let unit = doc.unit.as_ref().unwrap();
    let profile = profile();
    Query::new(unit, &doc.coverage, &profile).inspect(&unit.functions.as_ref().unwrap()[0])
}

fn need(document: Value) -> Need {
    let [row] = inspect(document).try_into().unwrap();
    assert_eq!(row.identity, "store");
    row.need
}

fn shared(path: &[&str]) -> Need {
    Need::Write(Basis::Shared {
        path: path.iter().map(|p| (*p).into()).collect(),
        key: "sample:slot".into(),
    })
}

#[test]
fn closed_values_and_addresses_need_nothing() {
    for ty in ["byte", "to-slot", "pair"] {
        assert_eq!(need(document(ty)), Need::None, "{ty}");
    }
}

#[test]
fn inline_slots_need_write_and_say_where() {
    assert_eq!(need(document("slot")), shared(&[]));
    assert_eq!(need(document("wrap")), shared(&["b", "[]"]));
    assert_eq!(
        need(document("mixed")),
        shared(&["1"]),
        "an unread member does not hide it"
    );
}

#[test]
fn a_declared_static_needs_write_whatever_it_holds() {
    for ty in ["byte", "sealed", "slot"] {
        let mut doc = document(ty);
        doc["unit"]["definitions"][0]["modifiers"] = json!(["mutable"]);
        assert_eq!(need(doc), Need::Write(Basis::Declared), "{ty}");
    }
}

#[test]
fn unread_types_are_unknown_not_unchanging() {
    for ty in ["sealed", "half", "many", "sum", "loop", "absent"] {
        assert!(matches!(need(document(ty)), Need::Unknown(_)), "{ty}");
    }
}

#[test]
fn missing_type_or_two_types_are_unknown() {
    let mut doc = document("byte");
    doc["unit"]["functions"][0]["nodes"][0]
        .as_object_mut()
        .unwrap()
        .remove("type");
    assert_eq!(need(doc), Need::Unknown("type".into()));
    let mut doc = document("byte");
    doc["unit"]["functions"][0]["nodes"][1]["type"] = json!("slot");
    assert_eq!(need(doc), Need::Unknown("type".into()));
}

#[test]
fn undeclared_coverage_is_unknown() {
    for key in ["mutability", "resolution", "types"] {
        let mut doc = document("byte");
        doc["coverage"]["capabilities"][key]["status"] = json!("unsupported");
        assert_eq!(need(doc), Need::Unknown(format!("coverage: {key}")));
        let mut doc = document("byte");
        doc["coverage"]["capabilities"]
            .as_object_mut()
            .unwrap()
            .remove(key);
        assert_eq!(need(doc), Need::Unknown(format!("coverage: {key}")));
    }
}

#[test]
fn a_section_is_reported_and_never_changes_the_need() {
    for (name, ty, expected) in [
        (".fixed", "slot", shared(&[])),
        (".writable", "byte", Need::None),
    ] {
        let mut doc = document(ty);
        doc["unit"]["definitions"][0]["extensions"] = json!({"sample:placed": name});
        let rows = inspect(doc);
        assert_eq!(
            (rows[0].section.as_deref(), &rows[0].need),
            (Some(name), &expected)
        );
    }
    assert_eq!(inspect(document("byte"))[0].section, None);
}

#[test]
fn an_unreadable_section_is_unknown() {
    for value in [json!(3), json!(""), json!(null)] {
        let mut doc = document("byte");
        doc["unit"]["definitions"][0]["extensions"] = json!({"sample:placed": value});
        assert_eq!(need(doc), Need::Unknown("section".into()));
    }
}

#[test]
fn placed_code_needs_execute() {
    let mut doc = document("byte");
    doc["unit"]["definitions"][1]["extensions"] = json!({"sample:placed": ".code"});
    let rows = inspect(doc);
    assert_eq!((rows.len(), &rows[0].need), (2, &Need::Execute));
    assert_eq!(rows[0].section.as_deref(), Some(".code"));
}

#[test]
fn other_definitions_are_not_storage() {
    let mut doc = document("byte");
    doc["unit"]["definitions"][0]["kind"] = json!("constant");
    assert!(inspect(doc).is_empty());
}

/// `document`, with these types beside its own.
fn with_types(ty: &str, extra: impl IntoIterator<Item = Value>) -> Value {
    let mut doc = document(ty);
    doc["unit"]["types"].as_array_mut().unwrap().extend(extra);
    doc
}

/// Types `s1` to `s<levels>`, each storing the one before it twice, and `s1` storing `bottom`.
fn doubled(levels: usize, bottom: &str) -> Vec<Value> {
    let below = |level: usize| match level {
        1 => bottom.to_owned(),
        _ => format!("s{}", level - 1),
    };
    let record = |level: usize| {
        json!({"id": format!("s{level}"), "kind": "record", "spelling": "s", "fields": [
            {"name": "l", "type": below(level)}, {"name": "r", "type": below(level)}]})
    };
    (1..=levels).map(record).collect()
}

/// A walk of every path would take 2^200 steps for each of these.
#[test]
fn a_deep_shared_shape_is_read_once_for_each_type() {
    let deep = |bottom: &str| need(with_types("s200", doubled(200, bottom)));
    assert_eq!(deep("byte"), Need::None);
    assert_eq!(deep("slot"), shared(&["l"; 200]));
    assert_eq!(deep("sealed"), Need::Unknown("type: sealed".into()));
}

#[test]
fn a_shared_shape_does_not_hide_what_follows_it() {
    let top = |last: &str| {
        let items = json!(["s200", "s200", last]);
        json!({"id": "top", "kind": "tuple", "spelling": "top", "items": items})
    };
    let read = |bottom: &str, last: &str| {
        let types = doubled(200, bottom).into_iter().chain([top(last)]);
        need(with_types("top", types))
    };
    assert_eq!(read("byte", "wrap"), shared(&["2", "b", "[]"]));
    assert_eq!(read("sealed", "slot"), shared(&["2"]));
    assert_eq!(read("byte", "sum"), Need::Unknown("type: sum".into()));
}

#[test]
fn a_type_met_again_gives_the_first_path_to_what_it_holds() {
    let record = |id: &str, fields: Value| json!({"id": id, "kind": "record", "spelling": id, "fields": fields});
    let types = [
        record("held", json!([{"name": "x", "type": "slot"}])),
        record(
            "near",
            json!([{"name": "far", "type": "deep"}, {"name": "h", "type": "held"}]),
        ),
        record(
            "deep",
            json!([{"name": "n", "type": "byte"}, {"name": "h", "type": "held"}]),
        ),
    ];
    assert_eq!(need(with_types("near", types)), shared(&["far", "h", "x"]));
}

/// Nesting has no limit of its own, and the reading doesn't use the stack for it.
#[test]
fn a_long_chain_is_read_to_its_end() {
    let chain = |bottom: &str| {
        let link = |i: usize| {
            let below = match i {
                0 => bottom.to_owned(),
                _ => format!("c{}", i - 1),
            };
            json!({"id": format!("c{i}"), "kind": "tuple", "spelling": "c", "items": [below]})
        };
        need(with_types("c9999", (0..10_000).map(link)))
    };
    assert_eq!(chain("byte"), Need::None);
    assert_eq!(chain("sum"), Need::Unknown("type: sum".into()));
    assert_eq!(chain("slot"), shared(&["0"; 10_000]));
}

#[test]
fn a_type_that_stores_itself_is_unknown_unless_it_holds_a_slot() {
    let ring = |last: &str| {
        let record = |id: &str, next: &str, other: &str| {
            json!({"id": id, "kind": "record", "spelling": id, "fields": [
                {"name": "next", "type": next}, {"name": "other", "type": other}]})
        };
        [record("a", "b", "byte"), record("b", "a", last)]
    };
    assert_eq!(
        need(with_types("a", ring("byte"))),
        Need::Unknown("type: a".into())
    );
    assert_eq!(
        need(with_types("b", ring("byte"))),
        Need::Unknown("type: b".into())
    );
    assert_eq!(
        need(with_types("a", ring("slot"))),
        shared(&["next", "other"])
    );
}

#[test]
fn an_unresolved_reference_is_unknown() {
    for (at, status) in [(0, "dependent"), (1, "unresolved")] {
        let mut doc = document("byte");
        doc["unit"]["definitions"][0]["modifiers"] = json!(["mutable"]);
        doc["unit"]["functions"][0]["refs"][at]["status"] = json!(status);
        assert_eq!(need(doc), Need::Unknown("reference".into()), "{status}");
    }
}

/// Sets what the document, and then its function, declares of `key`.
fn declare(doc: &mut Value, key: &str, document: &str, function: &str) {
    let said = |status: &str| json!({"status": status, "description": "test"});
    doc["coverage"]["capabilities"][key] = said(document);
    doc["unit"]["functions"][0]["coverage"] = json!({"capabilities": {key: said(function)}});
}

#[test]
fn what_a_function_declares_wins_over_its_document() {
    for key in READ {
        let mut doc = document("byte");
        declare(&mut doc, key, "supported", "unsupported");
        assert_eq!(need(doc), Need::Unknown(format!("coverage: {key}")));
        let mut doc = document("byte");
        declare(&mut doc, key, "unsupported", "approximated");
        assert_eq!(need(doc), Need::None, "{key}");
    }
    let mut doc = document("byte");
    declare(&mut doc, "effects", "supported", "unsupported");
    assert_eq!(need(doc), Need::None, "no answer reads it");
}

#[test]
fn placed_code_is_unknown_where_its_body_is_not_covered() {
    for key in READ {
        let mut doc = document("byte");
        doc["unit"]["definitions"][1]["extensions"] = json!({"sample:placed": ".code"});
        let expected = Need::Unknown(format!("coverage: {key}"));
        let mut own = doc.clone();
        declare(&mut own, key, "supported", "unknown");
        doc["coverage"]["capabilities"][key]["status"] = json!("unsupported");
        for doc in [doc, own] {
            let rows = inspect(doc);
            assert_eq!([&rows[0].need, &rows[1].need], [&expected, &expected]);
            assert_eq!(rows[0].section.as_deref(), Some(".code"));
        }
    }
}
