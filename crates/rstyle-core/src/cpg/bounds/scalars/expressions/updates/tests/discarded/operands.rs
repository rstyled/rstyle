use super::super::super::{Cursor, Evaluator, direct_writes};
use super::super::{
    Document, PureExpressions, check, document, json, node, number, profile, with_facts,
};
use serde_json::Value;

// Extend the multiplier in the existing two-write fixture to (1 + 2).
fn computed_factor() -> Value {
    let mut doc = document(false);
    let function = &mut doc["unit"]["functions"][1];
    let nodes = function["nodes"].as_array_mut().unwrap();
    let mut sum = node("factor", "operator", &["first", "second"]);
    sum["operator"] = json!("add");
    nodes[16] = sum;
    nodes.extend([number("first", 1), number("second", 2)]);
    let edges = function["cfg"]["edges"].as_array_mut().unwrap();
    let incoming = edges.iter_mut().find(|e| e["target"] == "factor").unwrap();
    incoming["target"] = json!("first");
    edges.extend([
        json!({"id":"lhs","source":"first","target":"second","kind":"normal"}),
        json!({"id":"rhs","source":"second","target":"factor","kind":"normal"}),
    ]);
    doc
}

#[test]
fn both_operands_of_the_multiplier_must_execute_before_the_store() {
    check(computed_factor(), true, Some(15));
    let mut overflow = computed_factor();
    overflow["unit"]["functions"][1]["nodes"][18]["value"]["value"] = json!("127");
    check(overflow, true, None);
    let mut skipped = computed_factor();
    let edges = skipped["unit"]["functions"][1]["cfg"]["edges"]
        .as_array_mut()
        .unwrap();
    let incoming = edges.iter_mut().find(|e| e["target"] == "first").unwrap();
    incoming["target"] = json!("second");
    check(skipped, true, None);
}

#[test]
fn a_non_write_or_partial_operand_cannot_update_the_private_environment() {
    for (path, value) in [
        ("/cfg/exits", json!([])),
        ("/nodes/7/type", json!("type:unit")),
        ("/nodes/14/kind", json!("operator")),
        ("/nodes/14/children", json!(["b"])),
        ("/nodes/14/operator", json!("shl")),
    ] {
        let mut doc = document(false);
        *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = value;
        check(doc, true, None);
    }
    let mut doc = document(false);
    doc["unit"]["functions"][1]["places"]
        .as_array_mut()
        .unwrap()
        .pop()
        .unwrap();
    check(doc, true, None);
    let mut doc = document(false);
    doc["unit"]["functions"][1]["nodes"][16] = node("factor", "block", &[]);
    check(doc, true, None);
}

#[test]
fn a_consumed_write_path_still_requires_one_exit() {
    let doc: Document = serde_json::from_value(document(false)).unwrap();
    let mut roles = PureExpressions {
        local_bindings: true,
        named_constants: true,
        inert_items: true,
        mutable_locals: true,
        ..profile()
    };
    roles.operators.insert("mul".into());
    with_facts(&doc, "top", |facts| {
        let f = facts.body.function;
        let mut evaluator = Evaluator {
            facts,
            profile: &roles,
            locals: Default::default(),
            parameters: Default::default(),
        };
        let writes = || direct_writes(f, &f.symbols[0]);
        let mut cursor = Cursor::linear(f, |a| a.symbol == "local", writes).unwrap();
        assert!(
            evaluator
                .run_block(facts.body.root().unwrap(), &mut cursor, 32)
                .is_some()
        );
        assert!(cursor.finished(f));
        let mut incomplete = f.clone();
        incomplete.cfg.exits.clear();
        assert!(!cursor.finished(&incomplete));
    });
}
