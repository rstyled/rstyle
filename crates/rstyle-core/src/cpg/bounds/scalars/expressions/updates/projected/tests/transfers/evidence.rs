use super::super::{evaluate, projected_profile};
use super::{fixture, verify};
use crate::cpg::bounds::scalars::expressions::Evaluator;
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use serde_json::{Value, json};

fn reject(edit: impl FnOnce(&mut Value)) {
    let mut doc = fixture(false);
    edit(&mut doc["unit"]["functions"][1]);
    verify(doc, true, false, None);
}

#[test]
fn a_transfer_requires_enabled_nonempty_observation_roles_and_bindings() {
    for key in [None, Some("   ".to_owned())] {
        let mut roles = projected_profile(true, false);
        roles
            .node_observations
            .as_mut()
            .unwrap()
            .assignment_transfers = key;
        evaluate(fixture(false), roles, None);
    }
    let mut roles = projected_profile(true, false);
    roles.local_bindings = false;
    evaluate(fixture(false), roles, None);
}

#[test]
fn unwrapping_the_assignment_frame_requires_remaining_depth() {
    let doc: Document = serde_json::from_value(fixture(false)).unwrap();
    let profile = projected_profile(true, false);
    with_facts(&doc, "top", |facts| {
        let evaluator = Evaluator {
            facts,
            profile: &profile,
            locals: Default::default(),
            parameters: Default::default(),
        };
        let root = facts.body.root().unwrap();
        assert!(evaluator.transferred_result(root, 32).is_some());
        assert!(evaluator.transferred_result(root, 0).is_none());
    });
}

#[test]
fn only_a_single_uninitialized_local_can_receive_the_direct_store() {
    for (path, bad) in [
        ("/nodes/0/children", json!([])),
        ("/nodes/0/children", json!(["effect", "result"])),
        ("/nodes/1/kind", json!("block")),
        ("/nodes/3/kind", json!("block")),
        ("/places/0/node", json!("result")),
        ("/accesses/3/node", json!("effect")),
    ] {
        reject(|f| *f.pointer_mut(path).unwrap() = bad);
    }
    reject(|f| {
        f["symbols"].as_array_mut().unwrap().pop().unwrap();
    });
    reject(|f| {
        f["cfg"]["exits"].as_array_mut().unwrap().push(json!({
            "id":"other", "kind":"normal"
        }));
    });
}

#[test]
fn lowering_must_preserve_each_statement_and_its_single_input() {
    for (path, bad) in [
        ("/nodes/4/children", json!(["lhs", "rhs"])),
        ("/nodes/15/span/end", json!(79)),
        ("/nodes/17/children", json!([])),
        ("/nodes/18/children", json!([])),
        ("/nodes/7/type", json!("index")),
        ("/nodes/13/type", json!("index")),
    ] {
        reject(|f| *f.pointer_mut(path).unwrap() = bad);
    }
    reject(|f| {
        f["nodes"][11]["kind"] = json!("block");
        f["nodes"][11]["value"] = Value::Null;
    });
    reject(|f| {
        // Moving the lowered read into a wildcard would silently discard work.
        f["nodes"][18]["children"] = json!([]);
        f["nodes"][7]["children"] = json!(["use"]);
    });
}

fn gap_change(key: &str, value: Value) -> Value {
    let mut doc = fixture(false);
    let types = doc["unit"]["types"].as_array_mut().unwrap();
    let gap = types.iter_mut().find(|ty| ty["id"] == "gap-type").unwrap();
    gap[key] = value;
    doc
}

#[test]
fn a_rest_marker_must_consume_exactly_the_remaining_fixed_elements() {
    verify(gap_change("fixed", json!(false)), true, false, None);
    let mut doc = gap_change("length", json!(1));
    let data = &mut doc["unit"]["functions"][1]["extensions"]["example:node-data"];
    data["assign"]["transfers"][2]["omitted"] = json!(["c"]);
    // The link and the shortened rest agree, but the final input is unaccounted for.
    verify(doc, true, false, None);
}
