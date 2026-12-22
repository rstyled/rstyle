//! A pair of applications can be reachable in the caller even when their
//! effects require incompatible inputs. Always obtain case IDs from the query.

use std::num::NonZeroUsize;

use rstyle_core::cpg::model::{Access, AccessMode, Cfg, CfgEdge, Document, Function, Node, Ref};
use rstyle_datalog::{CpgEngine, EmitLayers};
use serde_json::{Value, json};

const MODEL: &str = r#"
    summary_model("go::example.org/summary.Close", 0, "changes", "closed").
    close(F,E,P,A,C) :-
        function_summary(F,E,P,"changes","closed",C),
        summary_evidence(F,E,C,A,_,_).
"#;

const BOTH_CALLS: &str = r#"
    summary_path_candidate(F,E,A,X,B,Y) :-
        close(F,E,2,A,X), close(F,E,1,B,Y), F = "go::example.org/summary.Swap".
    summary_path_feasibility(_,_,_,_,_,_,S,R)
"#;

fn engine(doc: Document) -> CpgEngine {
    load(&[doc])
}

fn load(docs: &[Document]) -> CpgEngine {
    let mut layers = EmitLayers::empty();
    layers.add_predicate("summary_path_feasibility");
    CpgEngine::from_documents_with_layers(docs, layers).unwrap()
}

fn query(engine: &CpgEngine, query: &str) -> Value {
    json!(engine.run(&format!("{MODEL}\n{query}")).unwrap().tables[0].rows)
}

fn document() -> Document {
    serde_json::from_str(include_str!("data/summary-go.cpg.json")).unwrap()
}

fn swap(doc: &mut Document) -> &mut Function {
    named(doc, "Swap")
}

fn split_at_flag(mut cfg: Cfg, edge: usize) -> Cfg {
    let next = CfgEdge {
        id: "after_flag".into(),
        source: "flag".into(),
        ..cfg.edges[edge].clone()
    };
    cfg.edges[edge].target = "flag".into();
    cfg.edges.push(next);
    cfg
}

// Add another read of Swap's first parameter to the caller graph.
fn with_flag_read(caller: Function, edge: usize) -> Function {
    let node = Node {
        id: "flag".into(),
        ..caller.nodes[2].clone()
    };
    let reference = Ref {
        node: "flag".into(),
        ..caller.refs[2].clone()
    };
    let access = Access {
        node: "flag".into(),
        ..caller.accesses[1].clone()
    };

    Function {
        nodes: caller.nodes.into_iter().chain([node]).collect(),
        refs: caller.refs.into_iter().chain([reference]).collect(),
        accesses: caller.accesses.into_iter().chain([access]).collect(),
        cfg: split_at_flag(caller.cfg, edge),
        ..caller
    }
}

fn retarget(refs: &mut [Ref], first: &str, second: &str) {
    for reference in refs {
        let callee = match reference.node.as_str() {
            "fdd95534d.n0" | "fdd95534d.n3" => first,
            "fdd95534d.n5" | "fdd95534d.n7" => second,
            _ => continue,
        };
        let target = reference.target.as_mut().unwrap();
        target.id = Some(format!("def:go::example.org/summary.{callee}"));
    }
}

// Keep Swap(flag, x, y) straight-line. Replace Maybe(y, flag) and Use(x)
// with wrappers that both receive flag. Disable takes it before the handle.
fn calls(first: &str, second: &str) -> Document {
    let mut doc = document();
    let caller = swap(&mut doc);
    let position = if second == "Disable" { 1 } else { 2 };
    *caller = with_flag_read(caller.clone(), 5 + position);
    retarget(&mut caller.refs, first, second);
    caller.nodes[7].children.insert(position, "flag".into());
    doc
}

#[test]
fn only_the_compatible_alternative_of_a_second_call_has_a_witness() {
    let engine = engine(calls("Maybe", "Both"));
    let program = r#"
        summary_path_candidate(F,E,A,X,B,Y) :-
            close(F,E,2,A,X), close(F,E,1,B,Y), F = "go::example.org/summary.Swap".
        answer(T,S,R) :-
            summary_path_feasibility(F,E,_,_,_,Y,S,R), summary_condition_param(F,E,Y,0,T).
        answer(Truth,Status,Reason)
    "#;
    assert_eq!(
        query(&engine, program),
        json!([[0, "infeasible", "no_path"], [1, "feasible", "witness"]])
    );
}

#[test]
fn negation_and_argument_reordering_apply_to_guarded_returns_and_captures() {
    for first in ["Maybe", "PickFlag", "Immediate"] {
        let opposite = engine(calls(first, "Disable"));
        assert_eq!(
            query(&opposite, BOTH_CALLS),
            json!([["infeasible", "no_path"]]),
            "{first}"
        );

        let compatible = engine(calls(first, "Maybe"));
        assert_eq!(
            query(&compatible, BOTH_CALLS),
            json!([["feasible", "witness"]]),
            "{first}"
        );
    }
}

#[test]
fn a_caller_branch_after_the_call_must_agree_with_the_callee_effect() {
    // Maybe(y, flag) followed by a Use(x) reachable only when flag is false.
    let mut doc = document();
    let caller = swap(&mut doc);
    *caller = with_flag_read(caller.clone(), 5);
    caller.nodes[9].children.insert(1, "flag".into());
    let edges = &mut caller.cfg.edges;
    edges.last_mut().unwrap().kind = "false".into();
    edges.push(CfgEdge {
        id: "skip".into(),
        source: "flag".into(),
        target: caller.nodes[9].id.clone(),
        kind: "true".into(),
        loop_role: None,
    });

    let program = r#"
        pair(F,E,A,C,B) :- close(F,E,2,A,C), F = "go::example.org/summary.Swap",
            value_call(F,B,"go::example.org/summary.Use").
        summary_path_candidate(F,E,A,C,B,-1) :- pair(F,E,A,C,B).
        summary_path_candidate(F,E,A,-1,B,-1) :- pair(F,E,A,_,B).
        answer("effect",S,R) :- summary_path_feasibility(_,_,_,C,_,_,S,R), C != -1.
        answer("plain",S,R) :- summary_path_feasibility(_,_,_,-1,_,_,S,R).
        answer(Mode,Status,Reason)
    "#;
    assert_eq!(
        query(&engine(doc), program),
        json!([
            ["effect", "infeasible", "no_path"],
            ["plain", "feasible", "witness"]
        ])
    );
}

#[test]
fn a_case_only_applies_to_its_own_site_and_body() {
    let program = r#"
        summary_path_candidate(F,E,E,-1,A,C) :-
            close(F,E,0,A,C), F = "go::example.org/summary.Immediate".
        summary_path_candidate(F,E,E,-1,A,C) :-
            close(F,Other,0,A,C), F = "go::example.org/summary.Immediate",
            value_entry(F,E), Other != E.
        summary_path_candidate(F,E,E,-1,B,C) :-
            close(F,E,0,A,C), F = "go::example.org/summary.Both",
            close(F,E,0,B,_), A != B.
        summary_path_feasibility(_,E,_,_,B,_,S,R)
    "#;
    assert_eq!(
        query(&engine(document()), program),
        json!([
            ["f16f3e074.entry", "f16f3e074.n3", "unknown", "invalid_case"],
            ["f16f3e074.entry", "f16f3e074.n8", "unknown", "invalid_case"],
            ["f7cabab66.entry", "f7cabab66.n3", "unknown", "invalid_case"],
            ["f7cabab66.entry", "f7cabab66.n7", "feasible", "witness"],
            ["f7cabab66.n6.entry", "f7cabab66.n3", "feasible", "witness"]
        ])
    );
}

#[test]
fn opaque_actuals_and_exhausted_search_preserve_candidates() {
    let mut doc = calls("Maybe", "Disable");
    swap(&mut doc).accesses[1].mode = AccessMode::ReadWrite;
    assert_eq!(
        query(&engine(doc), BOTH_CALLS),
        json!([["unknown", "unsupported"]])
    );
    let limited = engine(calls("Maybe", "Maybe")).with_path_budget(NonZeroUsize::MIN);
    assert_eq!(
        query(&limited, BOTH_CALLS),
        json!([["unknown", "path_budget"]])
    );
}

#[test]
fn conflicting_actuals_cannot_depend_on_document_order() {
    let stable = calls("Maybe", "Disable");
    let mut opaque = stable.clone();
    swap(&mut opaque).accesses[1].mode = AccessMode::ReadWrite;
    let run = |docs: &[Document]| query(&load(docs), BOTH_CALLS);
    let expected = json!([["unknown", "conflicting_inputs"]]);
    assert_eq!(run(&[stable.clone(), opaque.clone()]), expected);
    assert_eq!(run(&[opaque, stable.clone()]), expected);
    assert_eq!(
        run(&[stable.clone(), stable]),
        json!([["infeasible", "no_path"]])
    );
}

fn named<'a>(doc: &'a mut Document, name: &str) -> &'a mut Function {
    doc.unit
        .as_mut()
        .unwrap()
        .functions
        .iter_mut()
        .flatten()
        .find(|f| f.name == name)
        .unwrap()
}

const WRITES: &str = r#"
    summary_path_candidate(F,E,E,-1,A,C) :-
        summary_evidence(F,E,C,A,"go::example.org/summary.Write",_),
        call_summary(F,A,0,"changes",_,C), F="go::example.org/summary.Multiple".
    summary_path_feasibility(_,_,_,_,A,_,S,R)
"#;

fn one_write(doc: Document) {
    assert_eq!(
        query(&engine(doc), WRITES),
        json!([
            ["f969d475c.n10", "feasible", "witness"],
            ["f969d475c.n4", "infeasible", "no_path"]
        ])
    );
}

// Multiple calls Write(p,1) or Write(q,2). Change the callee's guard
// from p != nil to x > 1, leaving both caller paths locally possible.
#[test]
fn integer_constants_select_the_right_application() {
    let mut doc = document();
    let one = named(&mut doc, "Multiple").nodes[3].clone();
    let write = named(&mut doc, "Write");
    write_test(&mut write.nodes, one);
    write.accesses[0].symbol = write.accesses[1].symbol.clone();
    let read = Ref {
        node: write.nodes[0].id.clone(),
        ..write.refs[2].clone()
    };
    write.refs = std::iter::once(read)
        .chain(write.refs[2..].iter().cloned())
        .collect();
    one_write(doc);
}

fn write_test(nodes: &mut [Node], one: Node) {
    nodes[0].ty = nodes[3].ty.clone();
    nodes[1] = Node {
        id: nodes[1].id.clone(),
        ..one
    };
    nodes[2].operator = Some("gt".into());
}

#[test]
fn only_the_nil_actual_contradicts_a_non_null_guard() {
    let mut doc = document();
    let write = named(&mut doc, "Write");
    let nil = write.nodes[1].clone();
    let target = write.refs[1].target.clone();
    let caller = named(&mut doc, "Multiple");
    caller.nodes[2] = Node {
        id: caller.nodes[2].id.clone(),
        ..nil
    };
    caller.refs[2].target = target;
    caller.accesses.remove(1);
    one_write(doc);
}

#[test]
fn malformed_case_ids_and_feedback_are_rejected() {
    let engine = engine(document());
    let verdict = "summary_path_feasibility(_,_,_,_,_,_,S,R)";
    for (selection, diagnostic) in [
        (
            r#"summary_path_candidate("f","e","a","bad","b",-1)."#,
            "integer case IDs",
        ),
        (
            r#"summary_path_candidate("f","e","a",99,"b",-1)."#,
            "invalid_case",
        ),
        (
            "summary_path_candidate(F,E,A,-1,B,-1) :- path_feasibility(F,E,A,B,_,_).",
            "cannot depend",
        ),
        (
            "summary_path_candidate(F,E,A,X,B,Y) :- summary_path_feasibility(F,E,A,X,B,Y,_,_).",
            "cannot depend",
        ),
        (
            r#"rstyle_summary_path_result("f","e","a",5,"b",-1,"feasible","witness")."#,
            "engine outputs",
        ),
    ] {
        let source = format!("{selection} {verdict}");
        if diagnostic == "invalid_case" {
            assert_eq!(
                query(&engine, &source),
                json!([["unknown", "invalid_case"]])
            );
        } else {
            let error = engine.run(&source).unwrap_err();
            assert!(error.contains(diagnostic), "{error}");
        }
    }
}
