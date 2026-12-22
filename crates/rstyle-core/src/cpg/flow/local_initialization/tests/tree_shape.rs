//! A valid reaching graph is insufficient when the executable tree disagrees with it.

use super::fixture::{PROFILE, example, node, observe, observe_with, returning};
use crate::cpg::flow::{Derived, Standing};
use serde_json::{Value, json};

fn syntax<'a>(sample: &'a mut Value, id: &str) -> &'a mut Value {
    sample["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|n| n["id"] == id)
        .unwrap()
}

fn rejects_edit(mut sample: Value, change: impl FnOnce(&mut Value)) {
    let baseline = observe(sample.clone(), PROFILE);
    assert_eq!(baseline.local_initialization.len(), 1);
    change(&mut sample);
    let changed = observe(sample, PROFILE);
    assert_eq!(changed.standing, Standing::Known);
    assert_eq!(changed.data, baseline.data);
    assert!(changed.local_initialization.is_empty());
}

#[test]
fn all_transfers_must_belong_to_a_path_with_one_normal_exit() {
    rejects_edit(example(true), |f| f["cfg"]["exits"] = json!([]));
    rejects_edit(example(true), |f| {
        f["cfg"]["exits"][0]["kind"] = json!("unwind");
    });
    rejects_edit(example(true), |f| {
        // Same endpoints as the false path, but nobody consumed the normal port.
        f["cfg"]["edges"].as_array_mut().unwrap().push(json!({
            "id":"bypass","source":"test","kind":"normal","target":"branch"
        }));
    });
}

#[test]
fn an_extra_operand_cannot_hide_an_evaluation() {
    for id in ["store", "stmt", "leave", "branch"] {
        rejects_edit(returning(), |f| {
            let mut extra = node("extra", "literal", &[], "flag");
            extra["value"] = json!({"kind":"bool","value":"true"});
            f["nodes"].as_array_mut().unwrap().push(extra);
            syntax(f, id)["children"]
                .as_array_mut()
                .unwrap()
                .push(json!("extra"));
        });
    }
}

#[test]
fn a_diverging_store_or_branch_cannot_claim_a_unit_continuation() {
    for id in ["store", "branch"] {
        rejects_edit(example(true), |f| {
            syntax(f, id)["type"] = json!("never");
        });
    }
}

#[test]
fn only_statement_lists_are_accepted_as_arms() {
    for (id, kind) in [("then", "expression_statement"), ("stmt", "block")] {
        rejects_edit(example(true), |f| {
            let item = syntax(f, id);
            item["kind"] = json!(kind);
            item["original_kind"] = json!(kind);
        });
    }
}

fn conditional(guard: &str) -> Derived {
    let mut f = example(false);
    f["signature"]["parameters"][0]["type"] = json!(guard);
    f["symbols"][0]["type"] = json!(guard);
    syntax(&mut f, "test")["type"] = json!(guard);
    let policy = PROFILE
        .replace(r#"["example:flag"]"#, r#"["example:flag", "example:byte"]"#)
        .replace(
            r#"types = { "example:flag""#,
            r#"types = { "example:byte" = { kind = "integer", bits = 8, signed = false }, "example:flag""#,
        );
    observe_with(f, &policy, |unit| {
        unit["definitions"][0]["callable"]["parameters"] = json!([guard]);
        unit["types"].as_array_mut().unwrap().push(json!({
            "id":"byte","kind":"integer","key":"example:byte",
            "spelling":"byte","bits":8,"signed":false
        }));
    })
}

#[test]
fn an_admitted_integer_is_not_a_boolean_guard() {
    let logical = conditional("flag");
    let numeric = conditional("byte");
    assert_eq!(logical.local_initialization.len(), 1);
    assert_eq!(numeric.standing, Standing::Known);
    assert_eq!(logical.data, numeric.data);
    assert!(numeric.local_initialization.is_empty());
}

fn skip_both_arms(seed: bool) -> Value {
    let mut f = example(seed);
    syntax(&mut f, "then")["children"] = json!([]);
    f["nodes"].as_array_mut().unwrap().drain(3..7);
    f["refs"].as_array_mut().unwrap().remove(1);
    f["accesses"].as_array_mut().unwrap().remove(2);
    f["places"] = json!([]);
    let edges = f["cfg"]["edges"].as_array_mut().unwrap();
    edges[3]["target"] = json!("then");
    edges.drain(5..9);
    f
}

#[test]
fn reconverging_paths_without_a_store_retain_the_binding_state() {
    for seed in [false, true] {
        let result = observe(skip_both_arms(seed), PROFILE);
        let read = &result.local_initialization["read"];
        assert_eq!(read.before_read, read.after_binding);
        assert_eq!(read.before_read.may_be_uninitialized, !seed);
        assert_eq!(read.before_read.writes.contains("bind"), seed);
        assert_eq!(read.before_read.writes.len(), usize::from(seed));
    }
}
