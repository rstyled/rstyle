//! Direct source evidence must survive both the syntax pass and the independent data check.

use super::super::agrees;
use super::fixture::{PROFILE, example, nested, observe, observe_with};
use serde_json::json;

#[test]
fn generated_binding_guard_target_or_read_cannot_stand_in_for_source() {
    let original = observe(example(true), PROFILE);
    assert_eq!(original.local_initialization.len(), 1);
    for slot in [0, 1, 2, 3, 4, 5, 10, 12] {
        for origin in ["desugaring", "macro_expansion", "analysis"] {
            let mut f = example(true);
            f["nodes"][slot]["provenance"]["origin"] = json!(origin);
            assert!(observe(f, PROFILE).local_initialization.is_empty());
        }
        let mut synthetic = example(true);
        synthetic["nodes"][slot]["synthetic"] = json!(true);
        let facts = observe(synthetic, PROFILE);
        assert_eq!(facts.data, original.data);
        assert!(facts.local_initialization.is_empty(), "node {slot}");
    }
}

#[test]
fn a_second_test_of_the_same_guard_is_not_an_independent_choice() {
    let mut f = nested();
    let run = |sample| {
        observe_with(sample, PROFILE, |unit| {
            unit["definitions"][0]["callable"]["parameters"] = json!(["flag", "flag"]);
        })
    };
    assert_eq!(run(f.clone()).local_initialization.len(), 1);
    let refs = f["refs"].as_array_mut().unwrap();
    let outer = refs.iter_mut().find(|r| r["node"] == "outer").unwrap();
    outer["target"]["id"] = json!("guard");
    let accesses = f["accesses"].as_array_mut().unwrap();
    let read = accesses.iter_mut().find(|a| a["node"] == "outer").unwrap();
    read["symbol"] = json!("guard");
    assert!(run(f).local_initialization.is_empty());
}

#[test]
fn one_access_and_one_store_place_are_required_per_target() {
    for (collection, index) in [("accesses", 2), ("places", 0)] {
        let mut f = example(true);
        let mut duplicate = f[collection][index].clone();
        if collection == "places" {
            duplicate["id"] = json!("another");
        }
        f[collection].as_array_mut().unwrap().push(duplicate);
        assert!(observe(f, PROFILE).local_initialization.is_empty());
    }
}

#[test]
fn the_independent_cross_check_rejects_an_approximate_duplicate_or_absent_writer() {
    let baseline = observe(example(false), PROFILE);
    let reads = &baseline.local_initialization;
    assert_eq!(reads.len(), 1);
    assert!(agrees(reads, &baseline));
    let mut broken = baseline.clone();
    let data = broken.data.as_mut().unwrap();
    let index = data.iter().position(|e| e.source == "bind").unwrap();
    let binding = data[index].clone();
    data.push(binding);
    assert!(!agrees(reads, &broken));

    let mut broken = baseline.clone();
    broken.data.as_mut().unwrap()[index].approximate = true;
    assert!(!agrees(reads, &broken));
    let mut broken = baseline.clone();
    broken.data.as_mut().unwrap().remove(index);
    assert!(!agrees(reads, &broken));
    broken.data = None;
    assert!(!agrees(reads, &broken));
}

#[test]
fn a_disconnected_node_or_component_makes_the_source_tree_incomplete() {
    use super::fixture::{PROFILE, example, node, observe};
    let initial = observe(example(true), PROFILE);
    assert_eq!(initial.local_initialization.len(), 1);
    for children in [vec![], vec!["extra"]] {
        let mut f = example(true);
        let extra = node("extra", "block", &children, "unit");
        f["nodes"].as_array_mut().unwrap().push(extra);
        let changed = observe(f, PROFILE);
        assert_eq!(changed.data, initial.data);
        assert!(changed.local_initialization.is_empty());
    }
}
