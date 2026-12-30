//! `let t = …; let c = || …; … t.0 …`: which data edges a closure's partial change gives a
//! later read, for captures, bodies and reads the graph does and does not prove apart.

use super::super::super::model::{Coverage, Function, Producer, Unit};
use super::super::super::tree::Tables;
use super::super::derive;
use crate::runtime_bounds::contracts::Contracts;
use serde_json::{Value, json};

const PAIR: &str = "type:(pair, u8)";
const INNER: &str = "type:(u8, u8)";
const U8: &str = "type:u8";
/// `(u8, &mut u8)`: the second item can hold a borrow of the first.
const SIBLING: &str = "type:(u8, &mut u8)";
/// `(u8, (&mut u8,))`: the same, one tuple further down.
const NESTED: &str = "type:(u8, (&mut u8,))";
/// `(Cell<u8>, u8)`: the first item changes through a shared capture.
const MIXED: &str = "type:(Cell<u8>, u8)";

/// `t: ((u8, u8), u8)`, tuples holding references and a cell, a record and a reference.
fn unit() -> Unit {
    let types = json!([
        {"id": PAIR, "kind": "tuple", "spelling": "((u8, u8), u8)", "items": [INNER, U8]},
        {"id": INNER, "kind": "tuple", "spelling": "(u8, u8)", "items": [U8, U8]},
        {"id": U8, "kind": "integer", "spelling": "u8", "bits": 8, "signed": false},
        {"id": "type:&mut u8", "kind": "reference", "spelling": "&mut u8", "mode": "exclusive",
         "target": U8},
        {"id": SIBLING, "kind": "tuple", "spelling": "(u8, &mut u8)", "items": [U8, "type:&mut u8"]},
        {"id": "type:(&mut u8,)", "kind": "tuple", "spelling": "(&mut u8,)", "items": ["type:&mut u8"]},
        {"id": NESTED, "kind": "tuple", "spelling": "(u8, (&mut u8,))", "items": [U8, "type:(&mut u8,)"]},
        {"id": "type:Cell<u8>", "kind": "record", "spelling": "Cell<u8>",
         "fields": [{"name": "value", "type": U8}]},
        {"id": MIXED, "kind": "tuple", "spelling": "(Cell<u8>, u8)", "items": ["type:Cell<u8>", U8]},
        {"id": "type:S", "kind": "record", "spelling": "S",
         "fields": [{"name": "a", "type": U8}, {"name": "b", "type": U8}]},
        {"id": "type:&mut (pair, u8)", "kind": "reference", "spelling": "&mut ((u8, u8), u8)",
         "mode": "exclusive", "target": PAIR},
    ]);
    serde_json::from_value(json!({
        "id": "unit", "language": {"name": "rust", "version": "1"},
        "toolchain": {"name": "toolchain", "version": "1"},
        "target": {"triple": "target", "pointer_width": 64}, "configuration": [],
        "semantics": {"integer_overflow": "wrapping", "exceptions": "none"},
        "files": [], "namespaces": [], "imports": [], "definitions": [], "types": types,
        "values": [], "instances": [],
    }))
    .unwrap()
}

fn coverage() -> Coverage {
    let declare = |status: &str| json!({"status": status, "description": "stated"});
    serde_json::from_value(json!({
        "capabilities": {"aliasing": declare("approximated"),
                         "exceptional-flow": declare("unsupported")},
        "layers": {"cfg": declare("supported")},
    }))
    .unwrap()
}

fn producer(name: &str, version: &str) -> Producer {
    serde_json::from_value(json!({"name": name, "version": version, "namespace": "rust"})).unwrap()
}

fn step(index: u32, ty: &str) -> Value {
    json!({"kind": "field", "member_index": index, "type": ty})
}

fn deref(ty: &str) -> Value {
    json!({"kind": "deref", "type": ty})
}

fn capture(mode: &str, path: Value) -> Value {
    typed(mode, path, U8)
}

fn typed(mode: &str, path: Value, ty: &str) -> Value {
    json!({"symbol": "t", "mode": mode, "type": ty, "path": path})
}

fn node(id: &str, kind: &str, children: Vec<String>) -> Value {
    json!({"id": id, "kind": kind, "original_kind": kind, "children": children,
           "provenance": {"origin": "source"}})
}

fn typed_node(id: &str, kind: &str, ty: &str) -> Value {
    let mut node = node(id, kind, vec![]);
    node["type"] = json!(ty);
    node
}

/// What a case varies: the root's type, the first closure's captures and what its body holds
/// beside its update, the field accesses over the later read of `t` and the adjustments of that
/// read's name and outermost access, and a second closure's captures.
struct Case {
    root: &'static str,
    captures: Value,
    read: Vec<(u32, &'static str)>,
    adjustments: Option<Value>,
    outermost: Option<Value>,
    second: Option<Value>,
    /// Nodes in the closure's block beside its update, their accesses and references.
    beside: Vec<Value>,
    names: Vec<Value>,
    refs: Vec<Value>,
}

impl Case {
    fn new(captures: Value, read: &[(u32, &'static str)]) -> Self {
        Self {
            root: PAIR,
            captures,
            read: read.to_vec(),
            adjustments: None,
            outermost: None,
            second: None,
            beside: vec![],
            names: vec![],
            refs: vec![],
        }
    }

    /// `c`'s body: `{ t.… += 1; … }` along the field steps of its first capture.
    fn closure(&self) -> (Vec<Value>, Vec<Value>) {
        let name = typed_node("cn", "identifier", self.root);
        let mut nodes = vec![name];
        let mut top = "cn".to_owned();
        let first = self.captures[0]["path"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for (at, step) in first.iter().filter(|s| s["kind"] == "field").enumerate() {
            let id = format!("cf{at}");
            let mut access = node(&id, "field_access", vec![top]);
            access["member_index"] = step["member_index"].clone();
            access["type"] = step["type"].clone();
            nodes.push(access);
            top = id;
        }
        let mut update = node("cu", "compound_assignment", vec![top, "cl".into()]);
        update["type"] = json!("type:()");
        let mut block = vec!["cu".to_owned()];
        block.extend(
            self.beside
                .iter()
                .map(|n| n["id"].as_str().unwrap().to_owned()),
        );
        let mut closure = node("c", "closure", vec!["cb".into()]);
        closure["captures"] = self.captures.clone();
        nodes.extend([
            typed_node("cl", "literal", U8),
            update,
            node("cb", "block", block),
            closure,
        ]);
        nodes.extend(self.beside.iter().cloned());
        let mut accesses = vec![json!({"node": "cn", "symbol": "t", "mode": "read"})];
        accesses.extend(self.names.iter().cloned());
        (nodes, accesses)
    }

    /// The nodes, accesses and order of execution of `f`'s body.
    fn body(&self) -> (Vec<Value>, Vec<Value>, Vec<String>) {
        let (inner, inner_accesses) = self.closure();
        let mut name = typed_node("n", "identifier", self.root);
        if let Some(adjustments) = &self.adjustments {
            name["adjustments"] = adjustments.clone();
        }
        let mut nodes = vec![node("bind", "pattern_binding", vec![]), name];
        nodes.extend(inner);
        let mut accesses = vec![
            json!({"node": "bind", "symbol": "t", "mode": "write"}),
            json!({"node": "c", "symbol": "t", "mode": "read_write"}),
            json!({"node": "n", "symbol": "t", "mode": "read"}),
        ];
        accesses.extend(inner_accesses);
        let mut order: Vec<String> = ["entry", "bind", "c"].map(String::from).to_vec();
        if let Some(captures) = &self.second {
            let mut second = node("g", "closure", vec![]);
            second["captures"] = captures.clone();
            nodes.push(second);
            order.push("g".into());
            accesses.push(json!({"node": "g", "symbol": "t", "mode": "read"}));
        }
        order.push("n".into());
        let mut below = "n".to_owned();
        for (at, (index, ty)) in self.read.iter().enumerate() {
            let id = format!("a{at}");
            let mut access = node(&id, "field_access", vec![below]);
            access["member_index"] = json!(index);
            access["type"] = json!(ty);
            if let Some(adjustments) = self
                .outermost
                .as_ref()
                .filter(|_| at + 1 == self.read.len())
            {
                access["adjustments"] = adjustments.clone();
            }
            nodes.push(access);
            order.push(id.clone());
            below = id;
        }
        order.push("exit".into());
        (nodes, accesses, order)
    }

    fn function(&self) -> Function {
        let (nodes, accesses, order) = self.body();
        // The closure body's name resolves to the binding, as rustc's paths do.
        let mut refs = vec![json!({"node": "cn", "status": "resolved",
                                   "target": {"kind": "symbol", "id": "t"}})];
        refs.extend(self.refs.iter().cloned());
        let edges: Vec<Value> = order
            .windows(2)
            .enumerate()
            .map(|(at, pair)| {
                json!({"id": format!("e{at}"), "source": pair[0], "target": pair[1], "kind": "normal"})
            })
            .collect();
        let span = json!({"file": "file", "start": 0, "end": 1});
        serde_json::from_value(json!({
            "id": "fn:f", "definition": "def:f", "name": "f", "span": span,
            "signature": {"span": span, "parameters": [], "result": "type:unit", "generics": [],
                          "lifetimes": [], "outlives": [], "modifiers": []},
            "root": "bind", "nodes": nodes,
            "cfg": {"entry": "entry", "exits": [{"id": "exit", "kind": "normal"}], "edges": edges},
            "symbols": [{"id": "t", "name": "t", "kind": "local", "scope": "f", "mutable": true,
                         "node": "bind", "type": self.root}],
            "accesses": accesses, "refs": refs, "places": [], "values": [],
        }))
        .unwrap()
    }

    /// The sources of the edges into the later read of `t`, and into the second closure.
    fn reaching(&self, producer: Option<Producer>) -> (Vec<String>, Vec<String>) {
        let unit = unit();
        let tables = match producer {
            Some(producer) => Tables::for_producer(&unit, &producer).unwrap(),
            None => Tables::new(&unit).unwrap(),
        };
        let function = self.function();
        let derived = derive(&coverage(), &function, &tables);
        assert!(
            derived
                .reasons
                .iter()
                .any(|reason| reason.starts_with("t can also change"))
        );
        let data = derived.data.unwrap();
        let into = |target: &str| -> Vec<String> {
            let edges = data.iter().filter(|edge| edge.target == target);
            edges.map(|edge| edge.source.clone()).collect()
        };
        (into("n"), into("g"))
    }

    fn sources(&self) -> Vec<String> {
        self.reaching(Some(producer("rstyle-driver", "0.1.0"))).0
    }
}

const BOTH: [&str; 2] = ["bind", "c"];

/// `t.0.0`, a scalar apart from `t.1`.
const FIRST: [(u32, &str); 2] = [(0, INNER), (0, U8)];

#[test]
fn a_read_of_the_item_a_closure_changes_keeps_its_edge_and_another_scalar_item_loses_it() {
    let changed = json!([capture("exclusive", json!([step(1, U8)]))]);
    let read = |path: &[(u32, &'static str)]| Case::new(changed.clone(), path).sources();

    assert_eq!(read(&[(1, U8)]), BOTH);
    assert_eq!(read(&FIRST), ["bind"]);
    assert_eq!(read(&[(0, INNER), (1, U8)]), ["bind"]);
    // `t.0` as a whole is no scalar.
    assert_eq!(read(&[(0, INNER)]), BOTH);
}

#[test]
fn nested_items_part_where_the_paths_differ() {
    let nested = json!([capture("exclusive", json!([step(0, INNER), step(1, U8)]))]);
    let read = |path: &[(u32, &'static str)]| Case::new(nested.clone(), path).sources();

    assert_eq!(read(&FIRST), ["bind"]);
    assert_eq!(read(&[(1, U8)]), ["bind"]);
    assert_eq!(read(&[(0, INNER), (1, U8)]), BOTH);
    assert_eq!(read(&[(0, INNER)]), BOTH);
}

#[test]
fn only_the_producer_and_version_its_contract_names_get_the_refinement() {
    let case = Case::new(json!([capture("exclusive", json!([step(1, U8)]))]), &FIRST);
    assert_eq!(case.sources(), ["bind"]);
    assert_eq!(case.reaching(None).0, BOTH);
    for (name, version) in [
        ("another-frontend", "0.1.0"),
        ("rstyle-driver", "0.2.0"),
        ("rstyle-driver", "0.1"),
    ] {
        let other = Some(producer(name, version));
        assert_eq!(case.reaching(other).0, BOTH, "{name} {version}");
    }

    let contracts = Contracts::embedded();
    let profile = contracts.projected_flow("rust").unwrap();
    assert!(profile.disjoint.contains(&super::Projection::TupleField));
    let chosen = |version| {
        let profiles = contracts.profiles("rust", &producer("rstyle-driver", version));
        profiles.projected_flow.is_some()
    };
    assert!(chosen("0.1.0"));
    assert!(!chosen("0.0.9"));
    for language in ["go", "cxx", "py"] {
        assert!(contracts.projected_flow(language).is_none());
    }
}

#[test]
fn a_contract_may_name_only_projections_core_knows() {
    let file = |disjoint: &str| {
        format!(
            "schema = \"rstyle.library-contracts/1\"\nnamespace = \"rust\"\n[projected_flow]\n\
             producer = {{ name = \"p\", versions = [\"1\"] }}\ndisjoint = [{disjoint}]\n"
        )
    };
    assert!(Contracts::parse_all(&[&file("\"tuple_field\"")]).is_ok());
    assert!(Contracts::parse_all(&[&file("\"record_field\"")]).is_err());
    let twice = file("\"tuple_field\"");
    assert!(Contracts::parse_all(&[&twice, &twice]).is_err());
}

#[test]
fn a_capture_that_is_not_one_complete_exclusive_scalar_item_keeps_every_edge() {
    let read = &[(1, U8)];
    let item = || json!([step(0, INNER), step(0, U8)]);
    assert_eq!(
        Case::new(json!([capture("exclusive", item())]), read).sources(),
        ["bind"]
    );
    let other_root = json!({"symbol": "r", "mode": "unique", "type": U8, "path": [deref(U8)]});
    let whole = [
        // Shared, unique and by-value captures.
        json!([capture("shared", item())]),
        json!([capture("unique", item())]),
        json!([capture("value", item())]),
        // The whole binding, a dereference first or last, an index.
        json!([capture("exclusive", json!([]))]),
        json!([capture(
            "exclusive",
            json!([deref(PAIR), step(0, INNER), step(0, U8)])
        )]),
        json!([capture(
            "exclusive",
            json!([step(0, INNER), step(0, U8), deref(U8)])
        )]),
        json!([capture("exclusive", json!([{"kind": "index", "type": U8}]))]),
        // A step's type that isn't the item's, a position past the items, no scalar at the end,
        // and a capture whose type isn't what its path reaches.
        json!([capture("exclusive", json!([step(0, U8)]))]),
        json!([capture("exclusive", json!([step(2, U8)]))]),
        json!([typed("exclusive", json!([step(0, INNER)]), INNER)]),
        json!([typed("exclusive", item(), INNER)]),
        // A second capture of the binding, mixed or exclusive, and a capture of another root.
        json!([
            capture("exclusive", item()),
            capture("shared", json!([step(0, INNER), step(1, U8)]))
        ]),
        json!([
            capture("exclusive", item()),
            capture("exclusive", json!([step(0, INNER), step(1, U8)]))
        ]),
        json!([capture("exclusive", item()), other_root]),
    ];
    for captures in whole {
        let case = Case::new(captures.clone(), read);
        assert_eq!(case.sources(), BOTH, "{captures}");
    }
}

#[test]
fn a_change_or_read_through_a_reference_held_in_the_tuple_keeps_every_edge() {
    // `t.1 = &mut t.0; let mut f = || *t.1 += 1;`, rustc's capture and the one cut at the
    // dereference, then the same one tuple further down.
    let through = json!([step(1, "type:&mut u8"), deref(U8)]);
    let cut = json!([typed(
        "exclusive",
        json!([step(1, "type:&mut u8")]),
        "type:&mut u8"
    )]);
    let sibling = [
        json!([capture("unique", through.clone())]),
        json!([capture("exclusive", through)]),
        cut,
    ];
    for captures in sibling {
        let case = Case {
            root: SIBLING,
            ..Case::new(captures.clone(), &[(0, U8)])
        };
        assert_eq!(case.sources(), BOTH, "{captures}");
    }
    let nested = json!([
        step(1, "type:(&mut u8,)"),
        step(0, "type:&mut u8"),
        deref(U8)
    ]);
    let case = Case {
        root: NESTED,
        ..Case::new(json!([capture("unique", nested)]), &[(0, U8)])
    };
    assert_eq!(case.sources(), BOTH);
    // `f` changes `t.0`; the read is the borrow in `t.1`, as `*t.1` reads it.
    let case = Case {
        root: SIBLING,
        ..Case::new(
            json!([capture("exclusive", json!([step(0, U8)]))]),
            &[(1, "type:&mut u8")],
        )
    };
    assert_eq!(case.sources(), BOTH);
}

#[test]
fn a_change_through_a_shared_capture_keeps_every_edge() {
    // `t.0.set(2); t.1 += 1`, then only `t.0.set(2)`, each read by `t.0.get()`.
    let cell = || typed("shared", json!([step(0, "type:Cell<u8>")]), "type:Cell<u8>");
    let auto_ref = json!([{"kind": "auto_ref", "mode": "shared", "target": "type:&Cell<u8>"}]);
    for captures in [
        json!([cell(), capture("exclusive", json!([step(1, U8)]))]),
        json!([cell()]),
    ] {
        let case = Case {
            root: MIXED,
            outermost: Some(auto_ref.clone()),
            ..Case::new(captures.clone(), &[(0, "type:Cell<u8>")])
        };
        assert_eq!(case.sources(), BOTH, "{captures}");
    }
}

#[test]
fn a_read_that_is_not_one_complete_unadjusted_scalar_item_sees_the_whole_binding() {
    let captures = json!([capture("exclusive", json!([step(1, U8)]))]);
    let auto_deref = json!([{"kind": "auto_deref", "target": PAIR}]);
    let auto_ref = json!([{"kind": "auto_ref", "mode": "shared", "target": "type:&u8"}]);
    let reads = [
        Case::new(captures.clone(), &[]),
        Case {
            adjustments: Some(auto_deref),
            ..Case::new(captures.clone(), &FIRST)
        },
        Case {
            outermost: Some(auto_ref),
            ..Case::new(captures.clone(), &FIRST)
        },
        Case {
            root: "type:&mut (pair, u8)",
            ..Case::new(captures.clone(), &FIRST)
        },
        Case::new(captures.clone(), &[(0, U8)]),
        Case::new(captures.clone(), &[(0, INNER)]),
        Case {
            root: "type:S",
            ..Case::new(captures, &[(0, U8)])
        },
    ];
    for case in reads {
        assert_eq!(case.sources(), BOTH, "{:?}", case.read);
    }
}

#[test]
fn a_closure_whose_body_reaches_anything_but_its_capture_keeps_every_edge() {
    let captures = json!([capture("exclusive", json!([step(1, U8)]))]);
    assert_eq!(Case::new(captures.clone(), &FIRST).sources(), ["bind"]);
    let read = |id: &str, symbol: &str| json!({"node": id, "symbol": symbol, "mode": "read"});
    let mut adjusted = typed_node("x", "identifier", PAIR);
    adjusted["adjustments"] = json!([{"kind": "auto_deref", "target": PAIR}]);
    let mut operator = node("x", "operator", vec!["y".into()]);
    operator["type"] = json!(U8);
    let mut nested = node("x", "closure", vec![]);
    nested["captures"] = captures.clone();
    let mut modified = node("x", "block", vec![]);
    modified["modifiers"] = json!(["unsafe"]);
    let referring = json!({"node": "x", "status": "unresolved"});
    let resolved = |target: Value| json!({"node": "cn", "status": "resolved", "target": target});
    let elsewhere = resolved(json!({"kind": "symbol", "id": "p"}));
    let definition = resolved(json!({"kind": "definition", "id": "def:g"}));
    let mut dispatched = resolved(json!({"kind": "symbol", "id": "t"}));
    dispatched["dispatch"] = json!("static");
    let literal = || vec![typed_node("x", "literal", U8)];
    let bodies = [
        // A call, another name, an adjusted name, a dereference of a reference, a nested
        // closure, an unsafe block, a node referring to anything, and the captured name
        // also resolved to another binding, to a definition or through a dispatch.
        (vec![typed_node("x", "call", "type:()")], vec![], vec![]),
        (
            vec![typed_node("x", "identifier", U8)],
            vec![read("x", "p")],
            vec![],
        ),
        (vec![adjusted], vec![read("x", "t")], vec![]),
        (
            vec![operator, typed_node("y", "identifier", "type:&mut u8")],
            vec![read("y", "t")],
            vec![],
        ),
        (vec![nested], vec![], vec![]),
        (vec![modified], vec![], vec![]),
        (literal(), vec![], vec![referring]),
        (literal(), vec![], vec![elsewhere]),
        (literal(), vec![], vec![definition]),
        (literal(), vec![], vec![dispatched]),
    ];
    for (beside, names, refs) in bodies {
        let case = Case {
            beside,
            names,
            refs,
            ..Case::new(captures.clone(), &FIRST)
        };
        assert_eq!(case.sources(), BOTH, "{:?}", case.beside);
    }
}

#[test]
fn a_second_closure_reading_another_scalar_item_does_not_see_the_first_ones_change() {
    let case = |second: Value| Case {
        second: Some(second),
        ..Case::new(
            json!([capture("exclusive", json!([step(1, U8)]))]),
            &[(1, U8)],
        )
    };
    let seen = |second: Value| {
        case(second)
            .reaching(Some(producer("rstyle-driver", "0.1.0")))
            .1
    };
    let first = || json!([step(0, INNER), step(0, U8)]);

    assert_eq!(seen(json!([capture("shared", first())])), ["bind"]);
    assert_eq!(seen(json!([capture("value", first())])), ["bind"]);
    assert_eq!(seen(json!([capture("shared", json!([step(1, U8)]))])), BOTH);
    assert_eq!(
        seen(json!([typed("shared", json!([step(0, INNER)]), INNER)])),
        BOTH
    );
    let two = json!([
        capture("shared", first()),
        capture("shared", json!([step(0, INNER), step(1, U8)]))
    ]);
    assert_eq!(seen(two), BOTH);
}
