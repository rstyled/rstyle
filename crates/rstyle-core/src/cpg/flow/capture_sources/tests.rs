//! `let t = …; if … { t = … } let c = || { … t … }; t = …;`: what each slot of `c` holds, where
//! it comes from and which reads of the body see it, for environments, paths, reads and
//! producers the graph and the contract do and do not prove.

use super::super::super::model::{Coverage, Function, Producer, Unit};
use super::super::super::tree::Tables;
use super::super::derive;
use super::{CaptureSource, SlotUse, Step, Storage};
use crate::runtime_bounds::contracts::Contracts;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const U8: &str = "type:u8";
const PAIR: &str = "type:(u8, u8)";
const DROP: &str = "type:D";
const MIXED: &str = "type:(u8, D)";
const BOXED: &str = "type:Box<(u8, u8)>";
const SHARED: &str = "type:&(u8, u8)";
const EXCLUSIVE: &str = "type:&mut (u8, u8)";
const SHARED_U8: &str = "type:&u8";
const EXCLUSIVE_U8: &str = "type:&mut u8";
const ARRAY: &str = "type:[u8; 2]";
const RAW: &str = "type:*const u8";
/// What the outer flow defines `t` with before the closure: its binding, and a branch.
const STORED: [&str; 2] = ["bind", "w"];

fn types(environment: &[&str]) -> Value {
    json!([
        {"id": U8, "kind": "integer", "spelling": "u8", "bits": 8, "signed": false},
        {"id": "type:usize", "kind": "integer", "spelling": "usize", "bits": 64, "signed": false},
        {"id": PAIR, "kind": "tuple", "spelling": "(u8, u8)", "items": [U8, U8]},
        {"id": "type:S", "kind": "record", "spelling": "S", "fields": [{"name": "0", "type": U8}]},
        {"id": "type:C", "kind": "record", "spelling": "C", "modifiers": ["rust:copy"],
         "fields": [{"name": "0", "type": U8}]},
        {"id": DROP, "kind": "record", "spelling": "D", "modifiers": ["rust:needs-drop"],
         "fields": [{"name": "0", "type": U8}]},
        {"id": MIXED, "kind": "tuple", "spelling": "(u8, D)", "items": [U8, DROP]},
        {"id": BOXED, "kind": "pointer", "spelling": "Box<(u8, u8)>", "mode": "owned",
         "target": PAIR},
        {"id": SHARED, "kind": "reference", "spelling": "&(u8, u8)", "mode": "shared", "target": PAIR},
        {"id": EXCLUSIVE, "kind": "reference", "spelling": "&mut (u8, u8)", "mode": "exclusive",
         "target": PAIR},
        {"id": SHARED_U8, "kind": "reference", "spelling": "&u8", "mode": "shared", "target": U8},
        {"id": EXCLUSIVE_U8, "kind": "reference", "spelling": "&mut u8", "mode": "exclusive",
         "target": U8},
        {"id": ARRAY, "kind": "sequence", "spelling": "[u8; 2]", "element": U8, "fixed": true,
         "length": 2},
        {"id": RAW, "kind": "pointer", "spelling": "*const u8", "mode": "raw", "target": U8},
        {"id": "type:env", "kind": "tuple", "spelling": "env", "items": environment},
        {"id": "type:closure", "kind": "closure", "spelling": "closure", "environment": "type:env",
         "parameters": [], "result": "type:()"},
    ])
}

fn unit(language: &str, environment: &[&str]) -> Unit {
    serde_json::from_value(json!({
        "id": "unit", "language": {"name": language, "version": "1"},
        "toolchain": {"name": "toolchain", "version": "1"},
        "target": {"triple": "target", "pointer_width": 64}, "configuration": [],
        "semantics": {"integer_overflow": "wrapping", "exceptions": "none"},
        "files": [], "namespaces": [], "imports": [], "definitions": [],
        "types": types(environment), "values": [], "instances": [],
    }))
    .unwrap()
}

fn coverage(ast: &str) -> Coverage {
    let declare = |status: &str| json!({"status": status, "description": "stated"});
    serde_json::from_value(json!({
        "capabilities": {"aliasing": declare("approximated"), "resolution": declare("approximated"),
                         "exceptional-flow": declare("unsupported")},
        "layers": {"cfg": declare("supported"), "ast": declare(ast)},
    }))
    .unwrap()
}

fn producer(name: &str, version: &str, namespace: &str) -> Producer {
    serde_json::from_value(json!({"name": name, "version": version, "namespace": namespace}))
        .unwrap()
}

fn node(id: &str, kind: &str, children: &[&str]) -> Value {
    json!({"id": id, "kind": kind, "original_kind": kind, "children": children,
           "provenance": {"origin": "source"}})
}

fn typed(id: &str, kind: &str, ty: &str, children: &[&str]) -> Value {
    let mut node = node(id, kind, children);
    node["type"] = json!(ty);
    node
}

fn field(index: u32, ty: &str) -> Value {
    json!({"kind": "field", "member_index": index, "type": ty})
}

fn capture(mode: &str, ty: &str, path: Value) -> Value {
    json!({"symbol": "t", "mode": mode, "type": ty, "path": path})
}

/// One projection over a read's name.
#[derive(Clone, Copy)]
enum Over {
    Field(u32, &'static str),
    Index(&'static str),
}

/// A read of `t` in the body: its name's adjustments, the projections over it, whether its
/// outermost node also writes and the borrow taken of it, by the borrow's type.
#[derive(Clone)]
struct Read {
    id: &'static str,
    adjustments: Option<Value>,
    over: Vec<Over>,
    writes: bool,
    borrow: Option<&'static str>,
}

impl Read {
    fn new(id: &'static str, over: &[Over]) -> Self {
        Self {
            id,
            adjustments: None,
            over: over.to_vec(),
            writes: false,
            borrow: None,
        }
    }

    fn derefs(mut self, target: &str) -> Self {
        self.adjustments = Some(json!([{"kind": "auto_deref", "target": target}]));
        self
    }

    /// The read's nodes in the order they run, its accesses and its name's reference.
    fn parts(&self, root: &str) -> (Vec<Value>, Vec<Value>, Value) {
        let name = format!("{}.n", self.id);
        let mut named = typed(&name, "identifier", root, &[]);
        if let Some(adjustments) = &self.adjustments {
            named["adjustments"] = adjustments.clone();
        }
        let mut nodes = vec![named];
        let mut accesses = vec![json!({"node": name, "symbol": "t", "mode": "read"})];
        let mut below = name.clone();
        for (at, over) in self.over.iter().enumerate() {
            let id = format!("{}.{at}", self.id);
            let projection = match *over {
                Over::Field(index, ty) => {
                    let mut access = typed(&id, "field_access", ty, &[&below]);
                    access["member_index"] = json!(index);
                    access
                }
                Over::Index(ty) => {
                    let position = format!("{id}.i");
                    nodes.push(typed(&position, "literal", "type:usize", &[]));
                    typed(&id, "index_access", ty, &[&below, &position])
                }
            };
            nodes.push(projection);
            below = id;
        }
        if self.writes {
            accesses.push(json!({"node": below, "symbol": "t", "mode": "read_write"}));
        }
        if let Some(ty) = self.borrow {
            nodes.push(typed(&format!("{}.b", self.id), "reference", ty, &[&below]));
        }
        let reference = json!({"node": name, "status": "resolved",
                               "target": {"kind": "symbol", "id": "t"}});
        (nodes, accesses, reference)
    }

    fn top(&self) -> String {
        match (self.borrow, self.over.len()) {
            (Some(_), _) => format!("{}.b", self.id),
            (None, 0) => format!("{}.n", self.id),
            (None, length) => format!("{}.{}", self.id, length - 1),
        }
    }
}

/// What a case varies: `t`'s type, the closure's captures and environment, the reads in its
/// body, and anything else in the body or the outer flow.
struct Case {
    root: &'static str,
    captures: Value,
    environment: Vec<&'static str>,
    reads: Vec<Read>,
    /// Nodes in the closure's block beside its reads, with their accesses and references.
    beside: Vec<Value>,
    accesses: Vec<Value>,
    refs: Vec<Value>,
    places: Vec<Value>,
}

impl Case {
    fn new(root: &'static str, captures: Value, environment: &[&'static str]) -> Self {
        Self {
            root,
            captures,
            environment: environment.to_vec(),
            reads: vec![],
            beside: vec![],
            accesses: vec![],
            refs: vec![],
            places: vec![],
        }
    }

    fn read(mut self, read: Read) -> Self {
        self.reads.push(read);
        self
    }

    /// The closure's nodes, accesses, references and its own flow.
    fn closure(&self) -> (Vec<Value>, Vec<Value>, Vec<Value>, Value) {
        let (mut nodes, mut accesses, mut refs) =
            (vec![], self.accesses.clone(), self.refs.clone());
        let mut block = vec![];
        for read in &self.reads {
            let (more, reading, reference) = read.parts(self.root);
            nodes.extend(more);
            accesses.extend(reading);
            refs.push(reference);
            block.push(read.top());
        }
        nodes.extend(self.beside.iter().cloned());
        block.extend(
            self.beside
                .iter()
                .map(|n| n["id"].as_str().unwrap().to_owned()),
        );
        let mut order: Vec<String> = vec!["c:entry".into()];
        order.extend(nodes.iter().map(|n| n["id"].as_str().unwrap().to_owned()));
        order.extend(["cb".into(), "c:exit".into()]);
        let block: Vec<&str> = block.iter().map(String::as_str).collect();
        nodes.push(node("cb", "block", &block));
        let flow = json!({"node": "c", "entry": "c:entry",
                          "exits": [{"id": "c:exit", "kind": "normal"}], "edges": edges(&order)});
        (nodes, accesses, refs, flow)
    }

    fn function(&self) -> Function {
        let (inner, inner_accesses, refs, flow) = self.closure();
        let mut closure = typed("c", "closure", "type:closure", &["cb"]);
        closure["captures"] = self.captures.clone();
        let mut nodes = vec![
            node("bind", "pattern_binding", &[]),
            typed("cond", "literal", U8, &[]),
            typed("w", "identifier", self.root, &[]),
            closure,
            typed("after", "identifier", self.root, &[]),
        ];
        nodes.extend(inner);
        let write = |node: &str| json!({"node": node, "symbol": "t", "mode": "write"});
        let mut accesses = vec![write("bind"), write("w"), write("after")];
        accesses.push(json!({"node": "c", "symbol": "t", "mode": "read"}));
        accesses.extend(inner_accesses);
        let mut outer = edges(&["entry", "bind", "cond", "w", "c", "after", "exit"]);
        outer.push(json!({"id": "skip", "source": "cond", "target": "c", "kind": "normal"}));
        let span = json!({"file": "file", "start": 0, "end": 1});
        serde_json::from_value(json!({
            "id": "fn:f", "definition": "def:f", "name": "f", "span": span,
            "signature": {"span": span, "parameters": [], "result": "type:()", "generics": [],
                          "lifetimes": [], "outlives": [], "modifiers": []},
            "root": "bind", "nodes": nodes,
            "cfg": {"entry": "entry", "exits": [{"id": "exit", "kind": "normal"}], "edges": outer,
                    "closures": [flow]},
            "symbols": [{"id": "t", "name": "t", "kind": "local", "scope": "f", "mutable": true,
                         "node": "bind", "type": self.root}],
            "accesses": accesses, "refs": refs, "places": self.places, "values": [],
        }))
        .unwrap()
    }

    fn derived(&self, producer: &Producer, (language, ast): (&str, &str)) -> super::super::Derived {
        let unit = unit(language, &self.environment);
        let tables = Tables::for_producer(&unit, producer).unwrap();
        derive(&coverage(ast), &self.function(), &tables)
    }

    /// What the function's flow says of the closure's slots, under the Rust driver's contract.
    fn sources(&self) -> Vec<CaptureSource> {
        let rust = producer("rstyle-driver", "0.1.0", "rust");
        let mut derived = self.derived(&rust, ("rust", "supported"));
        derived.capture_sources.remove("c").unwrap_or_default()
    }
}

fn edges<S: AsRef<str>>(order: &[S]) -> Vec<Value> {
    let pairs = order.windows(2).enumerate();
    let edge = |(at, pair): (usize, &[S])| {
        json!({"id": format!("e{at}"), "source": pair[0].as_ref(), "target": pair[1].as_ref(),
               "kind": "normal"})
    };
    pairs.map(edge).collect()
}

fn source(storage: Storage, whole: bool, stored: &[&str], uses: Vec<SlotUse>) -> CaptureSource {
    CaptureSource {
        symbol: "t".into(),
        slot: 0,
        storage,
        whole,
        stored: stored.iter().map(|s| s.to_string()).collect(),
        uses,
    }
}

fn slot_use(node: &str, projections: &[Step], sources: &[&str]) -> SlotUse {
    SlotUse {
        node: node.into(),
        projections: projections.to_vec(),
        sources: sources.iter().map(|s| s.to_string()).collect(),
    }
}

/// `move || t.0` on `t: (u8, u8)`: a copy of the item, read as construction stored it.
fn copied_item() -> Case {
    let captures = json!([capture("value", U8, json!([field(0, U8)]))]);
    Case::new(PAIR, captures, &[U8]).read(Read::new("r", &[Over::Field(0, U8)]))
}

#[test]
fn a_read_only_copied_item_sees_the_definitions_that_reach_construction() {
    let expected = source(
        Storage::Copy,
        false,
        &STORED,
        vec![slot_use("r.0", &[], &STORED)],
    );
    assert_eq!(copied_item().sources(), [expected]);
}

#[test]
fn a_write_without_a_node_cannot_be_ruled_out_of_the_closure() {
    let mut case = copied_item();
    assert_eq!(case.sources()[0].uses[0].sources, STORED);
    case.accesses
        .push(json!({"node": "missing", "symbol": "t", "mode": "write"}));
    assert!(case.sources().is_empty());
}

#[test]
fn a_body_that_writes_or_borrows_to_change_the_slot_gives_its_reads_no_sources() {
    let mut writes = copied_item();
    writes.reads[0].writes = true;
    let expected = source(
        Storage::Copy,
        false,
        &STORED,
        vec![slot_use("r.0", &[], &[])],
    );
    assert_eq!(writes.sources(), [expected]);

    let mut placed = copied_item();
    placed
        .places
        .push(json!({"id": "p", "node": "r.0", "root": {"symbol": "t"},
                              "path": [{"field": "0"}], "access": "read", "mode": "exclusive"}));
    assert!(placed.sources()[0].uses[0].sources.is_empty());

    let mut raw = copied_item();
    raw.reads[0].borrow = Some(RAW);
    assert_eq!(raw.sources()[0].uses, [slot_use("r.0", &[], &[])]);

    let mut shared = copied_item();
    shared.reads[0].borrow = Some(SHARED_U8);
    assert_eq!(shared.sources()[0].uses, [slot_use("r.0", &[], &STORED)]);
}

#[test]
fn a_borrowing_slot_stores_no_value() {
    let path = || json!([field(0, U8)]);
    let read = || Read::new("r", &[Over::Field(0, U8)]);
    for (mode, slot, storage) in [
        ("shared", SHARED_U8, Storage::Shared),
        ("exclusive", EXCLUSIVE_U8, Storage::Exclusive),
    ] {
        let case = Case::new(PAIR, json!([capture(mode, U8, path())]), &[slot]).read(read());
        let expected = source(storage, false, &[], vec![slot_use("r.0", &[], &[])]);
        assert_eq!(case.sources(), [expected], "{mode}");
    }
}

#[test]
fn a_box_moved_whole_keeps_its_projection_without_assuming_a_clone_keeps_its_value() {
    let captures = json!([capture("value", BOXED, json!([]))]);
    let read = Read::new("r", &[Over::Field(0, U8)]).derefs(PAIR);
    let case = Case::new(BOXED, captures, &[BOXED]).read(read);
    let projections = [Step::Owned, Step::Field(0)];
    let expected = source(
        Storage::Move,
        true,
        &STORED,
        vec![slot_use("r.0", &projections, &[])],
    );
    assert_eq!(case.sources(), [expected]);
}

#[test]
fn a_reference_stored_by_value_is_followed_to_its_referent_without_sources() {
    let read = || Read::new("r", &[Over::Field(0, U8)]).derefs(PAIR);
    let projections = [Step::Referent, Step::Field(0)];
    for (root, storage) in [(EXCLUSIVE, Storage::Value), (SHARED, Storage::Copy)] {
        let captures = json!([capture("value", root, json!([]))]);
        let case = Case::new(root, captures, &[root]).read(read());
        let expected = source(
            storage,
            true,
            &STORED,
            vec![slot_use("r.0", &projections, &[])],
        );
        assert_eq!(case.sources(), [expected], "{root}");
    }
}

#[test]
fn an_array_copied_whole_gives_each_element_read_its_sources() {
    let captures = json!([capture("value", ARRAY, json!([]))]);
    let case = Case::new(ARRAY, captures, &[ARRAY]).read(Read::new("r", &[Over::Index(U8)]));
    let expected = source(
        Storage::Copy,
        true,
        &STORED,
        vec![slot_use("r.0", &[Step::Index], &STORED)],
    );
    assert_eq!(case.sources(), [expected]);
}

#[test]
fn a_moved_value_does_not_guarantee_sources_even_for_copied_parts() {
    let part = json!([capture("value", DROP, json!([field(1, DROP)]))]);
    let mut read = Read::new("r", &[Over::Field(1, DROP)]);
    read.borrow = Some("type:&D");
    let case = Case::new(MIXED, part, &[DROP]).read(read);
    let expected = source(
        Storage::Move,
        false,
        &STORED,
        vec![slot_use("r.0", &[], &[])],
    );
    assert_eq!(case.sources(), [expected]);

    let whole = json!([capture("value", MIXED, json!([]))]);
    let case = Case::new(MIXED, whole, &[MIXED]).read(Read::new("r", &[Over::Field(0, U8)]));
    let uses = vec![slot_use("r.0", &[Step::Field(0)], &[])];
    assert_eq!(case.sources(), [source(Storage::Move, true, &STORED, uses)]);
}

#[test]
fn two_captures_of_one_root_each_get_their_own_reads() {
    let captures = json!([
        capture("value", U8, json!([field(0, U8)])),
        capture("shared", U8, json!([field(1, U8)])),
    ]);
    let case = Case::new(PAIR, captures, &[U8, SHARED_U8])
        .read(Read::new("a", &[Over::Field(0, U8)]))
        .read(Read::new("b", &[Over::Field(1, U8)]));
    let first = source(
        Storage::Copy,
        false,
        &STORED,
        vec![slot_use("a.0", &[], &STORED)],
    );
    let second = CaptureSource {
        slot: 1,
        ..source(Storage::Shared, false, &[], vec![slot_use("b.0", &[], &[])])
    };
    assert_eq!(case.sources(), [first, second]);

    // A read of the whole root starts with neither capture.
    let whole = case.read(Read::new("w", &[]));
    assert!(whole.sources().is_empty());
}

#[test]
fn an_environment_that_does_not_hold_what_the_captures_store_gives_nothing() {
    let path = || json!([field(0, U8)]);
    let read = || Read::new("r", &[Over::Field(0, U8)]);
    let cases = [
        ("value", vec![SHARED_U8]),
        ("value", vec![U8, U8]),
        ("value", vec![]),
        ("shared", vec![U8]),
        ("shared", vec![EXCLUSIVE_U8]),
        ("exclusive", vec![SHARED_U8]),
        ("unique", vec![EXCLUSIVE_U8]),
        ("use", vec![U8]),
    ];
    for (mode, environment) in cases {
        let case = Case::new(PAIR, json!([capture(mode, U8, path())]), &environment).read(read());
        assert!(case.sources().is_empty(), "{mode} {environment:?}");
    }
}

#[test]
fn a_capture_path_that_does_not_check_against_the_types_gives_nothing() {
    let read = || Read::new("r", &[Over::Field(0, U8)]);
    for (ty, path) in [
        (DROP, json!([field(0, DROP)])),
        (U8, json!([field(2, U8)])),
        (U8, json!([{"kind": "deref", "type": U8}])),
        (U8, json!([{"kind": "rust:other", "type": U8}])),
        (PAIR, json!([field(0, U8)])),
    ] {
        let case = Case::new(PAIR, json!([capture("value", ty, path.clone())]), &[ty]).read(read());
        assert!(case.sources().is_empty(), "{path}");
    }
}

#[test]
fn a_read_the_chains_do_not_account_for_leaves_the_root_out() {
    let mut receiver = copied_item();
    receiver.reads[0].adjustments = Some(json!([{"kind": "auto_ref", "mode": "shared",
                                                  "target": SHARED}]));
    assert!(receiver.sources().is_empty());

    let mut nested = copied_item();
    let mut inner = typed("g", "closure", "type:closure", &[]);
    inner["captures"] = json!([capture("shared", U8, json!([field(0, U8)]))]);
    nested.beside.push(inner);
    assert!(nested.sources().is_empty());

    let mut called = copied_item();
    called.beside.push(typed("k", "call", U8, &[]));
    called
        .accesses
        .push(json!({"node": "k", "symbol": "t", "mode": "read"}));
    assert!(called.sources().is_empty());

    let mut overloaded = Case::new(ARRAY, json!([capture("value", ARRAY, json!([]))]), &[ARRAY])
        .read(Read::new("r", &[Over::Index(U8)]));
    overloaded.refs.push(
        json!({"node": "r.0", "status": "resolved", "dispatch": "static",
                                "target": {"kind": "definition", "id": "def:index"}}),
    );
    assert!(overloaded.sources().is_empty());

    let mut mistyped = copied_item();
    mistyped.reads[0].over = vec![Over::Field(0, DROP)];
    assert!(mistyped.sources().is_empty());
}

#[test]
fn a_root_something_else_can_change_outside_has_no_stored_definitions() {
    let mut borrowed = copied_item();
    borrowed.places.push(
        json!({"id": "p", "node": "w", "root": {"symbol": "t"}, "path": [],
                                "access": "read", "mode": "exclusive"}),
    );
    let expected = source(Storage::Copy, false, &[], vec![slot_use("r.0", &[], &[])]);
    assert_eq!(borrowed.sources(), [expected]);
}

#[test]
fn only_the_producer_its_contract_names_with_whole_syntax_gets_capture_sources() {
    let case = copied_item();
    assert!(!case.sources().is_empty());
    let rust = producer("rstyle-driver", "0.1.0", "rust");
    let full = case.derived(&rust, ("rust", "supported"));
    for (producer, language, ast) in [
        (
            producer("another-frontend", "0.1.0", "rust"),
            "rust",
            "supported",
        ),
        (
            producer("rstyle-driver", "0.2.0", "rust"),
            "rust",
            "supported",
        ),
        (producer("rstyle-driver", "0.1.0", "go"), "go", "supported"),
        (
            producer("rstyle-driver", "0.1.0", "rust"),
            "rust",
            "approximated",
        ),
    ] {
        let other = case.derived(&producer, (language, ast));
        assert!(other.capture_sources.is_empty(), "{language} {ast}");
        if language == "rust" && ast == "supported" {
            assert_eq!(other.data, full.data);
            assert_eq!(other.reasons, full.reasons);
            assert_eq!(other.standing, full.standing);
        }
    }
    let unit = unit("rust", &[U8]);
    let isolated = derive(
        &coverage("supported"),
        &case.function(),
        &Tables::new(&unit).unwrap(),
    );
    assert!(isolated.capture_sources.is_empty());
    for language in ["go", "cxx", "py"] {
        let contracts = Contracts::embedded();
        assert!(contracts.projected_flow(language).is_none());
    }
}

#[test]
fn a_closure_is_described_in_the_flow_that_makes_it() {
    let derived = copied_item().derived(
        &producer("rstyle-driver", "0.1.0", "rust"),
        ("rust", "supported"),
    );
    let keys: Vec<&String> = derived.capture_sources.keys().collect();
    assert_eq!(keys, ["c"]);
    let inner: BTreeMap<_, _> = derived
        .closures
        .iter()
        .map(|(k, d)| (k, d.capture_sources.len()))
        .collect();
    assert_eq!(inner, BTreeMap::from([(&"c".to_owned(), 0)]));
}

#[test]
fn a_contract_cannot_say_a_mode_both_stores_and_borrows_or_a_type_both_copies_and_moves() {
    let file = |captures: &str| {
        format!(
            "schema = \"rstyle.library-contracts/1\"\nnamespace = \"rust\"\n[projected_flow]\n\
             producer = {{ name = \"p\", versions = [\"1\"] }}\ndisjoint = [\"tuple_field\"]\n\
             [projected_flow.captures]\n{captures}\n"
        )
    };
    let fields = |by_value: &str, moved: &str| {
        format!(
            "by_value = [{by_value}]\nborrows = {{ shared = \"shared\" }}\naggregates = true\n\
             copied = {{ kinds = [\"integer\"], modifiers = [\"m:copy\"], references = [] }}\n\
             moved = {{ modifiers = [{moved}], pointers = [] }}"
        )
    };
    assert!(Contracts::parse_all(&[&file(&fields("\"value\"", "\"m:drop\""))]).is_ok());
    assert!(Contracts::parse_all(&[&file(&fields("\"shared\"", "\"m:drop\""))]).is_err());
    assert!(Contracts::parse_all(&[&file(&fields("\"value\"", "\"m:copy\""))]).is_err());
    let unknown = fields("\"value\"", "\"m:drop\"") + "\nother = 1";
    assert!(Contracts::parse_all(&[&file(&unknown)]).is_err());
}

#[test]
fn a_record_can_clone_its_field_differently_even_when_it_is_copy() {
    for (ty, storage) in [("type:S", Storage::Value), ("type:C", Storage::Copy)] {
        let captures = json!([capture("value", ty, json!([]))]);
        let case = Case::new(ty, captures, &[ty]).read(Read::new("r", &[Over::Field(0, U8)]));
        let uses = vec![slot_use("r.0", &[Step::Field(0)], &[])];
        assert_eq!(case.sources(), [source(storage, true, &STORED, uses)]);
    }
}

fn shared_types() -> (Unit, String) {
    let mut unit = unit("rust", &[U8]);
    let mut item = U8.to_string();
    for level in 1..=super::DEPTH {
        let id = format!("type:pair{level}");
        let ty = json!({"id": id, "kind": "tuple", "spelling": id, "items": [item, item]});
        unit.types.push(serde_json::from_value(ty).unwrap());
        item = id;
    }
    (unit, item)
}

#[test]
fn shared_tuple_types_are_classified_once_per_remaining_depth() {
    let (unit, last) = shared_types();
    let rust = producer("rstyle-driver", "0.1.0", "rust");
    let tables = Tables::for_producer(&unit, &rust).unwrap();
    let profile = tables
        .projection_profile()
        .unwrap()
        .captures
        .as_ref()
        .unwrap();
    let f = copied_item().function();
    let env = super::Environment::new(&f, &tables, profile);
    let mut memo = super::Classifications::new();
    let depth = super::DEPTH;
    assert!(!env.classify(&last, depth - 1, &mut memo).copied);
    assert_eq!(memo.len(), usize::from(depth));
    let result = env.classify(&last, depth, &mut memo);
    assert!(result.structural && result.copied && !result.moved);
    assert!(!env.classify(&last, depth - 1, &mut memo).structural);
    assert_eq!(memo.len(), usize::from(depth) * 2 + 1);
}

#[test]
fn uncertain_routes_withhold_otherwise_supported_sources() {
    let mut case = copied_item();
    let mut coroutine = typed("g", "closure", "type:closure", &[]);
    coroutine["modifiers"] = json!(["coroutine"]);
    case.beside.push(coroutine);
    assert!(case.sources().is_empty());
    let kinds = [
        "unsupported",
        "extension",
        "pattern_or",
        "propagate",
        "yield",
        "break",
        "continue",
    ];
    for kind in kinds {
        case.beside = vec![typed("g", kind, U8, &[])];
        assert!(case.sources().is_empty());
    }
}

#[test]
fn repeat_scans_are_bounded_by_the_total_number_of_slots() {
    let mut function = copied_item().function();
    let captures = function.nodes[3].captures.as_mut().unwrap();
    let capture = captures[0].clone();
    captures.resize(128, capture.clone());
    assert!(super::eligible(&function));
    function.nodes[3].captures.as_mut().unwrap().push(capture);
    assert!(!super::eligible(&function));
}
