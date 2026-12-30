//! Completion values on the result edges of a real Rust capture (`testdata/unit-completions.rs`,
//! with `main` left out), and what removes them.

use crate::cpg::flow::{ResultEdge, derive};
use crate::cpg::model::{Document, Function, NodeKind, Type};
use crate::cpg::tree::Tables;
use crate::runtime_bounds::contracts::Contracts;
use serde_json::{Value as Json, json};

const CAPTURE: &str = include_str!("../../../testdata/unit-completions-rust.cpg.json");
/// The guard cases of `testdata/unit-guards.rs`, captured with the same driver, without `main`
/// and without the functions above.
const GUARDS: &str = include_str!("../../../testdata/unit-guards-rust.cpg.json");
const RUST: &str = include_str!("../../../../runtime_bounds/contracts/rust.toml");

/// A change to one of the guard capture's types.
type Retype = fn(&mut Type);

/// What each function's one return is expected to carry; `None` is an edge without a value.
const EMPTY: &[&str] = &[
    "u_block",
    "u_empty",
    "u_let",
    "u_tuple_tail",
    "u_break",
    "u_breaks",
    "u_while",
    "u_while_and",
    "u_while_continue",
    "u_while_let",
    "u_labeled",
    "u_break_block",
    "d_drop_break",
    "d_drop_block",
];
const ONE: &[&str] = &[
    "v_block",
    "v_nested",
    "v_break",
    "v_breaks",
    "v_break_block",
    "v_labeled",
    "v_outer",
    "v_inner",
];
const UNKNOWN: &[&str] = &[
    "n_opaque_tail",
    "n_opaque_unit_tail",
    "n_opaque_break",
    "n_mixed",
    "n_mixed_opaque",
    "n_if_tail",
    "n_for",
];
const UNREACHED: &[&str] = &["n_panic", "n_never", "n_loop"];

fn document() -> Document {
    serde_json::from_str(CAPTURE).unwrap()
}

fn function<'d>(doc: &'d Document, name: &str) -> &'d Function {
    let functions = doc.unit.as_ref().unwrap().functions.as_ref().unwrap();
    let definition = format!("def:witness::{name}");
    functions
        .iter()
        .find(|f| f.definition == definition)
        .unwrap()
}

fn edges(doc: &Document, function: &Function, tables: &Tables<'_>) -> Vec<ResultEdge> {
    derive(&doc.coverage, function, tables).results
}

/// The one result edge's value under the producer's own contract.
fn value(doc: &Document, function: &Function) -> Option<Json> {
    let tables = Tables::for_producer(doc.unit.as_ref().unwrap(), &doc.producer).unwrap();
    let [edge] = edges(doc, function, &tables).try_into().unwrap();
    edge.value
}

fn guards() -> Document {
    serde_json::from_str(GUARDS).unwrap()
}

fn integer(value: &str) -> Json {
    json!({"kind": "integer", "value": value})
}

fn changed(name: &str, change: impl FnOnce(&mut Function)) -> Option<Json> {
    let mut doc = document();
    let functions = doc.unit.as_mut().unwrap().functions.as_mut().unwrap();
    let definition = format!("def:witness::{name}");
    let at = functions.iter().position(|f| f.definition == definition);
    change(&mut functions[at.unwrap()]);
    value(&doc, function(&doc, name))
}

/// The node whose ID ends in `.{suffix}`, as the capture numbers each function's nodes.
fn node<'f>(function: &'f mut Function, suffix: &str) -> &'f mut crate::cpg::model::Node {
    let end = format!(".{suffix}");
    let found = function.nodes.iter_mut().find(|n| n.id.ends_with(&end));
    found.unwrap_or_else(|| panic!("no node {end}"))
}

fn empty() -> Json {
    json!({"kind": "tuple", "items": []})
}

fn one() -> Json {
    json!({"kind": "integer", "value": "1"})
}

#[test]
fn blocks_loops_and_pre_test_loops_complete_with_their_unit_or_carried_values() {
    let doc = document();
    for name in EMPTY {
        assert_eq!(value(&doc, function(&doc, name)), Some(empty()), "{name}");
    }
    for name in ONE {
        assert_eq!(value(&doc, function(&doc, name)), Some(one()), "{name}");
    }
    for name in UNKNOWN {
        assert_eq!(value(&doc, function(&doc, name)), None, "{name}");
    }
    let tables = Tables::for_producer(doc.unit.as_ref().unwrap(), &doc.producer).unwrap();
    for name in UNREACHED {
        assert!(
            edges(&doc, function(&doc, name), &tables).is_empty(),
            "{name}"
        );
    }
}

#[test]
fn without_the_contract_no_completion_has_a_value() {
    let mut doc = document();
    let all = || EMPTY.iter().chain(ONE).chain(UNKNOWN);
    let unit = doc.unit.as_ref().unwrap();
    let none = Tables::new(unit).unwrap();
    let unset = RUST.replace("unit_completions = true\n", "");
    assert_ne!(unset, RUST);
    let off = Contracts::parse_all(&[unset.as_str()]).unwrap();
    let off = Tables::with_contracts(unit, &off).unwrap();
    let on = Contracts::parse_all(&[RUST]).unwrap();
    let on = Tables::with_contracts(unit, &on).unwrap();
    for name in all() {
        let f = function(&doc, name);
        let [plain] = edges(&doc, f, &none).try_into().unwrap();
        let [unset] = edges(&doc, f, &off).try_into().unwrap();
        let [set] = edges(&doc, f, &on).try_into().unwrap();
        assert_eq!(plain.value, None, "{name}");
        assert_eq!(unset.value, None, "{name}");
        assert_eq!(set.value, value(&doc, f), "{name}");
        assert_eq!((&plain.source, &plain.ty), (&set.source, &set.ty));
    }

    // Another producer revision, or a unit in another language, has no contract here.
    doc.producer.version = "0.0.0".into();
    assert_eq!(value(&doc, function(&doc, "u_block")), None);
    let mut doc = document();
    doc.unit.as_mut().unwrap().language.name = "cxx".into();
    assert_eq!(value(&doc, function(&doc, "u_break")), None);
    for language in ["go", "cxx", "py"] {
        let rules = Contracts::embedded().pure_expressions(language);
        assert!(
            rules.is_none_or(|rules| !rules.unit_completions),
            "{language}"
        );
    }
}

#[test]
fn the_type_only_refuses_and_never_supplies_the_empty_product() {
    // `{h()}` is a unit block whose value is an opaque call, unlike `{1u8;}`.
    assert_eq!(
        value(&document(), function(&document(), "n_opaque_unit_tail")),
        None
    );
    let retyped = |f: &mut Function| node(f, "3").ty = Some("type:u8".into());
    assert_eq!(changed("u_block", retyped), None);
    let retyped = |f: &mut Function| node(f, "3").ty = Some("type:u8".into());
    assert_eq!(changed("u_break", retyped), None);
    // A tail of another type, or an adjusted one, could be converted on the way out.
    assert_eq!(
        changed("v_block", |f| node(f, "5").ty = Some("type:u16".into())),
        None
    );
    let coerced = |f: &mut Function| {
        node(f, "5").adjustments = Some(
            serde_json::from_value(json!([
                {"kind": "rust:never-to-any", "target": "type:u8"}
            ]))
            .unwrap(),
        );
    };
    assert_eq!(changed("v_block", coerced), None);
}

#[test]
fn synthetic_unsupported_or_ambiguous_shapes_have_no_value() {
    assert_eq!(changed("u_block", |f| node(f, "3").synthetic = true), None);
    assert_eq!(changed("u_block", |f| node(f, "6").synthetic = true), None);
    assert_eq!(
        changed("u_block", |f| node(f, "6").kind = NodeKind::Unsupported),
        None
    );
    // A break whose operand the producer marked synthetic may have lost its real one.
    assert_eq!(changed("v_break", |f| node(f, "6").synthetic = true), None);
    assert_eq!(changed("u_break", |f| node(f, "5").synthetic = true), None);
    assert_eq!(
        changed("v_break", |f| node(f, "5").children.push("x".into())),
        None
    );
    // A break transfer must leave a break node, for its own target.
    assert_eq!(
        changed("u_break", |f| node(f, "5").kind = NodeKind::Identifier),
        None
    );
    assert_eq!(
        changed("u_labeled", |f| node(f, "11").label = Some("'b".into())),
        None
    );
    assert_eq!(changed("u_labeled", |f| node(f, "11").label = None), None);
}

#[test]
fn every_transfer_into_the_site_must_be_one_of_its_completions() {
    let retag = |kind: &'static str, role: Option<&'static str>| {
        move |f: &mut Function| {
            let site = f
                .nodes
                .iter()
                .find(|n| n.id.ends_with(".3"))
                .unwrap()
                .id
                .clone();
            for edge in f.cfg.edges.iter_mut().filter(|e| e.target == site) {
                edge.kind = kind.into();
                edge.loop_role = role.map(Into::into);
            }
        }
    };
    // A loop is never fallen into, and a pre-test loop exits only from its guard.
    assert_eq!(changed("u_break", retag("normal", None)), None);
    // The same fall-through into a loop, with the same child: only a block takes it.
    assert_eq!(
        changed("u_block", |f| node(f, "3").kind = NodeKind::Loop),
        None
    );
    assert_eq!(changed("u_break", retag("break", None)), None);
    assert_eq!(changed("u_while", retag("normal", None)), None);
    assert_eq!(changed("u_while", retag("break", Some("loop_exit"))), None);
    assert_eq!(changed("u_block", retag("false", Some("loop_exit"))), None);
}

#[test]
fn a_fall_through_or_loop_exit_must_start_inside_its_construct() {
    // A transfer from outside a block with children, here the entry, skips its statements.
    let bypass = |f: &mut Function| {
        let mut extra = f.cfg.edges[0].clone();
        extra.id = "extra".into();
        extra.target = f
            .nodes
            .iter()
            .find(|n| n.id.ends_with(".3"))
            .unwrap()
            .id
            .clone();
        f.cfg.edges.push(extra);
    };
    assert_eq!(changed("u_block", bypass), None);
    // The statement that falls through is no longer the block's: only an item is.
    let moved = |f: &mut Function| {
        let mut item = node(f, "6").clone();
        item.id = item.id.replace(".6", ".99");
        item.kind = NodeKind::ItemDeclaration;
        item.children.clear();
        node(f, "3").children = vec![item.id.clone()];
        f.nodes.push(item);
    };
    assert_eq!(changed("u_block", moved), None);
    // Only a guard's own false exit finishes the loop normally.
    let elsewhere = |f: &mut Function| {
        let body = f
            .nodes
            .iter()
            .find(|n| n.id.ends_with(".6"))
            .unwrap()
            .id
            .clone();
        let exit = f.cfg.edges.iter_mut().find(|e| e.kind == "false").unwrap();
        exit.source = body;
    };
    assert_eq!(changed("u_while", elsewhere), None);
}

#[test]
fn a_completion_only_fills_in_an_operand_value_that_is_otherwise_unknown() {
    let fact = |f: &mut Function| {
        let site = f
            .nodes
            .iter()
            .find(|n| n.id.ends_with(".3"))
            .unwrap()
            .id
            .clone();
        f.values.push(
            serde_json::from_value(json!({
                "node": site, "type": "type:u8", "value": {"kind": "integer", "value": "5"}
            }))
            .unwrap(),
        );
    };
    assert_eq!(
        changed("v_block", fact),
        Some(json!({"kind": "integer", "value": "5"}))
    );
}

#[test]
fn a_literal_value_outside_its_type_refuses_the_completion() {
    let doc = guards();
    let of = |name: &str| value(&doc, function(&doc, name));
    // The producer gives a literal's source magnitude and spelling; the program wraps
    // `256u8` to 0 and `128i8` to -128, and `1e40f32` is infinite.
    for name in ["m_block", "m_break", "m_tuple", "m_i8", "m_f32"] {
        assert_eq!(of(name), None, "{name}");
    }
    assert_eq!(of("m_fits"), Some(integer("255")));
    assert_eq!(of("m_fits_i8"), Some(integer("127")));
    assert_eq!(
        of("m_tuple_fits"),
        Some(json!({"kind": "tuple", "items": [integer("255"), integer("1")]}))
    );
    assert_eq!(of("m_usize"), Some(integer("1")));
    assert_eq!(of("m_u128"), Some(integer(&u128::MAX.to_string())));
    // A width, a sign, a float width or a tuple arity the type does not give refuses.
    let retype = |id: &str, change: Retype| {
        let mut doc = guards();
        let unit = doc.unit.as_mut().unwrap();
        change(unit.types.iter_mut().find(|t| t.id == id).unwrap());
        doc
    };
    let checks: [(&str, &str, Retype); 4] = [
        ("m_fits", "type:u8", |t| t.bits = Some(24)),
        ("m_fits", "type:u8", |t| t.signed = None),
        ("m_fits_i8", "type:i8", |t| t.bits = Some(7)),
        ("m_tuple_fits", "type:(u8, u8)", |t| {
            drop(t.items.as_mut().unwrap().pop())
        }),
    ];
    for (name, id, change) in checks {
        let doc = retype(id, change);
        assert_eq!(value(&doc, function(&doc, name)), None, "{name} {id}");
    }
}

#[test]
fn a_coroutine_or_a_shadowed_label_below_the_site_refuses_the_completion() {
    let doc = guards();
    let of = |name: &str| value(&doc, function(&doc, name));
    // The flow walks an `async` body in place: its divergence hides `break 2u8`, and
    // the program returns 2 when `c` holds.
    for name in [
        "c_async",
        "c_async_panic",
        "c_async_closure",
        "c_async_unit",
    ] {
        assert_eq!(of(name), None, "{name}");
    }
    // A closure's body is a flow of its own, written as one vertex.
    assert_eq!(of("c_closure"), Some(one()));
    // `break 'a 3u8` from a macro caller leaves the macro's own `'a` loop.
    assert_eq!(of("h_shadow"), None);
    assert_eq!(of("h_plain_shadow"), None);
    assert_eq!(of("h_macro"), Some(one()));
    // Neither refusal depends on the case: marking a plain closure a coroutine, or
    // naming the labels alike, removes a value.
    let mut changed = guards();
    let functions = changed.unit.as_mut().unwrap().functions.as_mut().unwrap();
    let at = functions
        .iter()
        .position(|f| f.definition == "def:witness::c_closure");
    let f = &mut functions[at.unwrap()];
    let closure = f
        .nodes
        .iter_mut()
        .find(|n| n.kind == NodeKind::Closure)
        .unwrap();
    closure.modifiers.push("coroutine".into());
    assert_eq!(value(&changed, function(&changed, "c_closure")), None);
    let mut renamed = document();
    let functions = renamed.unit.as_mut().unwrap().functions.as_mut().unwrap();
    let at = functions
        .iter()
        .position(|f| f.definition == "def:witness::v_outer");
    for node in &mut functions[at.unwrap()].nodes {
        if node.kind == NodeKind::Loop {
            node.label = Some("'o".into());
        }
    }
    assert_eq!(value(&renamed, function(&renamed, "v_outer")), None);
}

#[test]
fn direct_breaks_and_break_with_the_empty_product_complete_alike() {
    let doc = guards();
    let of = |name: &str| value(&doc, function(&doc, name));
    assert_eq!(of("l_direct"), Some(one()));
    for name in [
        "l_direct_unit",
        "l_direct_paren",
        "b_unit_paren",
        "b_unit_mixed",
        "w_break",
    ] {
        assert_eq!(of(name), Some(empty()), "{name}");
    }
}

/// The focused compiler capture of unit-boundaries.rs without the observation harness.
fn boundaries() -> Document {
    serde_json::from_str(include_str!(
        "../../../testdata/unit-boundaries-rust.cpg.json"
    ))
    .unwrap()
}

#[test]
fn hidden_exits_prevent_a_constant_loop_result() {
    let doc = boundaries();
    for name in ["caught", "omitted"] {
        assert_eq!(value(&doc, function(&doc, name)), None, "{name}");
    }
    assert_eq!(value(&doc, function(&doc, "keep")), Some(one()));
    assert_eq!(value(&doc, function(&doc, "simple")), Some(empty()));
}

#[test]
fn source_float_text_cannot_establish_a_rounded_completion() {
    let doc = boundaries();
    for name in ["rounded", "tiny", "pair", "two_spellings"] {
        assert_eq!(value(&doc, function(&doc, name)), None, "{name}");
    }
}

#[test]
fn only_a_break_below_its_destination_can_supply_a_value() {
    let detach = |f: &mut Function| node(f, "4").children.clear();
    assert_eq!(changed("v_break", detach), None);
}

#[test]
fn a_hidden_transfer_is_refused_even_under_an_expression_statement() {
    for kind in [
        NodeKind::Unsupported,
        NodeKind::Extension,
        NodeKind::Propagate,
        NodeKind::Yield,
    ] {
        assert_eq!(
            changed("u_block", |f| node(f, "5").kind = kind),
            None,
            "{kind:?}"
        );
    }
}

#[test]
fn a_residual_break_must_not_hide_an_outer_result() {
    let doc: Document =
        serde_json::from_str(include_str!("../../../testdata/unit-breaks-rust.cpg.json")).unwrap();
    assert_eq!(value(&doc, function(&doc, "hidden")), None);
    assert_eq!(value(&doc, function(&doc, "redundant")), Some(one()));
}

#[test]
fn a_missing_value_carrying_route_prevents_agreement() {
    let missing = |f: &mut Function| {
        let first = f.nodes.iter().find(|n| n.kind == NodeKind::Break).unwrap();
        f.cfg.edges.retain(|e| e.source != first.id);
    };
    assert_eq!(changed("v_breaks", missing), None);
}
