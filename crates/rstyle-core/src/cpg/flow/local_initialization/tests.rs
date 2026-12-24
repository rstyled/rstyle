mod adversarial;
mod evidence;
mod fixture;
mod paths;
mod policy;
mod tree_shape;

use fixture::{PROFILE, example, observe};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[test]
fn the_same_binding_write_may_or_may_not_supply_a_value() {
    let bare = example(false);
    let seeded = example(true);
    assert_eq!(bare["accesses"], seeded["accesses"]);
    let skipped = observe(bare, PROFILE);
    let initialized = observe(seeded, PROFILE);
    assert_eq!(skipped.data, initialized.data);

    let missing = &skipped.local_initialization["read"];
    assert!(missing.entry.may_be_uninitialized);
    assert_eq!(missing.entry, missing.after_binding);
    assert_eq!(missing.initializer, None);
    assert!(missing.before_read.may_be_uninitialized);
    assert_eq!(
        missing.before_read.writes,
        BTreeSet::from(["target".into()])
    );

    let full = &initialized.local_initialization["read"];
    assert_eq!(full.entry, missing.entry);
    assert_eq!(full.initializer.as_deref(), Some("seed"));
    assert!(!full.after_binding.may_be_uninitialized);
    assert_eq!(full.after_binding.writes, BTreeSet::from(["bind".into()]));
    assert!(!full.before_read.may_be_uninitialized);
    assert_eq!(
        full.before_read.writes,
        BTreeSet::from(["target".into(), "bind".into()])
    );
}

#[test]
fn a_missing_edge_cannot_turn_a_conditional_write_into_a_proof() {
    let mut f = example(false);
    f["cfg"]["edges"].as_array_mut().unwrap().remove(4);
    let facts = observe(f, PROFILE);
    let reaching = facts.data.unwrap();
    assert!(
        reaching
            .iter()
            .any(|e| e.target == "read" && e.source == "target")
    );
    assert!(
        !reaching
            .iter()
            .any(|e| e.target == "read" && e.source == "bind")
    );
    assert!(facts.local_initialization.is_empty());
}

#[test]
fn incomplete_or_contradictory_storage_evidence_is_unknown() {
    for (path, change) in [
        ("/accesses/0/mode", json!("read")),
        ("/accesses/2/mode", json!("read_write")),
        ("/accesses/2/symbol", json!("guard")),
        ("/refs/1/target/id", json!("guard")),
        ("/refs/2/status", json!("unresolved")),
        ("/places/0/root/symbol", json!("guard")),
        ("/places/0/mode", json!("exclusive")),
        ("/places/0/escapes", json!(true)),
        ("/places/0/escapes", Value::Null),
        ("/places/0/path", json!([{"deref":true}])),
        ("/nodes/0/binding_mode", json!("shared")),
        ("/nodes/5/kind", json!("compound_assignment")),
        ("/cfg/edges/3/kind", json!("normal")),
        ("/cfg/edges/4/target", json!("value")),
        ("/cfg/edges/1/id", json!("0")),
    ] {
        let mut f = example(true);
        *f.pointer_mut(path).unwrap() = change;
        assert!(
            observe(f, PROFILE).local_initialization.is_empty(),
            "{path}"
        );
    }
}

#[test]
fn local_binding_support_does_not_imply_an_initialization_policy() {
    let policy = PROFILE
        .split("[pure_expressions.local_initialization]")
        .next()
        .unwrap();
    let without = observe(example(false), policy);
    assert_eq!(without.data, observe(example(false), PROFILE).data);
    assert!(without.local_initialization.is_empty());
    let invalid = PROFILE.replace("explicit_value", "unknown");
    assert!(crate::runtime_bounds::contracts::Contracts::parse_all(&[&invalid]).is_err());
}
