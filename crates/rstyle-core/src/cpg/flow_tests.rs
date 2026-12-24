//! The derivations over flows no frontend's lowering shapes: any graph a document can hold.

use super::flow::{Derived, Flow, Reaching, Standing, derive};
use super::model::{Coverage, Function, Unit};
use super::tree::Tables;
use serde_json::{Value, json};

/// A unit of `language` that defines nothing.
fn unit(language: &str) -> Unit {
    serde_json::from_value(json!({
        "id": "unit", "language": {"name": language, "version": "1"},
        "toolchain": {"name": "toolchain", "version": "1"},
        "target": {"triple": "target", "pointer_width": 64}, "configuration": [],
        "semantics": {"integer_overflow": "wrapping", "exceptions": "none"},
        "files": [], "namespaces": [], "imports": [], "definitions": [], "types": [],
        "values": [], "instances": [],
    }))
    .unwrap()
}

/// What core derives of `function` in the terms of `language`.
fn flow_in(language: &str, coverage: &Coverage, function: &Function) -> Derived {
    let unit = unit(language);
    derive(coverage, function, &Tables::new(&unit).unwrap())
}

/// What core derives of `function` in Rust's terms.
fn rust_flow(coverage: &Coverage, function: &Function) -> Derived {
    flow_in("rust", coverage, function)
}

const ENTRY: &str = "entry";
const EXIT: &str = "exit";

/// A function with these transfers and accesses; every other vertex is a node of a body.
struct Shape<'a> {
    edges: &'a [(&'a str, &'a str, &'a str)],
    accesses: &'a [(&'a str, &'a str, &'a str)],
    parameters: &'a [&'a str],
    /// Compound assignments, each naming the identifier it updates.
    compound: &'a [(&'a str, &'a str)],
}

impl Shape<'_> {
    fn nodes(&self) -> Vec<Value> {
        let node = |id: &str, kind: &str, children: Vec<&str>| {
            json!({"id": id, "kind": kind, "original_kind": kind, "children": children,
                   "provenance": {"origin": "source"}})
        };
        let mut ids: Vec<&str> = self
            .edges
            .iter()
            .flat_map(|(source, target, _)| [*source, *target])
            .chain(self.compound.iter().map(|(assignment, _)| *assignment))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter()
            .filter(|id| *id != ENTRY && *id != EXIT)
            .map(|id| {
                match self
                    .compound
                    .iter()
                    .find(|(assignment, _)| *assignment == id)
                {
                    Some((_, target)) => node(id, "compound_assignment", vec![target]),
                    None if self.compound.iter().any(|(_, target)| *target == id) => {
                        node(id, "identifier", vec![])
                    }
                    None => node(id, "call", vec![]),
                }
            })
            .collect()
    }

    fn function(&self) -> Function {
        let span = json!({"file": "file", "start": 0, "end": 1});
        let edges: Vec<Value> = self
            .edges
            .iter()
            .enumerate()
            .map(|(index, (source, target, kind))| {
                let (kind, role) = match kind.split_once('/') {
                    Some((kind, role)) => (kind, Some(role)),
                    None => (*kind, None),
                };
                let mut edge = json!({"id": format!("e{index}"), "source": source,
                                      "target": target, "kind": kind});
                if let Some(role) = role {
                    edge["loop_role"] = json!(role);
                }
                edge
            })
            .collect();
        let accesses: Vec<Value> = self
            .accesses
            .iter()
            .map(|(node, symbol, mode)| json!({"node": node, "symbol": symbol, "mode": mode}))
            .collect();
        let mut symbols: Vec<&str> = self.accesses.iter().map(|(_, symbol, _)| *symbol).collect();
        symbols.sort_unstable();
        symbols.dedup();
        let symbols: Vec<Value> = symbols
            .into_iter()
            .map(|symbol| {
                let mut record = json!({"id": symbol, "name": symbol, "kind": "local",
                                        "scope": "f", "mutable": true});
                if !self.parameters.contains(&symbol) {
                    record["node"] = json!("declared");
                }
                record
            })
            .collect();
        serde_json::from_value(json!({
            "id": "fn:f", "definition": "def:f", "name": "f", "span": span,
            "signature": {"span": span, "parameters": [], "result": "type:unit", "generics": [],
                          "lifetimes": [], "outlives": [], "modifiers": []},
            "root": "root", "nodes": self.nodes(),
            "cfg": {"entry": ENTRY, "exits": [{"id": EXIT, "kind": "normal"}], "edges": edges},
            "symbols": symbols, "accesses": accesses, "refs": [], "places": [], "values": [],
        }))
        .unwrap()
    }
}

fn bare(edges: &[(&'static str, &'static str, &'static str)]) -> Function {
    Shape {
        edges,
        accesses: &[],
        parameters: &[],
        compound: &[],
    }
    .function()
}

mod resources {
    use super::{ENTRY, EXIT, bare, coverage, unit};
    use crate::cpg::flow::{Derived, attach_resource_writes, derive};
    use crate::cpg::model::{Function, NodeKind};
    use crate::cpg::tree::Tables;
    use crate::runtime_bounds::contracts::Contracts;
    use serde_json::{Value, json};

    const PROFILE: &str = r#"
schema = "rstyle.library-contracts/1"
namespace = "sample"
[resources]
producer = { name = "frontend", versions = ["1"] }
extension = "sample:effects"
writes = "outputs"
"#;

    fn sequence(first: &'static str, last: &'static str, observations: Value) -> Function {
        let mut f = bare(&[
            (ENTRY, first, "normal"),
            (first, last, "normal"),
            (last, "root", "normal"),
            ("root", EXIT, "normal"),
        ]);
        for n in &mut f.nodes {
            if n.id == "root" {
                n.kind = NodeKind::Block;
                n.children = vec![first.to_owned(), last.to_owned()];
            } else {
                n.kind = NodeKind::Unsupported;
            }
        }
        f.extensions =
            Some(serde_json::from_value(json!({"sample:effects":observations})).unwrap());
        f
    }

    fn observe(f: &Function, contracted: bool) -> Derived {
        let contracts = Contracts::parse_all(&[PROFILE]).unwrap();
        let unit = unit("sample");
        let tables = if contracted {
            Tables::with_contracts(&unit, &contracts)
        } else {
            Tables::new(&unit)
        }
        .unwrap();
        let mut facts = derive(&coverage("supported", "supported"), f, &tables);
        attach_resource_writes(&tables, f, &mut facts);
        facts
    }

    fn rows() -> Value {
        json!({
            "one": {"outputs": {"implicit": ["a","b"], "explicit":[]}},
            "two": {"outputs": {"implicit": [], "explicit":["b"]}}
        })
    }

    #[test]
    fn resource_writers_follow_execution_order_and_kill_only_matching_names() {
        let forward = sequence("one", "two", rows());
        let back = sequence("two", "one", rows());
        let a = observe(&forward, true).resource_exit.unwrap();
        let b = observe(&back, true).resource_exit.unwrap();
        assert_eq!(a.exit, EXIT);
        assert_eq!(a.sites, ["one", "two"]);
        assert_eq!(b.sites, ["two", "one"]);
        assert_eq!(a.last_writes["a"], b.last_writes["a"]);
        assert_eq!(a.last_writes["b"].node, "two");
        assert!(!a.last_writes["b"].implicit);
        assert_eq!(b.last_writes["b"].node, "one");
        assert!(b.last_writes["b"].implicit);
    }

    #[test]
    fn a_known_empty_set_requires_a_contract_and_every_observation() {
        let empty = json!({"outputs": {"implicit": [], "explicit":[]}});
        let mut f = sequence("one", "two", json!({"one":empty, "two":empty}));
        let summary = observe(&f, true).resource_exit.unwrap();
        assert!(summary.last_writes.is_empty());
        assert!(observe(&f, false).resource_exit.is_none());
        f.extensions = None;
        assert!(observe(&f, true).resource_exit.is_none());
    }

    #[test]
    fn a_resource_summary_requires_exact_source_sites() {
        let mut extra = rows();
        extra["two"]["unaccounted"] = json!(true);
        for malformed in [extra, json!([rows()])] {
            let f = sequence("one", "two", malformed);
            assert!(observe(&f, true).resource_exit.is_none());
        }
        let mut f = sequence("one", "two", rows());
        let at = f.nodes.iter().position(|n| n.id == "two").unwrap();
        f.nodes[at].synthetic = true;
        assert!(observe(&f, true).resource_exit.is_none());
        f.nodes[at].synthetic = false;
        f.nodes[at].kind = NodeKind::Call;
        assert!(observe(&f, true).resource_exit.is_none());
    }

    #[test]
    fn inconsistent_dominator_trees_cannot_supply_a_resource_path() {
        let contracts = Contracts::parse_all(&[PROFILE]).unwrap();
        let sample = unit("sample");
        let tables = Tables::with_contracts(&sample, &contracts).unwrap();
        let mut f = sequence("one", "two", rows());
        let mut facts = observe(&f, true);
        assert!(facts.resource_exit.is_some());
        facts.dominators.remove("two");
        attach_resource_writes(&tables, &f, &mut facts);
        assert!(facts.resource_exit.is_none());

        let mut facts = observe(&f, true);
        facts.post_dominators.insert("root".into(), "past".into());
        facts.dominators.insert("past".into(), "root".into());
        attach_resource_writes(&tables, &f, &mut facts);
        assert!(facts.resource_exit.is_none());

        let mut facts = observe(&f, true);
        f.cfg.exits.clear();
        attach_resource_writes(&tables, &f, &mut facts);
        assert!(facts.resource_exit.is_none());
    }

    #[test]
    fn resource_writes_require_disjoint_complete_names_and_a_linear_path() {
        for invalid in [
            json!({"implicit":["a","a"],"explicit":[]}),
            json!({"implicit":["a"],"explicit":["a"]}),
            json!({"implicit":[""],"explicit":[]}),
            json!({"implicit":[]}),
            json!({"implicit":[],"explicit":[], "extra":true}),
        ] {
            let mut observations = rows();
            observations["two"]["outputs"] = invalid;
            let f = sequence("one", "two", observations);
            assert!(observe(&f, true).resource_exit.is_none());
        }
        let mut f = sequence("one", "two", rows());
        let mut bypass = f.cfg.edges[0].clone();
        bypass.id = "bypass".into();
        bypass.target = "two".into();
        f.cfg.edges.push(bypass);
        assert!(observe(&f, true).resource_exit.is_none());
    }
}

fn parent(flow: &Flow<'_>, tree: &super::flow::Tree, id: &str) -> Option<String> {
    tree.parent(flow.vertex(id).unwrap())
        .map(|parent| flow.id(parent).to_owned())
}

fn control(flow: &Flow<'_>) -> Vec<(String, String, String)> {
    flow.control_dependence(&flow.post_dominators())
        .into_iter()
        .map(|(source, target, kind)| {
            (
                flow.id(source).to_owned(),
                flow.id(target).to_owned(),
                kind.to_owned(),
            )
        })
        .collect()
}

fn triple(source: &str, target: &str, kind: &str) -> (String, String, String) {
    (source.to_owned(), target.to_owned(), kind.to_owned())
}

const DIAMOND: &[(&str, &str, &str)] = &[
    (ENTRY, "branch", "normal"),
    ("branch", "then", "true"),
    ("branch", "other", "false"),
    ("then", "after", "normal"),
    ("other", "after", "normal"),
    ("after", EXIT, "normal"),
];

#[test]
fn a_diamond_joins_at_what_both_of_its_sides_reach() {
    let function = bare(DIAMOND);
    let flow = Flow::of(&function).unwrap();
    let dominators = flow.dominators();
    let post = flow.post_dominators();

    assert_eq!(parent(&flow, &dominators, "after").unwrap(), "branch");
    assert_eq!(parent(&flow, &dominators, "then").unwrap(), "branch");
    assert_eq!(parent(&flow, &post, "branch").unwrap(), "after");
    assert_eq!(parent(&flow, &post, "then").unwrap(), "after");
    assert!(dominators.contains(flow.vertex("branch").unwrap(), flow.vertex(EXIT).unwrap()));
    assert!(post.contains(flow.vertex("after").unwrap(), flow.vertex("then").unwrap()));
    let edges = control(&flow);
    assert_eq!(edges.len(), 2);
    assert!(edges.contains(&triple("branch", "then", "true")));
    assert!(edges.contains(&triple("branch", "other", "false")));
}

#[test]
fn what_follows_an_early_return_depends_on_the_branch_that_did_not_take_it() {
    let function = bare(&[
        (ENTRY, "branch", "normal"),
        ("branch", "leave", "true"),
        ("leave", EXIT, "return"),
        ("branch", "stay", "false"),
        ("stay", EXIT, "normal"),
    ]);
    let flow = Flow::of(&function).unwrap();
    let edges = control(&flow);

    assert!(edges.contains(&triple("branch", "stay", "false")));
    assert!(edges.contains(&triple("branch", "leave", "true")));
}

#[test]
fn a_loop_body_depends_on_its_head_and_the_head_on_itself() {
    let function = bare(&[
        (ENTRY, "head", "normal"),
        ("head", "body", "true"),
        ("body", "head", "normal/back_edge"),
        ("head", "after", "false/loop_exit"),
        ("after", EXIT, "normal"),
    ]);
    let flow = Flow::of(&function).unwrap();
    let edges = control(&flow);

    assert!(edges.contains(&triple("head", "body", "true")));
    assert!(edges.contains(&triple("head", "head", "true")));
    assert!(!edges.iter().any(|(_, target, _)| target == "after"));
    assert_eq!(
        flow.back_edges(),
        vec![(flow.vertex("body").unwrap(), flow.vertex("head").unwrap())]
    );
}

#[test]
fn a_loop_nothing_leaves_and_a_call_that_never_returns_still_have_post_dominators() {
    let function = bare(&[
        (ENTRY, "branch", "normal"),
        ("branch", "spin", "true"),
        ("spin", "more", "normal"),
        ("more", "spin", "normal/back_edge"),
        ("branch", "panic", "false"),
    ]);
    let flow = Flow::of(&function).unwrap();
    let post = flow.post_dominators();

    assert_eq!(parent(&flow, &post, "branch"), None);
    assert_eq!(parent(&flow, &post, "spin").unwrap(), "more");
    assert_eq!(parent(&flow, &post, "panic"), None);
    let edges = control(&flow);
    assert!(edges.contains(&triple("branch", "panic", "false")));
    assert!(edges.contains(&triple("branch", "spin", "true")));
}

#[test]
fn what_follows_a_loop_depends_on_the_loop_finishing_and_is_marked_so() {
    let function = bare(&[
        (ENTRY, "head", "normal"),
        ("head", "body", "true"),
        ("body", "head", "normal/back_edge"),
        ("head", "after", "false/loop_exit"),
        ("after", "last", "normal"),
        ("last", EXIT, "normal"),
    ]);
    let derived = rust_flow(&coverage("supported", "supported"), &function);
    let termination: Vec<(&str, &str, &str)> = derived
        .control
        .iter()
        .filter(|edge| edge.termination)
        .map(|edge| {
            (
                edge.source.as_str(),
                edge.kind.as_str(),
                edge.target.as_str(),
            )
        })
        .collect();

    assert_eq!(
        termination,
        vec![("head", "false", "after"), ("head", "false", "last")]
    );
    assert!(
        derived
            .control
            .iter()
            .any(|edge| !edge.termination && edge.target == "body")
    );
}

#[test]
fn without_a_loop_nothing_depends_on_one_finishing() {
    let function = bare(DIAMOND);
    let derived = rust_flow(&coverage("supported", "supported"), &function);

    assert!(derived.control.iter().all(|edge| !edge.termination));
}

#[test]
fn a_flow_with_two_ways_into_a_loop_keeps_exact_dominators() {
    // A frontend for a language with `goto` can emit this; a structured lowering cannot.
    let function = bare(&[
        (ENTRY, "branch", "normal"),
        ("branch", "a", "true"),
        ("branch", "b", "false"),
        ("a", "b", "normal"),
        ("b", "a", "normal"),
        ("a", EXIT, "normal"),
    ]);
    let flow = Flow::of(&function).unwrap();
    let dominators = flow.dominators();

    assert_eq!(parent(&flow, &dominators, "a").unwrap(), "branch");
    assert_eq!(parent(&flow, &dominators, "b").unwrap(), "branch");
}

#[test]
fn a_vertex_the_entry_never_reaches_has_no_facts() {
    let function = bare(&[
        (ENTRY, "live", "normal"),
        ("live", EXIT, "normal"),
        ("dead", "live", "normal"),
    ]);
    let flow = Flow::of(&function).unwrap();

    assert_eq!(parent(&flow, &flow.dominators(), "live"), None);
    assert!(!flow.order().contains(&flow.vertex("dead").unwrap()));
}

fn data(shape: &Shape<'_>) -> Vec<(String, String, String)> {
    dependence(&shape.function())
}

fn dependence(function: &Function) -> Vec<(String, String, String)> {
    let flow = Flow::of(function).unwrap();
    let unit = unit("rust");
    Reaching::of(function, &flow, &Tables::new(&unit).unwrap())
        .data_dependence()
        .into_iter()
        .map(|(source, target, symbol)| {
            (
                flow.id(source).to_owned(),
                flow.id(target).to_owned(),
                symbol.to_owned(),
            )
        })
        .collect()
}

const LINE: &[(&str, &str, &str)] = &[
    (ENTRY, "first", "normal"),
    ("first", "second", "normal"),
    ("second", "use", "normal"),
    ("use", EXIT, "normal"),
];

#[test]
fn an_overwrite_hides_what_came_before_it() {
    let edges = data(&Shape {
        edges: LINE,
        accesses: &[
            ("first", "x", "write"),
            ("second", "x", "write"),
            ("use", "x", "read"),
        ],
        parameters: &[],
        compound: &[],
    });

    assert_eq!(edges, vec![triple("second", "use", "x")]);
}

#[test]
fn a_write_through_a_borrow_keeps_what_came_before_it() {
    let edges = data(&Shape {
        edges: LINE,
        accesses: &[
            ("first", "x", "write"),
            ("second", "x", "read_write"),
            ("use", "x", "read"),
        ],
        parameters: &[],
        compound: &[],
    });

    assert!(edges.contains(&triple("first", "use", "x")));
    assert!(edges.contains(&triple("second", "use", "x")));
    assert!(edges.contains(&triple("first", "second", "x")));
}

#[test]
fn a_compound_assignment_replaces_what_it_reads() {
    let edges = data(&Shape {
        edges: LINE,
        accesses: &[
            ("first", "x", "write"),
            ("second", "x", "read_write"),
            ("use", "x", "read"),
        ],
        parameters: &[],
        compound: &[("assign", "second")],
    });

    assert!(edges.contains(&triple("first", "second", "x")));
    assert!(edges.contains(&triple("second", "use", "x")));
    assert!(!edges.contains(&triple("first", "use", "x")));
}

/// `x = init; x += (x := other); use(x)`, run as Python runs it: the name, then the operand
/// that rebinds it, then the assignment, which stores its result.
const REBOUND: &[(&str, &str, &str)] = &[
    (ENTRY, "init", "normal"),
    ("init", "target", "normal"),
    ("target", "walrus", "normal"),
    ("walrus", "assign", "normal"),
    ("assign", "use", "normal"),
    ("use", EXIT, "normal"),
];

const REBOUND_ACCESSES: &[(&str, &str, &str)] = &[
    ("init", "x", "write"),
    ("target", "x", "read_write"),
    ("walrus", "x", "write"),
    ("use", "x", "read"),
];

fn rebound() -> Shape<'static> {
    Shape {
        edges: REBOUND,
        accesses: REBOUND_ACCESSES,
        parameters: &[],
        compound: &[("assign", "target")],
    }
}

#[test]
fn a_compound_assignment_stores_its_result_after_its_operands() {
    let edges = data(&rebound());

    // The name is read before the operand rebinds it, and the result replaces both.
    assert_eq!(
        edges,
        vec![triple("init", "target", "x"), triple("target", "use", "x")]
    );
}

#[test]
fn a_read_in_a_compound_assignments_operand_sees_the_value_before_it() {
    // `while x: x += x`
    let edges = data(&Shape {
        edges: &[
            (ENTRY, "init", "normal"),
            ("init", "head", "normal"),
            ("head", "target", "true"),
            ("target", "operand", "normal"),
            ("operand", "assign", "normal"),
            ("assign", "head", "normal/back_edge"),
            ("head", EXIT, "false/loop_exit"),
        ],
        accesses: &[
            ("init", "x", "write"),
            ("head", "x", "read"),
            ("target", "x", "read_write"),
            ("operand", "x", "read"),
        ],
        parameters: &[],
        compound: &[("assign", "target")],
    });

    // The operand sees what the name held as the pass began: the first value, or the result
    // of the pass before.
    assert_eq!(
        edges,
        vec![
            triple("init", "head", "x"),
            triple("init", "target", "x"),
            triple("init", "operand", "x"),
            triple("target", "head", "x"),
            triple("target", "target", "x"),
            triple("target", "operand", "x"),
        ]
    );
}

#[test]
fn other_writes_stay_where_they_run_around_a_compound_assignment() {
    // `x = init; x += (y := other); read(x, y); x = overwrite; use(x)`
    let edges = data(&Shape {
        edges: &[
            (ENTRY, "init", "normal"),
            ("init", "target", "normal"),
            ("target", "other", "normal"),
            ("other", "assign", "normal"),
            ("assign", "read", "normal"),
            ("read", "overwrite", "normal"),
            ("overwrite", "use", "normal"),
            ("use", EXIT, "normal"),
        ],
        accesses: &[
            ("init", "x", "write"),
            ("target", "x", "read_write"),
            ("other", "y", "write"),
            ("read", "x", "read"),
            ("read", "y", "read"),
            ("overwrite", "x", "write"),
            ("use", "x", "read"),
        ],
        parameters: &[],
        compound: &[("assign", "target")],
    });

    assert_eq!(
        edges,
        vec![
            triple("init", "target", "x"),
            triple("target", "read", "x"),
            triple("other", "read", "y"),
            triple("overwrite", "use", "x"),
        ]
    );
}

/// `x = init; try: x += operand() except: handler(x)`, then `use(x)`, where `raising` is
/// what raises to the handler.
fn handled(raising: &'static str) -> Vec<(String, String, String)> {
    data(&Shape {
        edges: &[
            (ENTRY, "init", "normal"),
            ("init", "target", "normal"),
            ("target", "operand", "normal"),
            ("operand", "assign", "normal"),
            ("assign", "use", "normal"),
            ("use", EXIT, "normal"),
            (raising, "handler", "exception"),
            ("handler", EXIT, "normal"),
        ],
        accesses: &[
            ("init", "x", "write"),
            ("target", "x", "read_write"),
            ("handler", "x", "read"),
            ("use", "x", "read"),
        ],
        parameters: &[],
        compound: &[("assign", "target")],
    })
}

#[test]
fn an_exception_leaves_a_compound_assignment_with_whatever_it_may_have_stored() {
    // An operand that raises leaves before the assignment runs.
    assert_eq!(
        handled("operand"),
        vec![
            triple("init", "target", "x"),
            triple("init", "handler", "x"),
            triple("target", "use", "x"),
        ]
    );

    // The assignment can raise before it stores, or after it updated in place.
    assert_eq!(
        handled("assign"),
        vec![
            triple("init", "target", "x"),
            triple("init", "handler", "x"),
            triple("target", "use", "x"),
            triple("target", "handler", "x"),
        ]
    );
}

#[test]
fn a_compound_assignment_run_before_its_name_keeps_the_write_at_the_name() {
    let edges = data(&Shape {
        edges: &[
            (ENTRY, "init", "normal"),
            ("init", "assign", "normal"),
            ("assign", "target", "normal"),
            ("target", "use", "normal"),
            ("use", EXIT, "normal"),
        ],
        accesses: &[
            ("init", "x", "write"),
            ("target", "x", "read_write"),
            ("use", "x", "read"),
        ],
        parameters: &[],
        compound: &[("assign", "target")],
    });

    assert_eq!(
        edges,
        vec![triple("init", "target", "x"), triple("target", "use", "x")]
    );
}

#[test]
fn a_compound_assignment_to_part_of_a_value_leaves_its_name_rebound() {
    let mut function = rebound().function();
    let target = function.nodes.iter_mut().find(|node| node.id == "target");
    target.unwrap().kind = super::model::NodeKind::FieldAccess;

    // `x.f += (x := other)` updates what `x` held before; `x` keeps what the operand bound.
    assert_eq!(
        dependence(&function),
        vec![triple("init", "target", "x"), triple("walrus", "use", "x")]
    );
}

#[test]
fn what_else_can_change_a_compound_assignments_name_still_qualifies_its_result() {
    let reaching_use = |function: &Function| -> Vec<(String, bool)> {
        let derived = rust_flow(&coverage("supported", "supported"), function);
        let edges = derived.data.unwrap().into_iter();
        let edges = edges.filter(|edge| edge.target == "use");
        edges.map(|edge| (edge.source, edge.approximate)).collect()
    };
    let mut function = rebound().function();
    assert_eq!(reaching_use(&function), vec![("target".to_owned(), false)]);

    function.places = vec![
        serde_json::from_value(json!({
            "id": "p", "node": "init", "root": {"symbol": "x"}, "path": [],
            "access": "read", "mode": "exclusive",
        }))
        .unwrap(),
    ];
    assert_eq!(reaching_use(&function), vec![("target".to_owned(), true)]);
}

#[test]
fn both_sides_of_a_branch_reach_the_join_and_a_parameter_reaches_from_entry() {
    let edges = data(&Shape {
        edges: DIAMOND,
        accesses: &[
            ("then", "x", "write"),
            ("after", "x", "read"),
            ("after", "p", "read"),
        ],
        parameters: &["p"],
        compound: &[],
    });

    assert!(edges.contains(&triple("then", "after", "x")));
    assert!(edges.contains(&triple(ENTRY, "after", "p")));
    assert_eq!(edges.len(), 2);
}

#[test]
fn a_write_in_a_loop_reaches_its_own_next_iteration() {
    let edges = data(&Shape {
        edges: &[
            (ENTRY, "init", "normal"),
            ("init", "head", "normal"),
            ("head", "body", "true"),
            ("body", "head", "normal/back_edge"),
            ("head", EXIT, "false/loop_exit"),
        ],
        accesses: &[
            ("init", "x", "write"),
            ("body", "x", "read_write"),
            ("head", "x", "read"),
        ],
        parameters: &[],
        compound: &[],
    });

    assert!(edges.contains(&triple("init", "head", "x")));
    assert!(edges.contains(&triple("body", "head", "x")));
    assert!(edges.contains(&triple("body", "body", "x")));
    assert!(edges.contains(&triple("init", "body", "x")));
}

fn coverage(cfg: &str, aliasing: &str) -> Coverage {
    let declare = |status: &str| json!({"status": status, "description": "stated"});
    serde_json::from_value(json!({
        "capabilities": {"aliasing": declare(aliasing), "exceptional-flow": declare("unsupported")},
        "layers": {"cfg": declare(cfg)},
    }))
    .unwrap()
}

#[test]
fn a_frontend_that_emits_no_flow_leaves_every_function_unknown_not_empty() {
    let function = bare(&[]);
    let derived = rust_flow(&coverage("supported", "supported"), &function);
    assert_eq!(derived.standing, Standing::Unknown);
    assert!(derived.data.is_none());

    let function = bare(DIAMOND);
    let derived = rust_flow(&coverage("unsupported", "supported"), &function);
    assert_eq!(derived.standing, Standing::Unknown);
    assert!(derived.control.is_empty());
}

#[test]
fn a_function_is_whole_when_its_tree_is_and_it_has_a_flow() {
    let function = bare(DIAMOND);
    let stated = |status: &str| {
        let entry = json!({"status": status, "description": "stated"});
        serde_json::from_value(entry).unwrap()
    };
    let covered = |ast: &str, cfg: &str, order: &str| {
        let mut coverage = coverage(cfg, "supported");
        coverage.layers.insert("ast".into(), stated(ast));
        let order = stated(order);
        coverage
            .capabilities
            .insert("evaluation-order".into(), order);
        coverage
    };
    let whole =
        |ast: &str, cfg: &str| super::flow::whole(&covered(ast, cfg, "supported"), &function);
    assert!(whole("supported", "supported"));
    assert!(whole("supported", "approximated"));
    assert!(!whole("approximated", "supported"));
    for absent in ["unsupported", "unknown", "not_applicable"] {
        assert!(!whole("supported", absent));
    }
    assert!(!super::flow::whole(
        &coverage("supported", "supported"),
        &function
    ));

    for order in ["approximated", "unsupported", "unknown"] {
        let coverage = covered("supported", "supported", order);
        assert!(!super::flow::whole(&coverage, &function), "{order}");
    }
    let mut unstated = covered("supported", "supported", "supported");
    unstated.capabilities.remove("evaluation-order");
    assert!(!super::flow::whole(&unstated, &function));

    // A function's own coverage comes before its unit's.
    let mut own = function.clone();
    let approximated = json!({"capabilities": {"evaluation-order":
        {"status": "approximated", "description": "stated"}}});
    own.coverage = serde_json::from_value(approximated).unwrap();
    let coverage = covered("supported", "supported", "supported");
    assert!(super::flow::whole(&coverage, &function));
    assert!(!super::flow::whole(&coverage, &own));
}

#[test]
fn flow_without_accesses_keeps_control_and_says_data_is_unknown() {
    let function = Shape {
        edges: DIAMOND,
        accesses: &[("after", "x", "read")],
        parameters: &[],
        compound: &[],
    }
    .function();
    let mut without = function.clone();
    without.accesses.clear();

    let derived = rust_flow(&coverage("supported", "supported"), &without);
    assert_eq!(derived.standing, Standing::Approximated);
    assert!(derived.data.is_none());
    assert_eq!(derived.control.len(), 2);
    assert_eq!(derived.execution.len(), 3);
}

#[test]
fn a_binding_a_raw_pointer_reaches_can_change_through_it() {
    let shape = Shape {
        edges: LINE,
        accesses: &[
            ("first", "x", "write"),
            // Taking an address reads the binding; a read and write would say more than that.
            ("second", "x", "read"),
            ("use", "x", "read"),
        ],
        parameters: &[],
        compound: &[],
    };
    let with_place = |mode: &str, language: &str| {
        let mut function = shape.function();
        function.places = vec![
            serde_json::from_value(json!({
                "id": "p", "node": "second", "root": {"symbol": "x"}, "path": [],
                "access": "read", "mode": mode,
            }))
            .unwrap(),
        ];
        flow_in(language, &coverage("supported", "supported"), &function)
    };

    let shared = with_place("shared", "rust");
    assert_eq!(shared.standing, Standing::Known, "{:?}", shared.reasons);

    let raw = with_place("raw", "rust");
    assert_eq!(raw.standing, Standing::Approximated);
    assert!(
        raw.reasons
            .iter()
            .any(|reason| reason.contains("a borrow, a capture"))
    );
    assert!(raw.data.unwrap().iter().all(|edge| edge.approximate));

    let in_cxx = with_place("raw", "cxx").reasons;
    let expected = "x can also change through a reference, a pointer, a lambda capture or a write to part of it";
    assert!(in_cxx.iter().any(|reason| reason == expected), "{in_cxx:?}");
}

#[test]
fn what_a_frontend_cannot_say_about_aliasing_is_recorded_and_unwinding_assumed_away() {
    let function = bare(DIAMOND);
    let known = rust_flow(&coverage("supported", "supported"), &function);
    assert_eq!(known.standing, Standing::Known);
    assert_eq!(known.assumptions.len(), 1);

    let unstated = rust_flow(&coverage("supported", "unknown"), &function);
    assert_eq!(unstated.standing, Standing::Approximated);
    assert_eq!(unstated.reasons.len(), 1);
}

mod return_values {
    use super::*;
    use crate::cpg::model::{Node, NodeKind};

    const NORMAL: &[(&str, &str, &str)] = &[
        (ENTRY, "expr", "normal"),
        ("expr", "ret", "normal"),
        ("ret", EXIT, "return"),
    ];

    fn returning(edges: &[(&'static str, &'static str, &'static str)]) -> Function {
        let mut function = bare(edges);
        function.definition = "def:py::m.total".into();
        let ret = function.nodes.iter_mut().find(|n| n.id == "ret").unwrap();
        ret.kind = NodeKind::Return;
        ret.children = vec!["expr".into()];
        let expr = function.nodes.iter_mut().find(|n| n.id == "expr").unwrap();
        expr.ty = Some("int".into());
        function
    }

    fn results(f: &Function) -> Vec<super::super::flow::ResultEdge> {
        rust_flow(&coverage("supported", "supported"), f).results
    }

    fn initial(f: &mut Function, value: Value) {
        f.extensions = Some(
            serde_json::from_value(json!({
                "py:initial-call":{"return":"ret", "expression":"expr", "value":value}
            }))
            .unwrap(),
        );
    }

    fn computed(f: &mut Function, ty: &str) {
        f.values.push(
            serde_json::from_value(json!({
                "node":"expr","type":ty,"value":{"kind":"integer","value":"5"}
            }))
            .unwrap(),
        );
    }

    #[test]
    fn a_cleanup_without_a_source_operand_does_not_supply_a_return_value() {
        let mut f = bare(&[
            (ENTRY, "callee", "normal"),
            ("callee", "receiver", "normal"),
            ("receiver", "cleanup", "normal"),
            ("cleanup", "ret", "normal"),
            ("ret", EXIT, "return"),
        ]);
        f.root = "ret".into();
        for node in &mut f.nodes {
            if node.id == "ret" {
                node.kind = NodeKind::Return;
                node.children = vec!["cleanup".into()];
                continue;
            }
            node.synthetic = true;
            node.provenance.origin = super::super::model::Origin::Desugaring;
            node.provenance.construct = Some("scope".into());
            if node.id == "cleanup" {
                node.children = vec!["callee".into(), "receiver".into()];
            } else {
                node.kind = NodeKind::Identifier;
            }
        }
        let coverage = coverage("supported", "supported");
        let flow = flow_in("sample", &coverage, &f);
        assert!(flow.results.is_empty());
        assert_eq!(flow.dominators["ret"], "cleanup");
        assert_eq!(flow.post_dominators["cleanup"], "ret");
        let receiver = f.nodes.iter_mut().find(|n| n.id == "receiver").unwrap();
        receiver.synthetic = false;
        receiver.provenance.origin = super::super::model::Origin::Source;
        receiver.provenance.construct = None;
        let wrapped = flow_in("sample", &coverage, &f);
        assert_eq!(wrapped.results.len(), 1);
        assert_eq!(wrapped.results[0].source, "cleanup");

        // A visible source child must not hide a broken sibling.
        node(&mut f, "cleanup").children[0] = "absent".into();
        assert!(flow_in("sample", &coverage, &f).results.is_empty());
    }

    fn return_with_cleanup() -> Function {
        let mut f = returning(&[
            (ENTRY, "expr", "normal"),
            ("expr", "callee", "normal"),
            ("callee", "cleanup", "normal"),
            ("cleanup", "ret", "normal"),
            ("ret", EXIT, "return"),
        ]);
        f.root = "ret".into();
        node(&mut f, "expr").kind = NodeKind::Identifier;
        node(&mut f, "ret").children.push("cleanup".into());
        node(&mut f, "cleanup").children.push("callee".into());
        node(&mut f, "callee").kind = NodeKind::Identifier;
        for id in ["callee", "cleanup"] {
            let child = node(&mut f, id);
            child.synthetic = true;
            child.provenance.origin = super::super::model::Origin::Desugaring;
            child.provenance.construct = Some("scope".into());
        }
        f
    }

    #[test]
    fn trailing_scope_calls_preserve_only_the_explicit_result_edge() {
        let mut f = return_with_cleanup();
        computed(&mut f, "int");
        let edges = results(&f);
        assert_eq!(edges.len(), 1);
        let edge = &edges[0];
        assert_eq!(edge.source, "expr");
        assert_eq!(edge.target, "ret");
        assert_eq!(edge.exit, EXIT);
        assert_eq!(edge.ty.as_deref(), Some("int"));
        assert!(edge.value.is_none() && edge.context.is_none());
    }

    #[test]
    fn trailing_children_must_be_scope_calls_on_the_return_path() {
        let altered: [fn(&mut Function); 5] = [
            |f| node(f, "callee").synthetic = false,
            |f| node(f, "cleanup").provenance.construct = None,
            |f| node(f, "cleanup").kind = NodeKind::Block,
            |f| node(f, "ret").children.reverse(),
            |f| node(f, "cleanup").children.push("missing".into()),
        ];
        for change in altered {
            let mut f = return_with_cleanup();
            change(&mut f);
            assert!(results(&f).is_empty());
        }
        let mut off_path = return_with_cleanup();
        off_path.cfg = returning(NORMAL).cfg;
        assert!(results(&off_path).is_empty());
    }

    #[test]
    fn a_scope_call_before_the_operand_is_not_a_trailing_cleanup() {
        let mut f = return_with_cleanup();
        assert_eq!(results(&f).len(), 1);

        // Both nodes still dominate the return. Only their order changed.
        f.cfg = returning(&[
            (ENTRY, "callee", "normal"),
            ("callee", "cleanup", "normal"),
            ("cleanup", "expr", "normal"),
            ("expr", "ret", "normal"),
            ("ret", EXIT, "return"),
        ])
        .cfg;
        assert!(results(&f).is_empty());
    }

    #[test]
    fn a_detached_cycle_cannot_establish_a_source_free_cleanup() {
        fn has_source(f: &Function) -> Result<bool, String> {
            let body = crate::cpg::tree::Body::new(f)?;
            body.has_source(body.node("cleanup")?)
        }

        let mut f = return_with_cleanup();
        assert_eq!(has_source(&f), Ok(false));

        // A stale pair of wrappers can point to each other while each still
        // has just one parent. Reject the cycle instead of walking forever.
        node(&mut f, "ret").children.truncate(1);
        let wrapper = node(&mut f, "callee");
        wrapper.kind = NodeKind::Block;
        wrapper.children.push("cleanup".into());
        assert!(has_source(&f).is_err());
    }

    #[test]
    fn a_scope_call_must_run_on_every_path_to_the_return() {
        let mut bypass = return_with_cleanup();
        bypass.cfg = returning(&[
            (ENTRY, "expr", "normal"),
            ("expr", "callee", "true"),
            ("expr", "ret", "false"),
            ("callee", "cleanup", "normal"),
            ("cleanup", "ret", "normal"),
            ("ret", EXIT, "return"),
        ])
        .cfg;
        assert!(results(&bypass).is_empty());
    }

    #[test]
    fn a_result_edge_needs_no_constant_and_survives_saved_run_replay() {
        let mut f = returning(NORMAL);
        assert!(results(&f)[0].value.is_none());
        computed(&mut f, "int");
        let flow = rust_flow(&coverage("supported", "supported"), &f);
        let saved = serde_json::to_value(&flow).unwrap();
        assert_eq!(
            saved["results"],
            json!([{"source":"expr","target":"ret","exit":EXIT,
            "type":"int","value":{"kind":"integer","value":"5"}}])
        );
        let restored: Derived = serde_json::from_value(saved).unwrap();
        assert_eq!(restored.results, flow.results);
    }

    #[test]
    fn first_call_is_scoped_to_one_branch_and_preserves_the_other() {
        let mut f = returning(&[
            (ENTRY, "test", "normal"),
            ("test", "expr", "true"),
            ("test", "other", "false"),
            ("other", EXIT, "return"),
            ("expr", "ret", "normal"),
            ("ret", EXIT, "return"),
        ]);
        let before = rust_flow(&coverage("supported", "supported"), &f);
        let dict = json!({"kind":"dict","items":[[{"kind":"string","value":"count"},{"kind":"integer","value":"1"}]]});
        initial(&mut f, dict.clone());
        let after = rust_flow(&coverage("supported", "supported"), &f);
        assert_eq!(before.dominators, after.dominators);
        assert_eq!(after.results[0].context.as_deref(), Some("py:initial-call"));
        assert_eq!(after.results[0].value.as_ref(), Some(&dict));
        f.definition = "def:other::total".into();
        assert!(results(&f)[0].value.is_none());
    }

    #[test]
    fn fresh_directory_results_retain_their_condition_in_saved_flow() {
        let mut f = returning(NORMAL);
        let key = "py:fresh-directory-call";
        let fact =
            json!({"return":"ret","expression":"expr","value":{"kind":"integer","value":"5"}});
        f.extensions = Some(serde_json::from_value(json!({(key):fact})).unwrap());
        let edge = &results(&f)[0];
        assert_eq!(edge.context.as_deref(), Some(key));
        assert_eq!(edge.value.as_ref(), Some(&fact["value"]));
        let saved = serde_json::to_value(edge).unwrap();
        assert_eq!(saved["context"], key);
        let restored: super::super::flow::ResultEdge = serde_json::from_value(saved).unwrap();
        assert_eq!(restored, *edge);

        f.extensions =
            Some(serde_json::from_value(json!({(key):fact,"py:initial-call":fact})).unwrap());
        assert!(results(&f)[0].value.is_none());
        f.extensions = Some(serde_json::from_value(json!({"py:other":fact})).unwrap());
        assert!(results(&f)[0].value.is_none());
    }

    #[test]
    fn an_incomplete_or_unrelated_directory_result_is_ignored() {
        let mut f = returning(NORMAL);
        for fact in [
            json!({"return":"ret","expression":"expr"}),
            json!({"return":"other","expression":"expr","value":{"kind":"unit"}}),
            json!({"return":"ret","expression":"expr","value":{"kind":"unknown"}}),
        ] {
            f.extensions =
                Some(serde_json::from_value(json!({"py:fresh-directory-call":fact})).unwrap());
            assert!(results(&f)[0].value.is_none());
        }
    }

    const ISOLATED: &str = "py:isolated-linux-call";
    /// Every invocation context, from the least restrictive.
    const CONTEXTS: [&str; 3] = ["py:initial-call", "py:fresh-directory-call", ISOLATED];

    /// The first-call record of `value` at this function's return.
    fn first(value: Value) -> Value {
        json!({"return":"ret","expression":"expr","value":value})
    }

    /// `function` carrying exactly these extensions.
    fn carrying(mut function: Function, extensions: Value) -> Function {
        function.extensions = Some(serde_json::from_value(extensions).unwrap());
        function
    }

    fn unknown(f: &Function) -> bool {
        let edge = &results(f)[0];
        edge.value.is_none() && edge.context.is_none()
    }

    #[test]
    fn isolated_results_retain_their_condition_in_saved_flow() {
        let five = json!({"kind":"integer","value":"5"});
        let f = carrying(returning(NORMAL), json!({(ISOLATED):first(five.clone())}));
        let flow = rust_flow(&coverage("supported", "supported"), &f);
        assert_eq!(flow.results.len(), 1);
        assert_eq!(flow.results[0].context.as_deref(), Some(ISOLATED));
        assert_eq!(flow.results[0].value.as_ref(), Some(&five));
        let saved = serde_json::to_value(&flow).unwrap();
        assert_eq!(saved["results"][0]["context"], ISOLATED);
        let restored: Derived = serde_json::from_value(saved).unwrap();
        assert_eq!(restored.results, flow.results);
        assert!(unknown(&returning(NORMAL)));
    }

    #[test]
    fn an_isolated_result_needs_a_zero_argument_python_function() {
        let unit = json!({(ISOLATED):first(json!({"kind":"unit"}))});
        let base = carrying(returning(NORMAL), unit);
        assert_eq!(results(&base)[0].context.as_deref(), Some(ISOLATED));
        let narrowed: [fn(&mut Function); 4] = [
            |f| f.definition = "def:other::total".into(),
            |f| f.signature.owner_type = Some("type:c".into()),
            |f| {
                let receiver = json!({"symbol":"self","type":"type:c"});
                f.signature.receiver = Some(serde_json::from_value(receiver).unwrap());
            },
            |f| {
                let parameter = json!({"position":0,"symbol":"p","type":"type:int"});
                f.signature.parameters = vec![serde_json::from_value(parameter).unwrap()];
            },
        ];
        for (index, narrow) in narrowed.iter().enumerate() {
            let mut f = base.clone();
            narrow(&mut f);
            assert!(unknown(&f), "narrowed {index}");
        }
    }

    #[test]
    fn contexts_exclude_each_other_even_with_duplicate_records() {
        let five = first(json!({"kind":"integer","value":"5"}));
        let six = first(json!({"kind":"integer","value":"6"}));
        for (index, context) in CONTEXTS.into_iter().enumerate() {
            let alone = carrying(returning(NORMAL), json!({(context):five}));
            assert_eq!(results(&alone)[0].context.as_deref(), Some(context));
            assert_eq!(results(&alone)[0].value.as_ref(), Some(&five["value"]));
            for other in &CONTEXTS[index + 1..] {
                for (left, right) in [(&five, &five), (&five, &six), (&six, &five)] {
                    let both = json!({(context):left, (*other):right});
                    let f = carrying(returning(NORMAL), both);
                    assert!(unknown(&f), "{context} {other}");
                }
            }
        }
        for record in [&five, &six] {
            let all = json!({(CONTEXTS[0]):five, (CONTEXTS[1]):five, (CONTEXTS[2]):record});
            assert!(unknown(&carrying(returning(NORMAL), all)));
        }
    }

    #[test]
    fn a_malformed_context_never_yields_to_another() {
        let valid = first(json!({"kind":"unit"}));
        let mut extra = valid.clone();
        extra["note"] = json!("isolated");
        let malformed = [
            Value::Null,
            json!("ret"),
            json!([valid]),
            json!({}),
            json!({"return":"ret","expression":"expr"}),
            json!({"return":"ret","expression":"expr","result":{"kind":"unit"}}),
            extra,
            first(json!({"kind":"unknown"})),
            json!({"return":"other","expression":"expr","value":{"kind":"unit"}}),
            json!({"return":"ret","expression":"other","value":{"kind":"unit"}}),
        ];
        for broken in CONTEXTS {
            for bad in &malformed {
                let alone = carrying(returning(NORMAL), json!({(broken):bad}));
                assert!(unknown(&alone), "{broken} {bad}");
                for other in CONTEXTS.into_iter().filter(|c| *c != broken) {
                    let both = json!({(broken):bad, (other):valid});
                    let f = carrying(returning(NORMAL), both);
                    assert!(unknown(&f), "{broken} {bad} {other}");
                }
            }
        }
    }

    #[test]
    fn only_the_exact_isolated_key_is_a_context() {
        let fact = first(json!({"kind":"unit"}));
        for key in [
            "py:isolated-linux",
            "py:isolated_linux_call",
            "py:Isolated-linux-call",
            "py:isolated-linux-call ",
            "go:isolated-linux-call",
            "isolated-linux-call",
        ] {
            let alone = carrying(returning(NORMAL), json!({(key):fact}));
            assert!(unknown(&alone), "{key}");
            // An unrelated extension neither answers nor competes with a context.
            let beside = carrying(returning(NORMAL), json!({(key):fact, (ISOLATED):fact}));
            assert_eq!(
                results(&beside)[0].context.as_deref(),
                Some(ISOLATED),
                "{key}"
            );
        }
    }

    #[test]
    fn an_isolated_result_never_makes_an_operand_unconditional() {
        let five = json!({"kind":"integer","value":"5"});
        let isolated = json!({(ISOLATED):first(five.clone())});
        // An agreeing ordinary value stands on its own, not on the condition.
        let mut direct = carrying(returning(NORMAL), isolated.clone());
        computed(&mut direct, "int");
        assert_eq!(results(&direct)[0].value.as_ref(), Some(&five));
        assert!(results(&direct)[0].context.is_none());
        // After cleanup only the invocation's result describes it, so the condition stays.
        let mut cleaned = carrying(cleanup(&[("clean", "finally", "normal")]), isolated.clone());
        computed(&mut cleaned, "int");
        assert_eq!(results(&cleaned)[0].context.as_deref(), Some(ISOLATED));
        assert_eq!(results(&cleaned)[0].value.as_ref(), Some(&five));
        cleaned.extensions = None;
        assert!(results(&cleaned).is_empty());
        // Duplicate ordinary values, one of another type, or one that disagrees: no answer.
        let mut duplicate = carrying(returning(NORMAL), isolated.clone());
        computed(&mut duplicate, "int");
        computed(&mut duplicate, "int");
        let mut mistyped = carrying(returning(NORMAL), isolated);
        computed(&mut mistyped, "str");
        let six = first(json!({"kind":"integer","value":"6"}));
        let mut disputed = carrying(returning(NORMAL), json!({(ISOLATED):six}));
        computed(&mut disputed, "int");
        for f in [duplicate, mistyped, disputed] {
            assert!(unknown(&f));
        }
    }

    #[test]
    fn an_isolated_result_alone_resumes_after_cleanup() {
        let empty = json!({"kind":"array","items":[]});
        let fact = first(empty.clone());
        let linear = &[("clean", "finally", "normal")];
        for f in [cleanup(linear), merged(RESUME)] {
            let edges = results(&carrying(f, json!({(ISOLATED):fact})));
            assert_eq!(edges.len(), 1);
            assert_eq!(edges[0].context.as_deref(), Some(ISOLATED));
            assert_eq!(edges[0].value.as_ref(), Some(&empty));
            assert_eq!(edges[0].exit, EXIT);
        }
        // A result after cleanup needs its one context; it has none where two overlap.
        for weaker in &CONTEXTS[..2] {
            let both = carrying(cleanup(linear), json!({(ISOLATED):fact, (*weaker):fact}));
            assert!(results(&both).is_empty(), "{weaker}");
        }
    }

    #[test]
    fn ambiguous_or_conflicting_values_do_not_reach_the_exit() {
        let mut f = returning(NORMAL);
        initial(&mut f, json!({"kind":"integer","value":"3"}));
        computed(&mut f, "str");
        assert!(results(&f)[0].value.is_none());
        f.values.clear();
        computed(&mut f, "int");
        assert!(results(&f)[0].value.is_none());
        f.extensions = None;
        computed(&mut f, "int");
        assert!(results(&f)[0].value.is_none());
    }

    #[test]
    fn no_edge_on_dead_paths_missing_operands_and_bypasses() {
        let mut dead = returning(&[
            (ENTRY, EXIT, "normal"),
            ("expr", "ret", "normal"),
            ("ret", EXIT, "return"),
        ]);
        assert!(results(&dead).is_empty());
        dead.cfg = returning(NORMAL).cfg;
        for node in &mut dead.nodes {
            node.children.clear();
        }
        assert!(results(&dead).is_empty());
        let bypass = returning(&[
            (ENTRY, "expr", "normal"),
            (ENTRY, "ret", "normal"),
            ("expr", "ret", "normal"),
            ("ret", EXIT, "return"),
        ]);
        assert!(results(&bypass).is_empty());
        let unwind = returning(&[
            (ENTRY, "expr", "normal"),
            ("expr", "ret", "normal"),
            ("ret", EXIT, "exception"),
        ]);
        assert!(results(&unwind).is_empty());
    }

    fn cleanup(extra: &[(&'static str, &'static str, &'static str)]) -> Function {
        let mut edges = NORMAL[..2].to_vec();
        edges.push(("ret", "clean", "return"));
        edges.extend_from_slice(extra);
        edges.push(("finally", EXIT, "return"));
        let mut f = returning(&edges);
        let end = f.nodes.iter_mut().find(|n| n.id == "finally").unwrap();
        end.kind = NodeKind::Block;
        end.original_kind = "Try.finally".into();
        initial(&mut f, json!({"kind":"array","items":[]}));
        f
    }

    #[test]
    fn pending_return_resumes_after_linear_cleanup() {
        let mut f = cleanup(&[("clean", "finally", "normal")]);
        let edges = results(&f);
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].context.as_deref(), Some("py:initial-call"));
        assert_eq!(edges[0].value, Some(json!({"kind":"array","items":[]})));
        assert_eq!(edges[0].exit, EXIT);
        f.extensions = None;
        computed(&mut f, "int");
        assert!(results(&f).is_empty());
    }

    #[test]
    fn cleanup_must_preserve_the_pending_return() {
        for extra in [
            vec![("clean", "finally", "exception")],
            vec![("clean", "finally", "normal"), ("clean", EXIT, "return")],
            vec![("clean", "clean", "normal")],
        ] {
            assert!(results(&cleanup(&extra)).is_empty());
        }
        let mut f = cleanup(&[("clean", "finally", "normal")]);
        let end = f.nodes.iter_mut().find(|n| n.id == "finally").unwrap();
        end.original_kind = "Block".into();
        assert!(results(&f).is_empty());
    }

    #[test]
    fn cleanup_cannot_replace_a_return_or_suspend_it() {
        let mut f = cleanup(&[("clean", "finally", "normal")]);
        let kinds = [
            NodeKind::Return,
            NodeKind::Yield,
            NodeKind::Unsupported,
            NodeKind::Extension,
        ];
        for kind in kinds {
            f.nodes.iter_mut().find(|n| n.id == "clean").unwrap().kind = kind;
            assert!(results(&f).is_empty());
        }
    }

    #[test]
    fn a_known_operand_keeps_its_invocation_context_across_cleanup() {
        let five = json!({"kind":"integer","value":"5"});
        let mut direct = returning(NORMAL);
        initial(&mut direct, five.clone());
        computed(&mut direct, "int");
        assert!(results(&direct)[0].context.is_none());
        let mut f = cleanup(&[("clean", "finally", "normal")]);
        initial(&mut f, five.clone());
        computed(&mut f, "int");
        let edges = results(&f);
        assert_eq!(edges[0].context.as_deref(), Some("py:initial-call"));
        assert_eq!(edges[0].value.as_ref(), Some(&five));
        initial(&mut f, json!({"kind":"integer","value":"6"}));
        assert!(results(&f).is_empty());
    }

    fn node<'f>(f: &'f mut Function, id: &str) -> &'f mut Node {
        f.nodes.iter_mut().find(|n| n.id == id).unwrap()
    }

    const STAR: (&str, &str) = ("py:star", "Starred");
    const KEYWORD: (&str, &str) = ("py:keyword", "keyword");

    /// The cleanup of `passing`: its callee, its operand, the argument and the call.
    const PASSING: &[(&str, &str, &str)] = &[
        ("clean", "xs", "normal"),
        ("xs", "star", "normal"),
        ("star", "call", "normal"),
        ("call", "finally", "normal"),
    ];

    /// `finally: clean(*xs)`, or `clean(**xs)` as a keyword: the argument evaluates its
    /// operand just before it, and the call after it passes it.
    fn passing((extension, original): (&str, &str)) -> Function {
        let mut f = cleanup(PASSING);
        let star = node(&mut f, "star");
        *star = Node {
            kind: NodeKind::Extension,
            original_kind: original.into(),
            extension: Some(extension.into()),
            children: vec!["xs".into()],
            ..star.clone()
        };
        let call = node(&mut f, "call");
        call.original_kind = "Call".into();
        call.children = vec!["clean".into(), "star".into()];
        f
    }

    #[test]
    fn an_unpacked_or_named_argument_resumes_the_return_as_its_call_does() {
        for form in [STAR, KEYWORD] {
            let edges = results(&passing(form));
            assert_eq!(edges.len(), 1, "{form:?}");
            assert_eq!(edges[0].context.as_deref(), Some("py:initial-call"));
            assert_eq!(edges[0].value, Some(json!({"kind":"array","items":[]})));
            assert_eq!(edges[0].exit, EXIT);
        }
        // `clean(finalizer=xs)` names its argument.
        let mut named = passing(KEYWORD);
        node(&mut named, "star").member = Some("finalizer".into());
        assert_eq!(results(&named).len(), 1);
        // Only the invocation's own result in a Python definition passes cleanup.
        let mut ordinary = passing(STAR);
        ordinary.extensions = None;
        computed(&mut ordinary, "int");
        assert!(results(&ordinary).is_empty());
        let mut foreign = passing(STAR);
        foreign.definition = "def:other::total".into();
        assert!(results(&foreign).is_empty());
    }

    #[test]
    fn cleanup_runs_no_other_extension() {
        for form in [
            // Suspension, a foreign or unqualified form, and forms that disagree.
            ("py:await", "Await"),
            ("go:star", "Starred"),
            ("star", "Starred"),
            ("py:star", "keyword"),
            ("py:keyword", "Starred"),
            ("py:star", "Starred.binding"),
        ] {
            assert!(results(&passing(form)).is_empty(), "{form:?}");
        }
        let mut unnamed = passing(STAR);
        node(&mut unnamed, "star").extension = None;
        assert!(results(&unnamed).is_empty());
        // The form on a node of another kind does not make it an argument.
        for kind in [NodeKind::Return, NodeKind::Yield, NodeKind::Unsupported] {
            let mut f = passing(STAR);
            node(&mut f, "star").kind = kind;
            assert!(results(&f).is_empty(), "{kind:?}");
        }
    }

    #[test]
    fn an_argument_passes_its_operand_to_a_call_later_in_the_cleanup() {
        let tampers: &[fn(&mut Function)] = &[
            // Its operand is not what ran just before it, or not its only child.
            |f| node(f, "star").children = vec!["clean".into()],
            |f| node(f, "star").children.clear(),
            |f| node(f, "star").children.push("clean".into()),
            // No call passes it, it is the callee, it is passed twice, or two nodes hold it.
            |f| node(f, "call").children = vec!["clean".into()],
            |f| node(f, "call").children = vec!["star".into(), "xs".into()],
            |f| node(f, "call").children.push("star".into()),
            |f| node(f, "clean").children.push("star".into()),
            // What holds it is a display, or a call by kind alone.
            |f| node(f, "call").kind = NodeKind::Array,
            |f| node(f, "call").original_kind = "List".into(),
            // The call that passes it ran before it.
            |f| {
                node(f, "call").children = vec!["clean".into()];
                let clean = node(f, "clean");
                clean.original_kind = "Call".into();
                clean.children = vec!["xs".into(), "star".into()];
            },
            // The call that passes it does not run in the cleanup.
            |f| {
                let mut other = node(f, "call").clone();
                other.id = "elsewhere".into();
                f.nodes.push(other);
                node(f, "call").children = vec!["clean".into()];
            },
            // Control leaves the argument another way, or reaches its call another way.
            |f| f.cfg = cleanup(&[PASSING, &[("star", EXIT, "exception")]].concat()).cfg,
            |f| f.cfg = cleanup(&[PASSING, &[("xs", "call", "normal")]].concat()).cfg,
        ];
        for (index, tamper) in tampers.iter().enumerate() {
            let mut f = passing(STAR);
            tamper(&mut f);
            assert!(results(&f).is_empty(), "tamper {index}");
        }
    }

    const RAISE: &str = "raise";

    /// A finally suite that a handler's return and an exception enter too. Its dispatch
    /// leaves by `resume` as well as by the return `cleanup` gives it.
    fn merged(resume: &[(&'static str, &'static str, &'static str)]) -> Function {
        let mut edges = vec![
            ("expr", "handler", "exception"),
            ("handler", "other", "true"),
            ("handler", "clean", "exception"),
            ("other", "clean", "return"),
            ("clean", "finally", "normal"),
        ];
        edges.extend_from_slice(resume);
        let mut f = cleanup(&edges);
        f.nodes.retain(|n| n.id != RAISE);
        let raise = json!({"id": RAISE, "kind": "exceptional"});
        f.cfg.exits.push(serde_json::from_value(raise).unwrap());
        f
    }

    const RESUME: &[(&str, &str, &str)] =
        &[("finally", RAISE, "exception"), ("finally", EXIT, "return")];

    #[test]
    fn a_merged_dispatch_resumes_each_pending_return_at_the_normal_exit() {
        let edges = results(&merged(RESUME));
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].context.as_deref(), Some("py:initial-call"));
        assert_eq!(edges[0].value, Some(json!({"kind":"array","items":[]})));
        assert_eq!(edges[0].exit, EXIT);
        // A pending exception that nothing catches may leave by no edge at all.
        assert_eq!(results(&merged(&RESUME[1..])).len(), 1);
    }

    #[test]
    fn a_merged_dispatch_resumes_only_what_entered_its_suite() {
        let [raise, back] = [RESUME[0], RESUME[1]];
        for resume in [
            // A pending return with no resumption of its own, one too many, or a raise
            // no pending exception accounts for.
            vec![raise],
            vec![raise, back, back],
            vec![raise, raise, back],
            // A return or exception that leaves anywhere but to its own exit.
            vec![raise, ("finally", RAISE, "return")],
            vec![back, ("finally", EXIT, "exception")],
            vec![back, ("finally", "handler", "exception")],
            // An ordinary branch, or a transfer that repeats a loop.
            vec![raise, back, ("finally", "other", "normal")],
            vec![raise, ("finally", EXIT, "return/back_edge")],
            // An arrival that is neither a return nor an exception, or one past the start.
            vec![raise, back, ("handler", "clean", "normal")],
            vec![raise, back, ("handler", "finally", "exception")],
        ] {
            assert!(results(&merged(&resume)).is_empty(), "{resume:?}");
        }
        let mut f = merged(RESUME);
        f.cfg.exits[1].kind = "process_termination".into();
        assert!(results(&f).is_empty());
    }

    const TAKER: &str = "with";

    /// `with manager: try: return expr finally: clean()`, where an exception from `expr` enters
    /// the cleanup as well. The call in the cleanup raises to `taker`, and so does the dispatch
    /// for that pending exception. `with` can carry on to the normal exit without the return.
    fn handled(
        taker: &'static str,
        extra: &[(&'static str, &'static str, &'static str)],
    ) -> Function {
        let mut edges = vec![
            ("expr", "clean", "exception"),
            ("clean", "finally", "normal"),
            ("clean", taker, "exception"),
            ("finally", taker, "exception"),
            (TAKER, "after", "normal"),
            ("after", EXIT, "normal"),
        ];
        edges.extend_from_slice(extra);
        cleanup(&edges)
    }

    #[test]
    fn a_taken_exception_abandons_the_return_without_redirecting_it() {
        let edges = results(&handled(TAKER, &[]));
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].context.as_deref(), Some("py:initial-call"));
        assert_eq!(edges[0].value, Some(json!({"kind":"array","items":[]})));
        assert_eq!(edges[0].exit, EXIT);
        // Only the invocation's own result passes cleanup.
        let mut ordinary = handled(TAKER, &[]);
        ordinary.extensions = None;
        computed(&mut ordinary, "int");
        assert!(results(&ordinary).is_empty());
        // With nothing around the statement to take it, the call raises out of the function.
        let out = merged(&[RESUME, &[("clean", RAISE, "exception")]].concat());
        assert_eq!(results(&out).len(), 1);
    }

    #[test]
    fn only_one_construct_apart_from_the_cleanup_takes_its_exceptions() {
        // An exit, the cleanup itself, or a second construct beside the first.
        let beside = [("clean", "outer", "exception"), ("outer", EXIT, "normal")];
        for f in [
            handled(EXIT, &[]),
            handled("clean", &[]),
            handled(TAKER, &beside),
        ] {
            assert!(results(&f).is_empty());
        }
        // Nothing the construct leads to enters the cleanup again.
        assert!(results(&handled(TAKER, &[("after", "expr", "normal")])).is_empty());
        // A raise no pending exception accounts for, or one that repeats a loop.
        for extra in [
            ("finally", TAKER, "exception"),
            ("clean", TAKER, "exception/back_edge"),
        ] {
            assert!(results(&handled(TAKER, &[extra])).is_empty(), "{extra:?}");
        }
    }

    #[test]
    fn no_partial_or_unbounded_first_result() {
        let mut f = returning(NORMAL);
        let mut nested = json!({"kind":"unit"});
        for _ in 0..17 {
            nested = json!({"kind":"array", "items":[nested]});
        }
        for val in [
            nested,
            json!({"kind":"tuple","items":[{"kind":"unknown"}]}),
            json!({"kind":"bool","value":"1"}),
            json!({"kind":"float","value":"nan"}),
            json!({"kind":"dict","items":[[]]}),
        ] {
            initial(&mut f, val);
            assert!(results(&f)[0].value.is_none());
        }
    }

    #[test]
    fn a_tuple_preserves_the_order_of_complete_scalar_operands() {
        let mut f = returning(&[
            (ENTRY, "left", "normal"),
            ("left", "right", "normal"),
            ("right", "expr", "normal"),
            ("expr", "ret", "normal"),
            ("ret", EXIT, "return"),
        ]);
        let tuple = f.nodes.iter_mut().find(|n| n.id == "expr").unwrap();
        tuple.kind = NodeKind::Tuple;
        tuple.children = vec!["left".into(), "right".into()];
        for (id, val) in [("right", "2"), ("left", "1")] {
            let node = f.nodes.iter_mut().find(|n| n.id == id).unwrap();
            node.ty = Some("int".into());
            f.values.push(
                serde_json::from_value(json!({
                    "node":id, "type":"int", "value":{"kind":"integer","value":val}
                }))
                .unwrap(),
            );
        }
        assert_eq!(
            results(&f)[0].value.as_ref().unwrap()["items"][0]["value"],
            "1"
        );
        f.values.pop();
        assert!(results(&f)[0].value.is_none());
    }
}
