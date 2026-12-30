//! `let a = [x; n];` in a made-up language, then in two graphs a Rust driver wrote: how often
//! the repeat evaluates `x` for each operand form, length and fact the graph does or doesn't give.

use super::super::super::model::{Coverage, Document, Function, Unit};
use super::super::super::records::{Demand as Wanted, Measured, records, records_with_gaps};
use super::super::super::tree::Tables;
use super::super::{Derived, derive};
use super::{Demand, Form, attach};
use crate::runtime_bounds::contracts::Contracts;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const CONTRACT: &str = r#"
schema = "rstyle.library-contracts/1"
namespace = "sample"
[pure_expressions]
producer = { name = "frontend", versions = ["1"] }
types = []
operators = []
casts = []
[pure_expressions.repeat_demand]
repeat = "repeated"
blocks = ["early"]
identity = "sample:identity"
declaration_kind = "declares"
items = ["Fixed"]
"#;

/// The made-up declarations: what each says it declares, or nothing.
fn definition(id: &str, kind: &str, declares: Option<&str>) -> Value {
    let mut definition = json!({"id": id, "kind": kind, "name": id, "stable_identity": id,
                                "scope": "unit", "modifiers": []});
    if let Some(declares) = declares {
        definition["extensions"] = json!({"sample:identity": {"declares": declares}});
    }
    definition
}

fn unit() -> Unit {
    let sequence = |id: &str, length: Option<u64>, fixed: bool| {
        let mut ty = json!({"id": id, "kind": "sequence", "spelling": id, "element": "byte"});
        if fixed {
            ty["fixed"] = json!(true);
        }
        if let Some(length) = length {
            ty["length"] = json!(length);
        }
        ty
    };
    let types = json!([
        {"id": "byte", "kind": "integer", "spelling": "byte", "bits": 8, "signed": false},
        {"id": "word", "kind": "integer", "spelling": "word", "bits": 16, "signed": false},
        {"id": "maker", "kind": "function", "spelling": "maker", "parameters": [], "result": "byte"},
        sequence("row0", Some(0), true), sequence("row1", Some(1), true),
        sequence("row2", Some(2), true), sequence("rowN", None, true),
        sequence("many", Some(2), false),
    ]);
    let definitions = json!([
        definition("fixed", "constant", Some("Fixed")),
        definition("param", "constant", Some("Param")),
        definition("bare", "constant", None),
        definition("store", "static", Some("Fixed")),
        definition("make", "function", Some("Fixed")),
    ]);
    serde_json::from_value(json!({
        "id": "unit", "language": {"name": "sample", "version": "1"},
        "toolchain": {"name": "toolchain", "version": "1"},
        "target": {"triple": "target", "pointer_width": 64}, "configuration": [],
        "semantics": {"integer_overflow": "wrapping", "exceptions": "none"},
        "files": [], "namespaces": [], "imports": [], "definitions": definitions,
        "types": types, "values": [], "instances": [],
    }))
    .unwrap()
}

fn node(id: &str, kind: &str, children: &[&str], ty: Option<&str>) -> Value {
    let mut node = json!({"id": id, "kind": kind, "original_kind": kind, "children": children,
                          "provenance": {"origin": "source"}});
    if let Some(ty) = ty {
        node["type"] = json!(ty);
    }
    node
}

fn named(node: &str, target: &str) -> Value {
    json!({"node": node, "status": "resolved", "target": {"kind": "definition", "id": target}})
}

/// The operand `x` as its nodes, in the order they're evaluated, and its references.
struct Operand {
    nodes: Vec<Value>,
    refs: Vec<Value>,
}

/// `early { 1 }`, a block evaluated as a constant.
fn block() -> Operand {
    let mut block = node("x", "block", &["one"], Some("byte"));
    block["modifiers"] = json!(["early"]);
    Operand {
        nodes: vec![node("one", "literal", &[], Some("byte")), block],
        refs: vec![],
    }
}

/// A path to `target`.
fn path(target: &str) -> Operand {
    Operand {
        nodes: vec![node("x", "identifier", &[], Some("byte"))],
        refs: vec![named("x", target)],
    }
}

/// `make()`.
fn call() -> Operand {
    Operand {
        nodes: vec![
            node("callee", "identifier", &[], Some("maker")),
            node("x", "call", &["callee"], Some("byte")),
        ],
        refs: vec![named("callee", "make"), named("x", "make")],
    }
}

/// `let a = [x; n];` with `row` the array's type.
fn function(operand: Operand, row: &str) -> Value {
    let mut repeat = node("rep", "array", &["x"], Some(row));
    repeat["original_kind"] = json!("repeated");
    let mut nodes = operand.nodes;
    nodes.extend([
        repeat,
        node("a", "pattern_binding", &[], Some(row)),
        node("let", "local_declaration", &["a", "rep"], Some(row)),
        node("root", "block", &["let"], None),
    ]);
    let order: Vec<&str> = nodes.iter().map(|n| n["id"].as_str().unwrap()).collect();
    let edges = edges(&[&["entry"], &order[..], &["exit"]].concat());
    let span = json!({"file": "f", "start": 0, "end": 1});
    json!({
        "id": "fn", "definition": "body", "name": "body", "span": span, "root": "root",
        "signature": {"span": span, "parameters": [], "result": "byte", "generics": [],
                      "lifetimes": [], "outlives": [], "modifiers": []},
        "nodes": nodes, "symbols": [], "accesses": [], "places": [], "values": [],
        "cfg": {"entry": "entry", "exits": [{"id": "exit", "kind": "normal"}], "edges": edges},
        "refs": operand.refs,
    })
}

fn edges(chain: &[&str]) -> Vec<Value> {
    chain
        .windows(2)
        .enumerate()
        .map(|(i, pair)| {
            json!({"id": format!("e{i}"), "kind": "normal", "source": pair[0], "target": pair[1]})
        })
        .collect()
}

fn coverage() -> Coverage {
    let cfg = json!({"status": "supported", "description": "stated"});
    serde_json::from_value(json!({"capabilities": {}, "layers": {"cfg": cfg}})).unwrap()
}

fn derived_with(function: &Value, contract: &str) -> Derived {
    let unit = unit();
    let contracts = Contracts::parse_all(&[contract]).unwrap();
    let tables = Tables::with_contracts(&unit, &contracts).unwrap();
    let function: Function = serde_json::from_value(function.clone()).unwrap();
    let mut derived = derive(&coverage(), &function, &tables);
    attach(&tables, &function, &mut derived);
    derived
}

fn demands(function: &Value) -> BTreeMap<String, Demand> {
    derived_with(function, CONTRACT).repeat_demands
}

fn only(function: &Value) -> Option<Demand> {
    let found = demands(function);
    assert!(found.keys().all(|key| key == "x"), "{found:?}");
    found.get("x").cloned()
}

fn demand(form: Form, evaluations: u64) -> Option<Demand> {
    Some(Demand { form, evaluations })
}

#[test]
fn a_constant_operand_is_evaluated_once_per_element_and_never_for_none() {
    for (row, count) in [("row0", 0), ("row1", 1), ("row2", 2)] {
        assert_eq!(
            only(&function(block(), row)),
            demand(Form::Block, count),
            "{row}"
        );
        let item = function(path("fixed"), row);
        assert_eq!(only(&item), demand(Form::Item, count), "{row}");
    }
}

#[test]
fn a_call_or_another_path_is_not_a_repeated_constant() {
    for row in ["row0", "row2"] {
        assert_eq!(only(&function(call(), row)), None, "{row}");
        for target in ["param", "store", "make"] {
            assert_eq!(only(&function(path(target), row)), None, "{target} {row}");
        }
    }
}

#[test]
fn a_length_the_type_does_not_fix_gives_nothing() {
    for row in ["rowN", "many", "byte", "absent"] {
        assert_eq!(only(&function(block(), row)), None, "{row}");
        assert_eq!(only(&function(path("fixed"), row)), None, "{row}");
    }
    let mut untyped = function(block(), "row0");
    untyped["nodes"][2].as_object_mut().unwrap().remove("type");
    assert_eq!(only(&untyped), None);
}

#[test]
fn a_path_without_its_identity_gives_nothing() {
    assert_eq!(only(&function(path("bare"), "row0")), None);
    assert_eq!(only(&function(path("nowhere"), "row0")), None);
    let mut unresolved = function(path("fixed"), "row0");
    unresolved["refs"][0]["status"] = json!("unresolved");
    assert_eq!(only(&unresolved), None);
    let mut symbol = function(path("fixed"), "row0");
    symbol["refs"][0]["target"]["kind"] = json!("symbol");
    assert_eq!(only(&symbol), None);
    let mut unnamed = function(path("fixed"), "row0");
    unnamed["refs"] = json!([]);
    assert_eq!(only(&unnamed), None);
}

#[test]
fn an_operand_of_another_type_or_adjusted_gives_nothing() {
    for (operand, at) in [(block(), 1), (path("fixed"), 0)] {
        let mut wider = function(operand, "row2");
        wider["nodes"][at]["type"] = json!("word");
        assert_eq!(only(&wider), None);
    }
    let mut adjusted = function(path("fixed"), "row2");
    adjusted["nodes"][0]["adjustments"] = json!([{"kind": "deref", "target": "byte"}]);
    assert_eq!(only(&adjusted), None);
    let mut plain = function(block(), "row0");
    plain["nodes"][1]["modifiers"] = json!(["late"]);
    assert_eq!(only(&plain), None);
}

#[test]
fn only_the_repeat_form_says_how_often() {
    let mut listed = function(path("fixed"), "row1");
    listed["nodes"][1]["original_kind"] = json!("array");
    assert_eq!(only(&listed), None);
    let mut lowered = function(block(), "row0");
    lowered["nodes"][2]["synthetic"] = json!(true);
    assert_eq!(only(&lowered), None);
    let mut two = function(path("fixed"), "row2");
    two["nodes"][1]["children"] = json!(["x", "y"]);
    two["nodes"]
        .as_array_mut()
        .unwrap()
        .push(node("y", "literal", &[], Some("byte")));
    assert_eq!(only(&two), None);
}

#[test]
fn a_repeat_its_flow_does_not_reach_gives_nothing() {
    let mut unreached = function(block(), "row0");
    let edges = unreached["cfg"]["edges"].as_array_mut().unwrap();
    edges.retain(|edge| edge["target"] != "rep" && edge["source"] != "rep");
    edges.push(json!({"id": "skip", "kind": "normal", "source": "x", "target": "a"}));
    assert_eq!(only(&unreached), None);
    let mut no_flow = function(block(), "row0");
    no_flow["cfg"]["edges"] = json!([]);
    assert_eq!(only(&no_flow), None);
}

#[test]
fn a_repeat_in_a_closure_is_the_closure_s() {
    let mut outer = function(path("fixed"), "row2");
    let nodes = outer["nodes"].as_array_mut().unwrap();
    nodes.push(node("closure", "closure", &["root"], None));
    nodes.push(node("top", "block", &["closure"], None));
    outer["root"] = json!("top");
    let inner = outer["cfg"].clone();
    outer["cfg"] = json!({"entry": "entry", "exits": [{"id": "exit", "kind": "normal"}],
        "edges": edges(&["entry", "closure", "top", "exit"]),
        "closures": [{"node": "closure", "entry": "entry", "exits": inner["exits"],
                      "edges": inner["edges"]}]});
    let derived = derived_with(&outer, CONTRACT);
    assert!(derived.repeat_demands.is_empty());
    let own = &derived.closures["closure"].repeat_demands;
    assert_eq!(own.get("x").cloned(), demand(Form::Item, 2));
}

#[test]
fn a_contract_without_the_rule_or_a_form_gives_nothing() {
    let rule = "[pure_expressions.repeat_demand]";
    let without = &CONTRACT[..CONTRACT.find(rule).unwrap()];
    for operand in [block(), path("fixed")] {
        let derived = derived_with(&function(operand, "row0"), without);
        assert!(derived.repeat_demands.is_empty());
    }
    let no_blocks = CONTRACT.replace("blocks = [\"early\"]", "blocks = []");
    assert!(
        derived_with(&function(block(), "row0"), &no_blocks)
            .repeat_demands
            .is_empty()
    );
    let other = CONTRACT.replace("repeat = \"repeated\"", "repeat = \"copies\"");
    assert!(
        derived_with(&function(path("fixed"), "row0"), &other)
            .repeat_demands
            .is_empty()
    );
}

// Two documents rstyle-driver 0.1.0 wrote, reduced to themselves: `[const { 255u8 + 1 }; 0]`
// in a `const fn`, and `[W::<T>::P; 0]` with `P` an associated constant of a generic `impl`.
const BLOCK: &str = include_str!("../../testdata/repeat-block-rust.cpg.json");
const ITEM: &str = include_str!("../../testdata/repeat-item-rust.cpg.json");

fn driven(text: &str, edit: impl FnOnce(&mut Value)) -> BTreeMap<String, Demand> {
    let mut value: Value = serde_json::from_str(text).unwrap();
    edit(&mut value);
    let document: Document = serde_json::from_value(value).unwrap();
    let wanted = Wanted {
        graphs: false,
        bounds: false,
        values: false,
        flow: true,
        defects: false,
    };
    let found = records(&document, wanted).unwrap();
    let probe = found.into_iter().find(|record| record.name == "probe");
    probe.and_then(|record| record.flow).unwrap().repeat_demands
}

/// The driver's array type, with its length set to `length`.
fn lengthen(value: &mut Value, length: u64) {
    let types = value["unit"]["types"].as_array_mut().unwrap();
    let array = types
        .iter_mut()
        .find(|ty| ty["id"] == "type:[u8; 0]")
        .unwrap();
    array["length"] = json!(length);
}

#[test]
fn a_rust_driver_graph_says_how_often_each_constant_form_is_evaluated() {
    for (text, operand, form) in [
        (BLOCK, "f9924f906.10", Form::Block),
        (ITEM, "f9924f906.10", Form::Item),
    ] {
        for length in [0, 1, 2] {
            let found = driven(text, |value| lengthen(value, length));
            let expected = BTreeMap::from([(
                operand.to_owned(),
                Demand {
                    form,
                    evaluations: length,
                },
            )]);
            assert_eq!(found, expected, "{form:?} {length}");
        }
    }
}

#[test]
fn a_rust_driver_graph_gives_nothing_without_its_facts() {
    let unknown = |value: &mut Value| {
        let types = value["unit"]["types"].as_array_mut().unwrap();
        let array = types
            .iter_mut()
            .find(|ty| ty["id"] == "type:[u8; 0]")
            .unwrap();
        array.as_object_mut().unwrap().remove("length");
    };
    let unidentified = |value: &mut Value| {
        let definitions = value["unit"]["definitions"].as_array_mut().unwrap();
        let item = definitions
            .iter_mut()
            .find(|d| d["id"] == "def:witness::{impl#0}::P");
        item.unwrap().as_object_mut().unwrap().remove("extensions");
    };
    let parameter = |value: &mut Value| {
        let definitions = value["unit"]["definitions"].as_array_mut().unwrap();
        let item = definitions
            .iter_mut()
            .find(|d| d["id"] == "def:witness::{impl#0}::P");
        item.unwrap()["extensions"]["rust:compiler-identity"]["def_kind"] = json!("ConstParam");
    };
    assert!(driven(BLOCK, unknown).is_empty());
    assert!(driven(ITEM, unknown).is_empty());
    assert!(driven(ITEM, unidentified).is_empty());
    assert!(driven(ITEM, parameter).is_empty());
}

#[test]
fn another_producer_or_language_gives_nothing() {
    for text in [BLOCK, ITEM] {
        let version = |value: &mut Value| value["producer"]["version"] = json!("0.0.0");
        assert!(driven(text, version).is_empty());
        let language = |value: &mut Value| {
            value["producer"]["namespace"] = json!("go");
            value["unit"]["language"]["name"] = json!("go");
        };
        assert!(driven(text, language).is_empty());
    }
}

/// A body whose tree doesn't check: its root isn't one of its nodes, or a node has two parents.
#[test]
fn a_repeat_in_a_body_whose_tree_does_not_check_gives_nothing() {
    let intact = function(path("fixed"), "row2");
    assert_eq!(only(&intact), demand(Form::Item, 2));
    let mut rootless = intact.clone();
    rootless["root"] = json!("missing");
    assert_eq!(only(&rootless), None);
    let mut shared = intact.clone();
    let nodes = shared["nodes"].as_array_mut().unwrap();
    let root = nodes.iter_mut().find(|n| n["id"] == "root").unwrap();
    root["children"] = json!(["let", "rep"]);
    assert_eq!(only(&shared), None);
}

/// The driver's item repeat with the probe's root renamed away: the capture still reports the
/// function, as unavailable, and its flow says nothing of the repeat.
#[test]
fn a_rust_driver_body_that_cannot_be_read_says_nothing_of_its_repeat() {
    let gapped = |edit: &dyn Fn(&mut Value)| {
        let mut value: Value = serde_json::from_str(ITEM).unwrap();
        edit(&mut value);
        let document: Document = serde_json::from_value(value).unwrap();
        let wanted = Wanted {
            graphs: false,
            bounds: false,
            values: false,
            flow: true,
            defects: false,
        };
        let found = records_with_gaps(&document, wanted).unwrap();
        found
            .into_iter()
            .find(|record| record.name == "probe")
            .unwrap()
    };
    let intact = gapped(&|_| {});
    assert!(!matches!(intact.measured, Measured::Unavailable(_)));
    let expected = BTreeMap::from([("f9924f906.10".to_owned(), demand(Form::Item, 0).unwrap())]);
    assert_eq!(intact.flow.unwrap().repeat_demands, expected);
    let broken = gapped(&|value| {
        let functions = value["unit"]["functions"].as_array_mut().unwrap();
        let probe = functions.iter_mut().find(|f| f["name"] == "probe").unwrap();
        probe["root"] = json!("missing");
    });
    assert!(matches!(broken.measured, Measured::Unavailable(_)));
    assert!(broken.flow.unwrap().repeat_demands.is_empty());
}
