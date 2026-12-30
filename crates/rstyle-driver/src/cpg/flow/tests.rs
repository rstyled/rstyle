//! Where `asm!` invocations continue: at their label blocks, and where they are written
//! unless they never return. An invocation without exits flows as any other node.

use super::{AsmExits, Inputs, cfg};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// A node of `kind` with `children`, as the tree records it.
fn node(id: &str, kind: &str, children: &[&str]) -> Value {
    json!({"id": id, "kind": kind, "children": children})
}

fn exits(labels: &[&str], noreturn: bool) -> AsmExits {
    AsmExits {
        inputs: Vec::new(),
        labels: labels.iter().map(|label| label.to_string()).collect(),
        noreturn,
    }
}

/// Each edge of the function's flow as `source>target:kind`, with a loop role if it has one.
fn edges(nodes: &[Value], asm: &HashMap<String, AsmExits>) -> Vec<String> {
    let flow = cfg(
        nodes,
        Inputs {
            root: "root",
            diverging: &HashSet::new(),
            refs: &[],
            asm,
        },
    );
    flow["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|edge| {
            let role = edge["loop_role"].as_str().map(|role| format!("/{role}"));
            format!(
                "{}>{}:{}{}",
                edge["source"].as_str().unwrap(),
                edge["target"].as_str().unwrap(),
                edge["kind"].as_str().unwrap(),
                role.unwrap_or_default()
            )
        })
        .collect()
}

fn with(id: &str, exits: AsmExits) -> HashMap<String, AsmExits> {
    HashMap::from([(id.to_owned(), exits)])
}

/// `before; asm!(.., label { write }); after`, with the label block's node `label`.
fn invocation(labels: &[&str]) -> Vec<Value> {
    let mut nodes = vec![
        node("root", "block", &["before", "asm", "after"]),
        node("before", "identifier", &[]),
        node("asm", "unsupported", labels),
        node("after", "identifier", &[]),
    ];
    for label in labels {
        let write = format!("{label}.write");
        nodes.push(node(label, "block", &[&write]));
        nodes.push(node(&write, "identifier", &[]));
    }
    nodes
}

#[test]
fn a_label_runs_after_the_invocation_and_rejoins_it() {
    let nodes = invocation(&["label"]);
    let edges = edges(&nodes, &with("asm", exits(&["label"], false)));
    assert_eq!(
        edges,
        [
            "entry>before:normal",
            "before>asm:normal",
            "asm>label.write:case",
            "label.write>label:normal",
            "asm>after:normal",
            "label>after:normal",
            "after>root:normal",
            "root>exit:normal",
        ]
    );
}

#[test]
fn noreturn_continues_only_at_its_labels() {
    let nodes = invocation(&["first", "second"]);
    let edges = edges(&nodes, &with("asm", exits(&["first", "second"], true)));
    assert_eq!(
        edges,
        [
            "entry>before:normal",
            "before>asm:normal",
            "asm>first.write:case",
            "first.write>first:normal",
            "asm>second.write:case",
            "second.write>second:normal",
            "first>after:normal",
            "second>after:normal",
            "after>root:normal",
            "root>exit:normal",
        ]
    );
    assert!(!edges.iter().any(|edge| edge.starts_with("asm>after")));
}

#[test]
fn noreturn_without_labels_has_no_successor() {
    let nodes = invocation(&[]);
    let edges = edges(&nodes, &with("asm", exits(&[], true)));
    assert_eq!(edges, ["entry>before:normal", "before>asm:normal"]);
}

#[test]
fn an_invocation_without_exits_flows_as_before() {
    let nodes = invocation(&[]);
    let expected = [
        "entry>before:normal",
        "before>asm:normal",
        "asm>after:normal",
        "after>root:normal",
        "root>exit:normal",
    ];
    assert_eq!(edges(&nodes, &HashMap::new()), expected);
    // Exits that add nothing leave the flow as it was.
    assert_eq!(edges(&nodes, &with("asm", exits(&[], false))), expected);
}

#[test]
fn other_unsupported_children_still_run_before_their_node() {
    let nodes = vec![
        node("root", "block", &["guarded", "after"]),
        node("guarded", "unsupported", &["inner"]),
        node("inner", "identifier", &[]),
        node("after", "identifier", &[]),
    ];
    let edges = edges(&nodes, &with("elsewhere", exits(&[], true)));
    assert_eq!(
        edges,
        [
            "entry>inner:normal",
            "inner>guarded:normal",
            "guarded>after:normal",
            "after>root:normal",
            "root>exit:normal",
        ]
    );
}

/// `loop { asm!(.., label { jump }) ; after }`, where the label block holds only `jump`.
fn looping(jump: Value) -> Vec<Value> {
    vec![
        node("root", "block", &["loop"]),
        node("loop", "loop", &["body"]),
        node("body", "block", &["asm", "after"]),
        node("asm", "unsupported", &["label"]),
        node("label", "block", &["jump"]),
        jump,
        node("after", "identifier", &[]),
    ]
}

#[test]
fn a_label_can_break_continue_or_return() {
    let asm = with("asm", exits(&["label"], true));
    let broke = edges(&looping(node("jump", "break", &[])), &asm);
    assert!(has(&broke, "jump>loop:break/loop_exit"), "{broke:?}");
    let again = edges(&looping(node("jump", "continue", &[])), &asm);
    assert!(has(&again, "jump>asm:continue/back_edge"), "{again:?}");
    let returned = edges(&looping(node("jump", "return", &[])), &asm);
    assert!(has(&returned, "jump>exit:return/loop_exit"), "{returned:?}");
    for edges in [broke, again, returned] {
        // A label that leaves never completes, and noreturn has no fall-through, so nothing
        // after the invocation runs.
        let after = edges.iter().any(|edge| edge.contains("after"));
        assert!(!after, "{edges:?}");
        assert!(has(&edges, "asm>jump:case"), "{edges:?}");
    }
}

fn has(edges: &[String], edge: &str) -> bool {
    edges.iter().any(|recorded| recorded == edge)
}

#[test]
fn a_leaving_label_keeps_the_fall_through() {
    let asm = with("asm", exits(&["label"], false));
    let broke = edges(&looping(node("jump", "break", &[])), &asm);
    assert!(has(&broke, "asm>after:normal"), "{broke:?}");
    assert!(!has(&broke, "label>after:normal"), "{broke:?}");
}

#[test]
fn an_unreachable_invocation_reaches_nothing() {
    let mut nodes = invocation(&["label"]);
    nodes[0] = node("root", "block", &["leave", "before", "asm", "after"]);
    nodes.push(node("leave", "return", &[]));
    let edges = edges(&nodes, &with("asm", exits(&["label"], false)));
    assert_eq!(edges, ["entry>leave:normal", "leave>exit:return"]);
}
