//! `fn t((mut a, b): (u8, u8)) -> u8 { a = b + 1; a * 10 + b }` and its variations: which
//! part each name takes, where its definition reaches, and every way the facts can fall short.

use super::super::super::model::{Coverage, Function, Producer, Unit};
use super::super::super::tree::Tables;
use super::super::{Derived, derive};
use super::ParameterEntry;
use serde_json::{Value, json};

const U8: &str = "type:u8";
const PAIR: &str = "type:(u8, u8)";
const NESTED: &str = "type:(u8, (u8, u8))";
const RECORD: &str = "type:S";
const LIBRARY: &str = "type:Library";
const SHARED: &str = "type:&(u8, u8)";

fn unit() -> Unit {
    let types = json!([
        {"id": U8, "kind": "integer", "spelling": "u8", "bits": 8, "signed": false},
        {"id": PAIR, "kind": "tuple", "spelling": "(u8, u8)", "items": [U8, U8]},
        {"id": NESTED, "kind": "tuple", "spelling": "(u8, (u8, u8))", "items": [U8, PAIR]},
        {"id": RECORD, "kind": "record", "spelling": "S",
         "fields": [{"name": "a", "type": U8}, {"name": "b", "type": U8}]},
        {"id": LIBRARY, "kind": "record", "spelling": "Library"},
        {"id": SHARED, "kind": "reference", "spelling": "&(u8, u8)", "mode": "shared",
         "target": PAIR},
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

fn coverage(aliasing: &str) -> Coverage {
    let declare = |status: &str| json!({"status": status, "description": "stated"});
    serde_json::from_value(json!({
        "capabilities": {"aliasing": declare(aliasing),
                         "exceptional-flow": declare("unsupported")},
        "layers": {"cfg": declare("supported")},
    }))
    .unwrap()
}

fn producer(name: &str, version: &str) -> Producer {
    serde_json::from_value(json!({"name": name, "version": version, "namespace": "rust"})).unwrap()
}

fn driver() -> Option<Producer> {
    Some(producer("rstyle-driver", "0.1.0"))
}

/// One stated part: a name and its field positions.
fn part(symbol: &str, path: &[u32]) -> Value {
    json!({"symbol": symbol, "path": path})
}

/// One parameter: its type, the names its pattern binds and what the producer says of them,
/// if anything.
struct Param {
    ty: &'static str,
    names: Vec<&'static str>,
    parts: Option<Value>,
}

fn pair(parts: Value) -> Param {
    Param {
        ty: PAIR,
        names: vec!["a", "b"],
        parts: Some(parts),
    }
}

/// `(mut a, b)`: a takes the first item and b the second.
fn written() -> Value {
    json!([part("a", &[0]), part("b", &[1])])
}

/// A straight body: each step is a name read or written, in this order.
struct Case {
    params: Vec<Param>,
    steps: Vec<(&'static str, &'static str, &'static str)>,
    /// A symbol of the same name as a binding's that a body node declares.
    shadowed: bool,
}

/// `a = b + 1; a * 10 + b`.
const WRITE: [(&str, &str, &str); 4] = [
    ("r1", "b", "read"),
    ("w", "a", "write"),
    ("r2", "a", "read"),
    ("r3", "b", "read"),
];

/// `a = a + b; a * 10 + b`.
const READ: [(&str, &str, &str); 5] = [
    ("r0", "a", "read"),
    ("r1", "b", "read"),
    ("w", "a", "write"),
    ("r2", "a", "read"),
    ("r3", "b", "read"),
];

impl Case {
    fn new(params: Vec<Param>, steps: &[(&'static str, &'static str, &'static str)]) -> Self {
        Self {
            params,
            steps: steps.to_vec(),
            shadowed: false,
        }
    }

    fn function(&self) -> Function {
        let mut nodes: Vec<Value> = self
            .steps
            .iter()
            .map(|(id, _, _)| {
                json!({"id": id, "kind": "identifier", "original_kind": "expr_path", "children": [],
                       "provenance": {"origin": "source"}, "type": U8})
            })
            .collect();
        let children: Vec<&str> = self.steps.iter().map(|(id, _, _)| *id).collect();
        nodes.push(
            json!({"id": "blk", "kind": "block", "original_kind": "expr_block",
                          "children": children, "provenance": {"origin": "source"}, "type": U8}),
        );
        let mut order = vec!["entry"];
        order.extend(&children);
        order.extend(["blk", "exit"]);
        self.assemble(nodes, &order)
    }

    fn assemble(&self, nodes: Vec<Value>, order: &[&str]) -> Function {
        let edges: Vec<Value> = order
            .windows(2)
            .enumerate()
            .map(|(at, pair)| {
                json!({"id": format!("e{at}"), "source": pair[0], "target": pair[1], "kind": "normal"})
            })
            .collect();
        let accesses: Vec<Value> = self
            .steps
            .iter()
            .map(|(id, symbol, mode)| json!({"node": id, "symbol": symbol, "mode": mode}))
            .collect();
        let refs: Vec<Value> = self
            .steps
            .iter()
            .filter(|(_, _, mode)| *mode == "read")
            .map(|(id, symbol, _)| {
                json!({"node": id, "status": "resolved", "target": {"kind": "symbol", "id": symbol}})
            })
            .collect();
        let (symbols, parameters, observations) = self.declared();
        let span = json!({"file": "file", "start": 0, "end": 16*self.params.len()});
        let mut function = json!({
            "id": "fn:t", "definition": "def:t", "name": "t", "span": span,
            "signature": {"span": span, "parameters": parameters, "result": U8, "generics": [],
                          "lifetimes": [], "outlives": [], "modifiers": []},
            "root": "blk", "nodes": nodes,
            "cfg": {"entry": "entry", "exits": [{"id": "exit", "kind": "normal"}], "edges": edges},
            "symbols": symbols, "accesses": accesses, "refs": refs, "places": [], "values": [],
        });
        if !observations.is_empty() {
            function["extensions"] =
                json!({"rust:node-observations":{"blk":{"parameter_parts":observations}}});
        }
        serde_json::from_value(function).unwrap()
    }

    /// Each parameter's symbols and record, and what the producer says of its parts.
    fn declared(&self) -> (Vec<Value>, Vec<Value>, serde_json::Map<String, Value>) {
        let mut symbols = Vec::new();
        let mut parameters = Vec::new();
        let mut observations = serde_json::Map::new();
        for (position, param) in self.params.iter().enumerate() {
            let named = param
                .names
                .first()
                .filter(|name| **name == "whole" || param.ty == U8);
            let whole = named.map_or_else(|| format!("param{position}"), |name| name.to_string());
            if named.is_none() {
                symbols.push(
                    json!({"id": whole, "name": "_", "kind": "parameter", "scope": "t",
                                    "mutable": false, "type": param.ty}),
                );
            }
            let start = 16 * position;
            let span = json!({"file":"file","start":start, "end":start + 16});
            for (at, name) in param.names.iter().enumerate() {
                let ty = if *name == "whole" { NESTED } else { U8 };
                symbols.push(
                    json!({"id": name, "name": name, "kind": "parameter", "scope": "t",
                                    "declared":{"file":"file","start":start+at,"end":start+at+1},
                                    "mutable": true, "type": ty}),
                );
            }
            let pattern = format!("pat{position}");
            parameters.push(
                json!({"position": position, "symbol": whole, "type": param.ty,
                                   "bindings": param.names, "pattern": pattern, "span":span}),
            );
            if let Some(parts) = &param.parts {
                observations.insert(pattern, parts.clone());
            }
        }
        if self.shadowed {
            symbols.push(
                json!({"id": "a", "name": "a", "kind": "local", "scope": "t",
                                "mutable": false, "node": "r1", "type": U8}),
            );
        }
        (symbols, parameters, observations)
    }

    fn derived_with(&self, producer: Option<Producer>, aliasing: &str) -> Derived {
        let unit = unit();
        let tables = match producer {
            Some(producer) => Tables::for_producer(&unit, &producer).unwrap(),
            None => Tables::new(&unit).unwrap(),
        };
        derive(&coverage(aliasing), &self.function(), &tables)
    }

    fn entries(&self) -> super::Entries {
        self.derived_with(driver(), "approximated")
            .parameter_entries
    }
}

fn entry(path: &[u32], reads: &[&str], overwritten: &[&str]) -> ParameterEntry {
    ParameterEntry {
        position: 0,
        path: path.to_vec(),
        definition: "entry".into(),
        before: "r1".into(),
        reads: reads.iter().map(|&read| read.into()).collect(),
        overwritten: overwritten.iter().map(|&write| write.into()).collect(),
    }
}

#[test]
fn a_name_overwritten_before_any_read_keeps_its_entry_definition_and_part() {
    let entries = Case::new(vec![pair(written())], &WRITE).entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries["a"], entry(&[0], &[], &["w"]));
    assert_eq!(entries["b"], entry(&[1], &["r1", "r3"], &[]));
}

#[test]
fn a_name_read_before_its_overwrite_reaches_that_read_from_the_entry() {
    let entries = Case::new(vec![pair(written())], &READ).entries();
    let early = |mut e: ParameterEntry| {
        e.before = "r0".into();
        e
    };
    assert_eq!(entries.len(), 2);
    assert_eq!(entries["a"], early(entry(&[0], &["r0"], &["w"])));
    assert_eq!(entries["b"], early(entry(&[1], &["r1", "r3"], &[])));
}

#[test]
fn crossed_items_of_one_type_differ_only_in_the_stated_parts() {
    let crossed = json!([part("b", &[0]), part("a", &[1])]);
    let straight = Case::new(vec![pair(written())], &WRITE);
    let swapped = Case::new(
        vec![Param {
            names: vec!["b", "a"],
            ..pair(crossed)
        }],
        &WRITE,
    );
    let (one, other) = (straight.entries(), swapped.entries());
    assert_ne!(one, other);
    assert_eq!(other.len(), 2);
    assert_eq!(other["b"], entry(&[0], &["r1", "r3"], &[]));
    assert_eq!(other["a"], entry(&[1], &[], &["w"]));
    let rest = |mut derived: Derived| {
        derived.parameter_entries.clear();
        serde_json::to_value(derived).unwrap()
    };
    let plain = |case: &Case| rest(case.derived_with(driver(), "approximated"));
    assert_eq!(plain(&straight), plain(&swapped));
}

#[test]
fn record_fields_of_one_type_are_told_apart_by_position() {
    // `S { b: a, a: b }`.
    let param = Param {
        ty: RECORD,
        names: vec!["a", "b"],
        parts: Some(json!([part("a", &[1]), part("b", &[0])])),
    };
    let entries = Case::new(vec![param], &WRITE).entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries["a"], entry(&[1], &[], &["w"]));
    assert_eq!(entries["b"], entry(&[0], &["r1", "r3"], &[]));
}

#[test]
fn a_binder_over_a_nested_pattern_takes_the_whole_and_each_name_its_own_part() {
    // `whole @ (a, (_, b))`.
    let param = Param {
        ty: NESTED,
        names: vec!["whole", "a", "b"],
        parts: Some(json!([
            part("whole", &[]),
            part("a", &[0]),
            part("b", &[1, 1])
        ])),
    };
    let entries = Case::new(vec![param], &WRITE).entries();
    let paths: Vec<(&str, &[u32])> = entries
        .iter()
        .map(|(name, entry)| (name.as_str(), &entry.path[..]))
        .collect();
    assert_eq!(paths, [("a", &[0][..]), ("b", &[1, 1]), ("whole", &[])]);
    assert!(entries["whole"].reads.is_empty() && entries["whole"].overwritten.is_empty());
}

#[test]
fn a_wildcard_takes_no_name_and_the_rest_keep_their_positions() {
    // `(_, b)`.
    let param = Param {
        ty: PAIR,
        names: vec!["b"],
        parts: Some(json!([part("b", &[1])])),
    };
    let steps = [("r1", "b", "read"), ("r3", "b", "read")];
    let entries = Case::new(vec![param], &steps).entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries["b"], entry(&[1], &["r1", "r3"], &[]));
}

#[test]
fn every_parameter_binds_before_the_first_operation_even_when_not_used() {
    let simple = Param {
        ty: U8,
        names: vec!["c"],
        parts: Some(json!([part("c", &[])])),
    };
    let second = Param {
        ty: PAIR,
        names: vec!["e", "d"],
        parts: Some(json!([part("e", &[0]), part("d", &[1])])),
    };
    let entries = Case::new(vec![pair(written()), simple, second], &WRITE).entries();
    assert_eq!(entries.len(), 5);
    assert_eq!(
        entries["c"],
        ParameterEntry {
            position: 1,
            ..entry(&[], &[], &[])
        }
    );
    assert_eq!(
        entries["d"],
        ParameterEntry {
            position: 2,
            ..entry(&[1], &[], &[])
        }
    );
    assert_eq!(
        entries["e"],
        ParameterEntry {
            position: 2,
            ..entry(&[0], &[], &[])
        }
    );
}

#[test]
fn a_binding_cannot_belong_to_two_arguments() {
    let mut f = Case::new(
        vec![
            pair(written()),
            Param {
                ty: U8,
                names: vec!["c"],
                parts: Some(json!([part("c", &[])])),
            },
        ],
        &WRITE,
    )
    .function();
    let unit = unit();
    let tables = Tables::for_producer(&unit, &driver().unwrap()).unwrap();
    let count = |f: &Function| {
        derive(&coverage("approximated"), f, &tables)
            .parameter_entries
            .len()
    };
    assert_eq!(count(&f), 3);
    f.signature.parameters[1].bindings = Some(vec!["a".into()]);
    f.extensions
        .as_mut()
        .unwrap()
        .get_mut("rust:node-observations")
        .unwrap()["blk"]["parameter_parts"]["pat1"] = json!([part("a", &[])]);
    assert_eq!(count(&f), 0);
}

#[test]
fn partial_groups_and_mismatched_order_give_no_entry() {
    let missing = Param {
        ty: U8,
        names: vec!["c"],
        parts: None,
    };
    assert!(
        Case::new(vec![pair(written()), missing], &WRITE)
            .entries()
            .is_empty()
    );
    let reversed = json!([part("b", &[1]), part("a", &[0])]);
    assert!(Case::new(vec![pair(reversed)], &WRITE).entries().is_empty());
}

#[test]
fn parts_that_do_not_fit_the_types_or_names_leave_the_whole_parameter_unsaid() {
    let wrong = [
        // Past the last item, into an item that is no tuple, short of a scalar.
        json!([part("a", &[2]), part("b", &[1])]),
        json!([part("a", &[0, 0]), part("b", &[1])]),
        json!([part("a", &[]), part("b", &[1])]),
        // A name left out, stated twice, or one the pattern doesn't bind.
        json!([part("a", &[0])]),
        json!([part("a", &[0]), part("a", &[1]), part("b", &[1])]),
        json!([part("a", &[0]), part("b", &[1]), part("c", &[1])]),
        // Malformed rows.
        json!([{"symbol": "a", "path": [0], "mode": "value"}, part("b", &[1])]),
        json!([{"symbol": "a", "path": ["0"]}, part("b", &[1])]),
        json!([{"symbol": "a", "path": [-1]}, part("b", &[1])]),
        json!([{"symbol": "a"}, part("b", &[1])]),
        json!({"a": [0], "b": [1]}),
        json!("a.0"),
    ];
    for parts in wrong {
        let entries = Case::new(vec![pair(parts.clone())], &WRITE).entries();
        assert!(entries.is_empty(), "{parts}");
    }
}

#[test]
fn a_part_through_a_reference_or_a_record_without_fields_is_unsaid() {
    for ty in [SHARED, LIBRARY] {
        let param = Param {
            ty,
            names: vec!["a", "b"],
            parts: Some(written()),
        };
        assert!(Case::new(vec![param], &WRITE).entries().is_empty(), "{ty}");
    }
}

#[test]
fn a_name_the_body_declares_is_no_entry_definition() {
    let mut case = Case::new(vec![pair(written())], &WRITE);
    case.shadowed = true;
    assert!(case.entries().is_empty());
}

#[test]
fn only_the_contract_s_producer_with_known_flow_gets_entries() {
    let case = Case::new(vec![pair(written())], &WRITE);
    assert_eq!(case.entries().len(), 2);
    assert!(
        case.derived_with(None, "approximated")
            .parameter_entries
            .is_empty()
    );
    for (name, version) in [("another-frontend", "0.1.0"), ("rstyle-driver", "0.2.0")] {
        let other = case.derived_with(Some(producer(name, version)), "approximated");
        assert!(other.parameter_entries.is_empty(), "{name} {version}");
    }
    // With aliasing unstated the flow is approximate, and says nothing of entries.
    let approximate = case.derived_with(driver(), "unknown");
    assert!(approximate.parameter_entries.is_empty());
    assert!(!approximate.reasons.is_empty());
}

#[test]
fn an_entry_that_leads_nowhere_or_to_a_branch_states_no_first_operation() {
    let case = Case::new(vec![pair(written())], &WRITE);
    let empty = case.assemble(vec![], &["entry", "exit"]);
    let unit = unit();
    let tables = Tables::for_producer(&unit, &driver().unwrap()).unwrap();
    let derived = derive(&coverage("approximated"), &empty, &tables);
    assert!(derived.parameter_entries.is_empty());
    assert!(derived.data.is_some());

    let mut function = case.function();
    let branch: super::super::super::model::CfgEdge = serde_json::from_value(
        json!({"id": "extra", "source": "entry", "target": "w", "kind": "normal"}),
    )
    .unwrap();
    function.cfg.edges.push(branch);
    let derived = derive(&coverage("approximated"), &function, &tables);
    assert!(derived.parameter_entries.is_empty());
}

#[test]
fn without_the_observation_the_flow_is_what_it_was() {
    let stated = Case::new(vec![pair(written())], &WRITE);
    let unstated = Case::new(
        vec![Param {
            parts: None,
            ..pair(written())
        }],
        &WRITE,
    );
    let mut with = stated.derived_with(driver(), "approximated");
    let without = unstated.derived_with(driver(), "approximated");
    assert!(without.parameter_entries.is_empty());
    with.parameter_entries.clear();
    assert_eq!(
        serde_json::to_value(with).unwrap(),
        serde_json::to_value(without).unwrap()
    );
}

#[test]
fn the_contract_states_where_the_parts_are() {
    let contracts = crate::runtime_bounds::contracts::Contracts::embedded();
    let profile = contracts.projected_flow("rust").unwrap();
    let observed = profile.parameter_parts.as_ref().unwrap();
    assert_eq!(observed.extension, "rust:node-observations");
    assert_eq!(observed.parts, "parameter_parts");
    assert_eq!(observed.anonymous, "_");
    let file = |extra: &str| {
        format!(
            "schema = \"rstyle.library-contracts/1\"\nnamespace = \"rust\"\n[projected_flow]\n\
             producer = {{ name = \"p\", versions = [\"1\"] }}\ndisjoint = [\"tuple_field\"]\n{extra}"
        )
    };
    let parse =
        |extra: &str| crate::runtime_bounds::contracts::Contracts::parse_all(&[&file(extra)]);
    assert!(parse("").is_ok());
    assert!(
        parse("parameter_parts = { extension = \"x:y\", parts = \"z\", anonymous = \"_\" }\n")
            .is_ok()
    );
    assert!(parse("parameter_parts = { extension = \"x:y\" }\n").is_err());
    assert!(parse("parameter_parts = { extension = \"x:y\", parts = \"z\", anonymous = \"_\", more = 1 }\n").is_err());
}

fn checked_entries(function: &Function) -> super::Entries {
    let unit = unit();
    let tables = Tables::for_producer(&unit, &driver().unwrap()).unwrap();
    derive(&coverage("approximated"), function, &tables).parameter_entries
}

#[test]
fn a_missing_or_misowned_scalar_invalidates_the_group() {
    let scalar = Param {
        ty: U8,
        names: vec!["c"],
        parts: Some(json!([part("c", &[])])),
    };
    let mut f = Case::new(vec![pair(written()), scalar], &[("r", "c", "read")]).function();
    assert_eq!(checked_entries(&f).len(), 3);
    f.signature.parameters[1].symbol = "a".into();
    assert!(checked_entries(&f).is_empty());
    f.signature.parameters[1].symbol = "c".into();
    f.signature.parameters[1].bindings = Some(vec![]);
    f.extensions
        .as_mut()
        .unwrap()
        .get_mut("rust:node-observations")
        .unwrap()["blk"]["parameter_parts"]["pat1"] = json!([]);
    assert!(checked_entries(&f).is_empty());
}

#[test]
fn repeated_field_paths_or_unowned_symbols_leave_no_entry() {
    let duplicate = json!([part("a", &[1]), part("b", &[1])]);
    assert!(
        Case::new(vec![pair(duplicate)], &WRITE)
            .entries()
            .is_empty()
    );
    let mut f = Case::new(vec![pair(written())], &WRITE).function();
    assert_eq!(checked_entries(&f).len(), 2);
    let mut orphan = f.symbols[0].clone();
    orphan.id = "other".into();
    f.symbols.push(orphan);
    assert!(checked_entries(&f).is_empty());
    f.symbols.last_mut().unwrap().name = "ghost".into();
    assert!(checked_entries(&f).is_empty());
}

#[test]
fn alternative_and_deferred_operations_withhold_entry_reads() {
    use super::super::super::model::NodeKind;
    let mut f = Case::new(vec![pair(written())], &WRITE).function();
    assert_eq!(checked_entries(&f).len(), 2);
    f.nodes[0].kind = NodeKind::PatternOr;
    assert!(checked_entries(&f).is_empty());
    f.nodes[0].kind = NodeKind::Closure;
    f.nodes[0].modifiers.push("coroutine".into());
    assert!(checked_entries(&f).is_empty());
}

#[test]
fn a_compound_store_kills_at_completion_after_the_read_of_the_old_value() {
    let steps = [
        ("target", "a", "read_write"),
        ("rhs", "a", "read"),
        ("later", "a", "read"),
    ];
    let case = Case::new(vec![pair(written())], &steps);
    let node = |id: &str, kind: &str, children: &[&str]| {
        json!({"id":id,"kind":kind,"original_kind":kind,"children":children,
            "provenance":{"origin":"source"},"type":U8})
    };
    let nodes = vec![
        node("target", "identifier", &[]),
        node("rhs", "identifier", &[]),
        node("update", "compound_assignment", &["target", "rhs"]),
        node("later", "identifier", &[]),
        node("blk", "block", &["update", "later"]),
    ];
    let mut f = case.assemble(
        nodes,
        &["entry", "target", "rhs", "update", "later", "blk", "exit"],
    );
    let entries = checked_entries(&f);
    assert_eq!(entries["a"].reads, ["target", "rhs"]);
    assert_eq!(entries["a"].overwritten, ["update"]);
    assert!(entries["b"].overwritten.is_empty());

    // The tree alone cannot supply an unrecorded write.
    f.accesses[0].mode = super::super::super::model::AccessMode::Read;
    let entries = checked_entries(&f);
    assert_eq!(entries["a"].reads, ["target", "rhs", "later"]);
    assert!(entries["a"].overwritten.is_empty());
    f.accesses.remove(0);
    let entries = checked_entries(&f);
    assert_eq!(entries["a"].reads, ["rhs", "later"]);
    assert!(entries["a"].overwritten.is_empty());
}

#[test]
fn tuple_order_is_checked_independently_of_the_type() {
    let reversed = pair(json!([part("a", &[1]), part("b", &[0])]));
    assert!(Case::new(vec![reversed], &WRITE).entries().is_empty());
    let nested = |first, second| Param {
        ty: NESTED,
        names: vec!["a", "b"],
        parts: Some(json!([part("a", &[1, first]), part("b", &[1, second])])),
    };
    assert_eq!(Case::new(vec![nested(0, 1)], &WRITE).entries().len(), 2);
    assert!(Case::new(vec![nested(1, 0)], &WRITE).entries().is_empty());
}

#[test]
fn an_argument_claiming_its_neighbors_declaration_cannot_pass() {
    let second = Param {
        ty: PAIR,
        names: vec!["c", "d"],
        parts: Some(json!([part("c", &[0]), part("d", &[1])])),
    };
    let mut f = Case::new(vec![pair(written()), second], &WRITE).function();
    assert_eq!(checked_entries(&f).len(), 4);
    f.signature.parameters[0].bindings = Some(vec!["a".into(), "c".into()]);
    f.signature.parameters[1].bindings = Some(vec!["b".into(), "d".into()]);
    let parts = &mut f
        .extensions
        .as_mut()
        .unwrap()
        .get_mut("rust:node-observations")
        .unwrap()["blk"]["parameter_parts"];
    parts["pat0"][1]["symbol"] = json!("c");
    parts["pat1"][0]["symbol"] = json!("b");
    assert!(checked_entries(&f).is_empty());
}

#[test]
fn declaration_order_missing_spans_and_excessive_depth() {
    let case = Case::new(vec![pair(written())], &WRITE);
    let mut f = case.function();
    assert_eq!(checked_entries(&f).len(), 2);
    let a = f.symbols[1].declared.take();
    assert!(checked_entries(&f).is_empty());
    f.symbols[1].declared = f.symbols[2].declared.take();
    f.symbols[2].declared = a;
    assert!(checked_entries(&f).is_empty());
    let mut f = case.function();
    f.signature.parameters[0].span = None;
    assert!(checked_entries(&f).is_empty());
    assert_eq!(super::part(&part("a", &[0; 32]), "a"), Some(vec![0; 32]));
    assert_eq!(super::part(&part("a", &[0; 33]), "a"), None);
}

#[test]
fn a_receiver_is_separate_and_only_the_first_store_kills_the_entry_definition() {
    let steps = [
        ("recv_read", "recv", "read"),
        ("w", "a", "write"),
        ("w2", "a", "write"),
    ];
    let mut f = Case::new(vec![pair(written())], &steps).function();
    let mut receiver = f.symbols[1].clone();
    receiver.kind = "receiver".into();
    receiver.id = "recv".into();
    receiver.name = "self".into();
    f.symbols.push(receiver);
    f.signature.receiver =
        Some(serde_json::from_value(json!({"symbol":"recv","type":U8})).unwrap());
    let entries = checked_entries(&f);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries["a"].overwritten, ["w"]);
    assert_eq!(entries["b"].before, "recv_read");

    f.signature.receiver.as_mut().unwrap().symbol = "a".into();
    assert!(checked_entries(&f).is_empty());
    f.signature.receiver.as_mut().unwrap().symbol = "recv".into();
    f.signature.receiver.as_mut().unwrap().ty = PAIR.into();
    assert!(checked_entries(&f).is_empty());
    f.signature.receiver.as_mut().unwrap().ty = U8.into();
    let mut second = f.symbols.last().unwrap().clone();
    second.id = "another".into();
    f.symbols.push(second);
    assert!(checked_entries(&f).is_empty());
    f.symbols.pop();
    assert_eq!(checked_entries(&f).len(), 2);
    f.signature.receiver = None;
    assert!(checked_entries(&f).is_empty());
}

#[test]
fn coverage_of_exceptional_flow_changes_only_the_assumption() {
    let f = Case::new(vec![pair(written())], &WRITE).function();
    let unit = unit();
    let tables = Tables::for_producer(&unit, &driver().unwrap()).unwrap();
    let mut stated = coverage("approximated");
    let limited = derive(&stated, &f, &tables);
    assert_eq!(limited.assumptions.len(), 1);
    stated
        .capabilities
        .get_mut("exceptional-flow")
        .unwrap()
        .status = super::super::super::model::Status::Supported;
    let full = derive(&stated, &f, &tables);
    assert!(full.assumptions.is_empty());
    assert_eq!(full.parameter_entries.len(), 2);
    assert_eq!(full.parameter_entries, limited.parameter_entries);
}
