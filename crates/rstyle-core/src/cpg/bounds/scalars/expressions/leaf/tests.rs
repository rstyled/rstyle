use super::super::super::test_support::with_facts;
use super::super::tests::{expression, profile};
use super::super::{ExactValue, result};
use super::LeafCalls;
use crate::cpg::model::Document;
use serde_json::{Value, json};

fn call() -> Value {
    let mut doc = expression("add", 7, 4);
    let unit = &mut doc["unit"];
    let number = "type:u32";
    let signature =
        json!({"parameters":[number,number],"result":number,"modifiers":[],"generics":0});
    unit["definitions"][1]["callable"] = signature;
    unit["types"].as_array_mut().unwrap().push(json!({
        "id":"fn","spelling":"function","kind":"function","definition":"def:larger",
        "parameters":[number,number],"result":number
    }));
    let caller = &mut unit["functions"][1];
    caller["nodes"][1] = json!({
        "id":"sum","kind":"call","type":number,"children":["name","x","y"],
        "original_kind":"call","provenance":{"origin":"source"}
    });
    caller["nodes"].as_array_mut().unwrap().push(json!({
        "id":"name","kind":"identifier","type":"fn","children":[],
        "original_kind":"name","provenance":{"origin":"source"}
    }));
    let target = json!({"kind":"definition","id":"def:larger"});
    caller["refs"] = json!([
        {"node":"sum","target":target,"status":"resolved","dispatch":"static"},
        {"node":"name","target":target,"status":"resolved"}
    ]);
    body(&mut unit["functions"][0]);
    doc
}

fn body(f: &mut Value) {
    let number = "type:u32";
    f["signature"]["generics"] = json!([]);
    f["signature"]["result"] = json!(number);
    for (i, id) in ["larger.a", "larger.b"].into_iter().enumerate() {
        f["signature"]["parameters"][i]["type"] = json!(number);
        f["signature"]["parameters"][i]["bindings"] = json!([id]);
        f["symbols"][i]["type"] = json!(number);
    }
    let node = |id: &str, kind: &str, children: &[&str]| {
        json!({"id":id,"kind":kind,"type":number,"children":children,
               "original_kind":kind,"provenance":{"origin":"source"}})
    };
    f["nodes"] = json!([
        node("larger.block", "block", &["diff"]),
        node("diff", "operator", &["a", "b"]),
        node("a", "identifier", &[]),
        node("b", "identifier", &[])
    ]);
    f["nodes"][1]["operator"] = json!("sub");
    f["refs"] = json!([
        {"node":"a","status":"resolved","target":{"kind":"symbol","id":"larger.a"}},
        {"node":"b","status":"resolved","target":{"kind":"symbol","id":"larger.b"}}
    ]);
    f["accesses"] = json!([
        {"node":"a","mode":"read","symbol":"larger.a"},
        {"node":"b","mode":"read","symbol":"larger.b"}
    ]);
    f["places"] = json!([]);
    f["cfg"]["edges"] = json!([
        {"id":"a","source":"entry","target":"a","kind":"normal"},
        {"id":"b","source":"a","target":"b","kind":"normal"},
        {"id":"diff","source":"b","target":"diff","kind":"normal"},
        {"id":"tail","source":"diff","target":"larger.block","kind":"normal"},
        {"id":"out","source":"larger.block","target":f["cfg"]["exits"][0]["id"],"kind":"normal"}
    ]);
}

fn explicit_return() -> Value {
    let mut doc = call();
    let unit = &mut doc["unit"];
    unit["types"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"never","kind":"bottom","spelling":"never"}));
    let f = &mut unit["functions"][0];
    f["nodes"][0]["children"] = json!(["stmt"]);
    f["nodes"][0]["type"] = json!("never");
    f["nodes"][0]["adjustments"] = json!([{"kind":"bottom","target":"type:u32"}]);
    f["nodes"].as_array_mut().unwrap().extend([
        json!({"id":"stmt","kind":"expression_statement","children":["ret"],
              "original_kind":"stmt","provenance":{"origin":"source"}}),
        json!({"id":"ret","kind":"return","children":["diff"],"type":"never",
              "original_kind":"return","provenance":{"origin":"source"}}),
    ]);
    f["cfg"]["edges"] = json!([
        {"id":"a","source":"entry","target":"a","kind":"normal"},
        {"id":"b","source":"a","target":"b","kind":"normal"},
        {"id":"diff","source":"b","target":"diff","kind":"normal"},
        {"id":"ret","source":"diff","target":"ret","kind":"normal"},
        {"id":"out","source":"ret","target":f["cfg"]["exits"][0]["id"],"kind":"return"}
    ]);
    doc
}

fn check(doc: Value, enabled: bool, expected: Option<i32>) {
    let roles = enabled.then(|| LeafCalls {
        modifiers: Default::default(),
        bottom_coercion: "bottom".into(),
    });
    check_roles(doc, roles, expected);
}

fn check_roles(doc: Value, roles: Option<LeafCalls>, expected: Option<i32>) {
    let parsed: Document = serde_json::from_value(doc).unwrap();
    let mut profile = profile();
    profile.local_bindings = true;
    profile.operators.insert("sub".into());
    profile.leaf_calls = roles;
    with_facts(&parsed, "top", |facts| {
        let want = expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
        assert_eq!(result(facts, &profile), want);
    });
}

#[test]
fn arguments_bind_in_order_in_an_isolated_frame() {
    check(call(), true, Some(3));
    check(call(), false, None);
    let mut doc = call();
    doc["unit"]["functions"][1]["nodes"][1]["children"] = json!(["name", "y", "x"]);
    check(doc, true, Some(-3));
}

#[test]
fn explicit_return_needs_a_known_transfer_and_result_coercion() {
    check(explicit_return(), true, Some(3));
    let mut doc = explicit_return();
    doc["unit"]["functions"][0]["cfg"]["edges"][4]["kind"] = json!("normal");
    check(doc, true, None);
    let mut doc = explicit_return();
    doc["unit"]["functions"][0]["nodes"][0]["adjustments"][0]["kind"] = json!("other");
    check(doc, true, None);
}

#[test]
fn disconnected_return_and_implicit_adjustments_block_a_call() {
    for (path, value) in [
        ("/cfg/edges/3/target", json!("a")),
        ("/cfg/edges/0/source", json!("diff")),
    ] {
        let mut doc = explicit_return();
        *doc["unit"]["functions"][0].pointer_mut(path).unwrap() = value;
        check(doc, true, None);
    }
    let mut doc = explicit_return();
    doc["unit"]["functions"][0]["nodes"][4]["adjustments"] = json!([{"kind":"unknown"}]);
    check(doc, true, None);
}

#[test]
fn contradictory_targets_and_parameter_identities_are_rejected() {
    for (key, value) in [
        ("selected", json!({"kind":"definition","id":"def:top"})),
        ("dispatch", json!("dynamic")),
        ("via", json!("def:top")),
    ] {
        let mut doc = call();
        doc["unit"]["functions"][1]["refs"][1][key] = value;
        check(doc, true, None);
    }
    let mut doc = call();
    doc["unit"]["functions"][0]["symbols"][0]["node"] = json!("b");
    check(doc, true, None);
    let mut doc = call();
    let other = &mut doc["unit"]["functions"][0]["signature"]["parameters"][1];
    other["symbol"] = json!("larger.a");
    other["bindings"] = json!(["larger.a"]);
    check(doc, true, None);
}

#[test]
fn inconsistent_calls_unmodeled_effects_and_nonleaf_bodies_are_unknown() {
    for (path, value) in [
        ("/1/refs/0/dispatch", json!("dynamic")),
        ("/1/refs/1/target/id", json!("def:top")),
        ("/0/signature/parameters/1/position", json!(0)),
        ("/0/signature/parameters/1/bindings", json!([])),
        ("/0/signature/parameters/0/type", json!("type:T")),
        ("/0/accesses/1/mode", json!("write")),
        ("/0/nodes/1/kind", json!("call")),
        ("/0/symbols/0/mutable", json!(true)),
        ("/0/symbols/0/type", json!("type:T")),
    ] {
        let mut doc = call();
        *doc["unit"]["functions"].pointer_mut(path).unwrap() = value;
        check(doc, true, None);
    }
}

#[test]
fn the_return_wrapper_must_be_one_unmodified_diverging_statement() {
    let step = json!({"kind":"bottom","target":"type:u32"});
    for (path, bad) in [
        ("/nodes/0/kind", json!("operator")),
        ("/nodes/0/adjustments", json!([step, step])),
        ("/nodes/4/kind", json!("block")),
        ("/nodes/5/children", json!([])),
        ("/nodes/5/kind", json!("break")),
    ] {
        let mut doc = explicit_return();
        *doc["unit"]["functions"][0].pointer_mut(path).unwrap() = bad;
        check(doc, true, None);
    }
}

#[test]
fn a_leaf_cannot_have_an_exceptional_exit_or_an_extra_transfer() {
    for (path, bad) in [("/exits", json!([])), ("/exits/0/kind", json!("exception"))] {
        let mut doc = call();
        *doc["unit"]["functions"][0]["cfg"]
            .pointer_mut(path)
            .unwrap() = bad;
        check(doc, true, None);
    }
    let mut doc = explicit_return();
    doc["unit"]["functions"][0]["cfg"]["edges"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id":"extra","source":"entry","target":"diff","kind":"normal"
        }));
    check(doc, true, None);
}

#[test]
fn a_returned_operand_must_be_eager_and_within_the_tree_depth_limit() {
    let mut doc = call();
    doc["unit"]["functions"][0]["nodes"][1]["kind"] = json!("assignment");
    check(doc, true, None);

    let parsed: Document = serde_json::from_value(call()).unwrap();
    let roles = profile();
    with_facts(&parsed, "larger", |facts| {
        let eval = super::Evaluator {
            facts,
            profile: &roles,
            locals: Default::default(),
            parameters: Default::default(),
        };
        let root = facts.body.root().unwrap();
        let mut order = super::OperandOrder::default();
        assert!(eval.operand_order(root, &mut order, 3));
        assert_eq!(order.order, ["a", "b", "diff", "larger.block"]);
        let mut short = super::OperandOrder::default();
        assert!(!eval.operand_order(root, &mut short, 2));
        assert!(short.order.is_empty());
    });
}

#[test]
fn every_callee_modifier_must_be_listed_and_declared() {
    let modified = |tags: Value| {
        let mut doc = call();
        doc["unit"]["definitions"][1]["callable"]["modifiers"] = tags.clone();
        doc["unit"]["functions"][0]["signature"]["modifiers"] = tags;
        doc
    };
    let listed = |tags: &[&str]| {
        Some(LeafCalls {
            modifiers: tags.iter().map(|&tag| tag.to_owned()).collect(),
            bottom_coercion: "bottom".into(),
        })
    };
    check_roles(modified(json!(["inline"])), listed(&["inline"]), Some(3));
    check_roles(modified(json!(["inline"])), listed(&[]), None);
    check_roles(
        modified(json!(["inline", "other"])),
        listed(&["inline"]),
        None,
    );
    // The body's modifiers must also be the declared ones.
    let mut doc = modified(json!(["inline"]));
    doc["unit"]["definitions"][1]["callable"]["modifiers"] = json!([]);
    check_roles(doc, listed(&["inline"]), None);
}

#[test]
fn a_node_outside_the_frame_has_no_operand_order() {
    let parsed: Document = serde_json::from_value(call()).unwrap();
    let caller = &parsed.unit.as_ref().unwrap().functions.as_ref().unwrap()[1];
    let roles = profile();
    with_facts(&parsed, "larger", |facts| {
        let eval = super::Evaluator {
            facts,
            profile: &roles,
            locals: Default::default(),
            parameters: Default::default(),
        };
        // The caller's block names a call that the callee's body does not contain.
        let outer = caller.nodes.iter().find(|n| n.id == "top.block").unwrap();
        assert_eq!(outer.children, ["sum"]);
        let mut order = super::OperandOrder::default();
        assert!(!eval.operand_order(outer, &mut order, 3));
        assert!(order.order.is_empty());
    });
}
