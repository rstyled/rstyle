mod borrowed;
mod fixtures;
mod indexed;
mod transfer_indices;
mod transfers;

use crate::cpg::bounds::scalars::expressions::{ExactValue, result, tests::profile};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::{ProjectedWrites, PureExpressions};
use fixtures::{Form::*, document};
use serde_json::{Value, json};

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    verify(doc, enabled, false, expected);
}

fn verify(doc: Value, enabled: bool, indexed_compound: bool, expected: Option<i32>) {
    evaluate(doc, projected_profile(enabled, indexed_compound), expected)
}

fn projected_profile(enabled: bool, indexed_compound: bool) -> PureExpressions {
    let mut roles = PureExpressions {
        local_bindings: true,
        node_observations: Some(super::super::super::observations::roles()),
        mutable_locals: true,
        inert_items: true,
        projected_writes: enabled.then(|| ProjectedWrites {
            indexed_compound,
            modifiers: Default::default(),
            identity: "example:identity".into(),
            declaration_kind: "shape".into(),
            disjoint_record: "product".into(),
            shared_field_read: None,
        }),
        ..profile()
    };
    roles.types.insert("example:index".into());
    roles.projections.extend([
        "array_index".to_owned(),
        "tuple_field".to_owned(),
        "record_field".to_owned(),
    ]);
    roles
}

fn evaluate(doc: Value, roles: PureExpressions, expected: Option<i32>) {
    let doc: Document = serde_json::from_value(doc).unwrap();
    with_facts(&doc, "top", |facts| {
        let want = expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
        assert_eq!(result(facts, &roles), want);
    });
}

#[test]
fn writes_replace_one_slot_and_preserve_its_neighbors() {
    for form in [Array, Tuple] {
        check(document(form, 0), true, Some(3));
        check(document(form, 1), true, Some(1));
        check(document(form, 0), false, None);
    }
    check(document(Array, 2), true, None);
    check(document(Tuple, 2), true, None);
}

#[test]
fn named_fields_use_identity_even_when_initializers_are_reversed() {
    check(document(Record, 0), true, Some(3));
    check(document(Record, 1), true, Some(2));
    check(document(Record, 0), false, None);
    for (field, value) in [
        ("destructor", json!(true)),
        (
            "extensions",
            json!({"example:identity":{"shape":"overlap"}}),
        ),
        ("extensions", json!({})),
    ] {
        let mut bad = document(Record, 0);
        bad["unit"]["definitions"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap()[field] = value;
        check(bad, true, None);
    }
}

#[test]
fn both_the_access_and_the_write_place_must_identify_the_same_slot() {
    for (form, path, bad) in [
        (Array, "/places/0/path/0/index", json!("read-index")),
        (Array, "/places/0/escapes", json!(true)),
        (Array, "/places/0/root/symbol", json!("other")),
        (Tuple, "/places/0/path/0/field", json!("1")),
        (Tuple, "/places/0/path", json!([{"deref":true}])),
        (Tuple, "/places/0/type", json!("index")),
        (Tuple, "/nodes/11/member", json!("1")),
        (Record, "/nodes/13/member_index", json!(1)),
        (Record, "/nodes/4/members", json!(["a", "a"])),
        (Record, "/accesses/2/mode", json!("write")),
        (Record, "/refs/1/status", json!("unresolved")),
        (Record, "/refs/0/target/id", json!("other")),
    ] {
        let mut doc = document(form, 0);
        *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = bad;
        check(doc, true, None);
    }
}

#[test]
fn every_initializer_and_runtime_step_needs_evidence() {
    for (path, bad) in [
        ("/nodes/6/value/value", json!("128")),
        ("/nodes/9/type", json!("index")),
        ("/nodes/14/type", json!("scalar")),
        ("/nodes/15/value/value", json!("2")),
        ("/symbols/0/mutable", json!(false)),
        ("/cfg/edges/4/target", json!("write-base")),
        ("/cfg/edges/0/kind", json!("true")),
        ("/cfg/edges/1/id", json!("edge0")),
        ("/cfg/exits/0/kind", json!("exception")),
        ("/nodes/8/kind", json!("compound_assignment")),
    ] {
        let mut doc = document(Array, 0);
        *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = bad;
        check(doc, true, None);
    }
    let mut doc = document(Array, 0);
    let product = doc["unit"]["types"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|t| t["id"] == "product")
        .unwrap();
    product["length"] = json!(3);
    check(doc, true, None);
}

mod guards;
