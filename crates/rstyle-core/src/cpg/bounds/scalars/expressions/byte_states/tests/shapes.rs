//! Captured shapes, and the smallest edits of them, at each refusal of the byte-state reader,
//! each beside the accepted shape it departs from.

use super::super::super::{Evaluator, Scalar};
use super::super::{Byte, Kind};
use super::{
    GUARDED, INIT, PROVENANCE, Validity, WRAPPED, graph, integer, observe, single, summary,
    with_layout,
};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::{Dispatch, Document, Node, NodeKind};
use crate::runtime_bounds::Integer;
use serde_json::{Value, json};

const FIXED: &str = include_str!("../../../../../testdata/fixed-sequences.cpg.json");
const CLASSED: &str =
    include_str!("../../../../../testdata/callback-free-classed-production.cpg.json");

type Change = fn(&mut Value);

/// Run `test` with the profile's reader over one function of the graph.
fn read(doc: &Value, function: &str, test: impl FnOnce(&Evaluator<'_, '_, '_>)) {
    let doc: Document = serde_json::from_value(doc.clone()).unwrap();
    with_facts(&doc, function, |facts| {
        let reader = Evaluator {
            facts,
            profile: facts.tables.pure_expressions().unwrap(),
            locals: Default::default(),
            parameters: Default::default(),
        };
        test(&reader);
    });
}

/// The function's one node that passes `test`.
fn unique<'a>(reader: &Evaluator<'_, '_, 'a>, test: impl Fn(&Node) -> bool) -> &'a Node {
    let mut nodes = reader.facts.body.function.nodes.iter().filter(|n| test(n));
    let node = nodes.next().expect("a matching node");
    assert!(nodes.next().is_none(), "one matching node");
    node
}

fn function<'v>(doc: &'v mut Value, name: &str) -> &'v mut Value {
    let functions = doc["unit"]["functions"].as_array_mut().unwrap();
    functions.iter_mut().find(|f| f["name"] == name).unwrap()
}

/// The one row of a function's table that passes `test`.
fn row<'v>(function: &'v mut Value, table: &str, test: fn(&Value) -> bool) -> &'v mut Value {
    let mut rows = function[table]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .filter(|r| test(r));
    let row = rows.next().expect(table);
    assert!(rows.next().is_none(), "one row of {table}");
    row
}

fn bytes_of(doc: &Value, function: &str, test: fn(&Node) -> bool) -> Option<String> {
    let mut found = None;
    read(doc, function, |reader| {
        found = reader.bytes(unique(reader, test), 32).map(|b| summary(&b));
    });
    found
}

fn is_call(node: &Node) -> bool {
    node.kind == NodeKind::Call
}

#[test]
fn exact_values_encode_back_to_their_source_bytes_in_either_stated_order() {
    let big = with_layout(INIT, Some("E-m:e-i64:64"));
    for doc in [&graph(INIT), &big] {
        // The word is 513 or 258, and either way its bytes are the listed ones.
        assert_eq!(bytes_of(doc, "pair", is_call).as_deref(), Some("1 2"));
        assert_eq!(bytes_of(doc, "flag", is_call).as_deref(), Some("1"));
    }
    let unordered = with_layout(INIT, None);
    assert_eq!(
        bytes_of(&unordered, "pair", is_call).as_deref(),
        Some("? ?")
    );
    assert_eq!(bytes_of(&unordered, "flag", is_call).as_deref(), Some("1"));
}

#[test]
fn only_a_value_of_the_layout_kind_encodes() {
    let byte = Kind::Int(Integer {
        bits: 8,
        signed: false,
    });
    read(&graph(INIT), "pair", |reader| {
        let encode = |value: Scalar, kind: Kind, width: usize| reader.encode(&value, kind, width);
        assert_eq!(
            encode(Scalar::Bool(false), Kind::Bool, 1),
            Some(vec![Byte::known(0)])
        );
        assert_eq!(
            encode(Scalar::Int(-1), byte, 1),
            Some(vec![Byte::known(255)])
        );
        // The evaluator's values already fit their kind, so only a direct call mismatches.
        assert_eq!(encode(Scalar::Int(1), Kind::Bool, 1), None);
        assert_eq!(encode(Scalar::Bool(true), byte, 1), None);
        assert_eq!(encode(Scalar::Real(1.0), Kind::Real(32), 4), None);
    });
}

/// `word` as `transmute::<[u8; 4], char>(bytes)`.
fn character(bytes: [u8; 4]) -> Value {
    let mut doc = graph(INIT);
    let callee = "unsafe fn([u8; 4]) -> char {std::intrinsics::transmute::<[u8; 4], char>}";
    let types = doc["unit"]["types"].as_array_mut().unwrap();
    types.push(json!({"id":"type:char","key":"rust:char","kind":"char","spelling":"char"}));
    types.push(
        json!({"definition":"def:core::intrinsics::transmute","id":format!("type:{callee}"),
        "kind":"function","modifiers":["unsafe"],"parameters":["type:[u8; 4]"],
        "result":"type:char","spelling":callee}),
    );
    let word = function(&mut doc, "word");
    word["signature"]["result"] = json!("type:char");
    let mut literals = bytes.iter();
    for node in word["nodes"].as_array_mut().unwrap() {
        match node["kind"].as_str().unwrap() {
            "identifier" => node["type"] = json!(format!("type:{callee}")),
            "literal" => node["value"]["value"] = json!(literals.next().unwrap().to_string()),
            "call" | "block" => node["type"] = json!("type:char"),
            _ => {}
        }
    }
    row(word, "refs", |r| r.get("dispatch").is_some())["instance_arguments"] =
        json!(["type:[u8; 4]", "type:char"]);
    doc
}

#[test]
fn a_character_read_is_its_code_point_only_inside_the_domain() {
    for (bytes, status, word, value) in [
        (
            [0x41, 0, 0, 0],
            Validity::Valid,
            "65",
            Some(Scalar::Int(65)),
        ),
        ([0, 0xd8, 0, 0], Validity::Invalid, "55296", None),
    ] {
        let doc = character(bytes);
        let outcome = observe(&doc, "word");
        let listed = bytes.map(|b| b.to_string()).join(" ");
        assert_eq!(single(&outcome), (status, Some(word), listed), "{word}");
        // A character is no exact integer root, though the read has its value.
        assert_eq!(outcome.root, None, "{word}");
        read(&doc, "word", |reader| {
            assert_eq!(reader.value(unique(reader, is_call), 32), value, "{word}");
        });
    }
}

#[test]
fn a_library_method_of_a_primitive_receiver_is_not_a_wrapper_read() {
    let doc = graph(CLASSED);
    // `c.len_utf8()` for a `char` local of a captured production function.
    read(&doc, "cpg::effects::EffectClasses::classed", |reader| {
        let length = Some("def:core::char::methods::{impl#0}::len_utf8");
        let refs = &reader.facts.body.function.refs;
        let mut sites = refs
            .iter()
            .filter(|r| r.target.as_ref().and_then(|t| t.id.as_deref()) == length)
            .peekable();
        assert!(sites.peek().is_some());
        for site in sites {
            let call = reader.facts.body.node(&site.node).unwrap();
            let (operation, receiver) = reader.unary_method(call).unwrap();
            assert_eq!(operation, "rust:char.len_utf8");
            assert_eq!(receiver.ty.as_deref(), Some("type:char"));
            assert!(reader.assumed(call).is_none());
            assert_eq!(reader.byte_representation(call), None);
        }
    });
    read(&graph(INIT), "kept", |reader| {
        let read = unique(reader, |n| is_call(n) && n.ty.as_deref() == Some("type:u8"));
        assert!(reader.assumed(read).is_some());
    });
}

#[test]
fn a_static_call_of_an_array_type_is_no_wrapper_constructor() {
    read(&graph(INIT), "kept", |reader| {
        let new = unique(reader, |n| is_call(n) && n.ty.as_deref() == Some(WRAPPED));
        let (operation, inner) = reader.constructed(new).unwrap();
        assert_eq!(
            (operation, inner.id.as_str()),
            ("rust:maybe_uninit.new", "type:u8")
        );
    });
    // The inner `transmute::<[u8;1], [bool;1]>([2])` resolves to a library function.
    read(&graph(GUARDED), "invalid", |reader| {
        let array = Some("type:[bool; 1]");
        let inner = unique(reader, |n| is_call(n) && n.ty.as_deref() == array);
        let site = reader.facts.reference(inner).unwrap();
        let tables = reader.facts.tables;
        assert!(tables.resolved_function(site, Dispatch::Static).is_some());
        assert!(reader.constructed(inner).is_none());
    });
}

#[test]
fn constructors_need_their_instantiated_parameter_list() {
    let source = graph(INIT);
    assert_eq!(observe(&source, "kept").root, integer(7));
    assert_eq!(observe(&source, "zero").root, integer(0));
    for (name, definition, parameters) in [
        ("kept", super::NEW, Value::Null),
        ("kept", super::NEW, json!([])),
        ("kept", super::NEW, json!(["type:u32"])),
        ("zero", super::ZEROED, Value::Null),
        ("zero", super::ZEROED, json!(["type:u8"])),
    ] {
        let mut doc = source.clone();
        let types = doc["unit"]["types"].as_array_mut().unwrap();
        let ty = types
            .iter_mut()
            .find(|t| t["definition"] == definition)
            .unwrap();
        ty["parameters"] = parameters;
        let result = observe(&doc, name);
        assert!(result.entries.is_empty(), "{name} {definition}");
        assert_eq!(result.root, None);
    }
}

#[test]
fn a_list_of_elements_needs_an_array_layout() {
    let mut doc = graph(INIT);
    let array = |n: &Node| n.kind == NodeKind::Array;
    assert_eq!(bytes_of(&doc, "flag", array).as_deref(), Some("1"));
    let flag = function(&mut doc, "flag");
    row(flag, "nodes", |n| n["kind"] == "array")["type"] = json!(WRAPPED);
    assert_eq!(bytes_of(&doc, "flag", array), None);
}

#[test]
fn only_listed_constructed_or_named_arrays_have_bytes() {
    let doc = graph(INIT);
    let array = |n: &Node| n.kind == NodeKind::Array;
    assert_eq!(bytes_of(&doc, "local", array).as_deref(), Some("3 0"));
    // The binding is the site of the local, not a value.
    let binding = |n: &Node| n.kind == NodeKind::PatternBinding;
    assert_eq!(bytes_of(&doc, "local", binding), None);
    // `fn computed_receiver() -> [u8; 4] { loop {} }`: a block is not followed to its tail.
    let block = |n: &Node| n.kind == NodeKind::Block && n.ty.as_deref() == Some("type:[u8; 4]");
    assert_eq!(bytes_of(&graph(FIXED), "computed_receiver", block), None);
}

/// `[1, loop {}]`: the producer records the element's own type and its coercion.
fn diverging(doc: &mut Value) {
    let bottom = json!({"id":"type:!","kind":"bottom","spelling":"!"});
    doc["unit"]["types"].as_array_mut().unwrap().push(bottom);
    let pair = function(doc, "pair");
    let last = row(pair, "nodes", |n| n["value"]["value"] == "2");
    *last = json!({"id":last["id"].clone(),"kind":"loop","original_kind":"expr_loop",
        "children":[],"type":"type:!","provenance":{"origin":"source"},
        "adjustments":[{"kind":"rust:never-to-any","target":"type:u8"}]});
}

#[test]
fn a_listing_needs_plain_elements_of_its_element_type() {
    assert_eq!(single(&observe(&graph(INIT), "pair")).1, Some("513"));
    let changes: [(&str, Change); 2] = [
        ("folded", |doc| {
            let array = row(function(doc, "pair"), "nodes", |n| n["kind"] == "array");
            array["value"] = json!({"kind":"integer","value":"513"});
        }),
        ("diverging", diverging),
    ];
    for (label, change) in changes {
        let mut doc = graph(INIT);
        change(&mut doc);
        let outcome = observe(&doc, "pair");
        assert!(outcome.entries.is_empty(), "{label}");
        assert_eq!(outcome.root, None, "{label}");
    }
}

fn borrow(function: &mut Value) -> &mut Value {
    row(function, "nodes", |n| n["kind"] == "reference")
}

fn place(function: &mut Value) -> &mut Value {
    row(function, "refs", |r| r["target"]["id"] == "def:witness::X")
}

#[test]
fn an_unadjusted_reference_names_the_same_storage() {
    let fragments = "p0 p1 p2 p3 p4 p5 p6 p7";
    for name in ["address", "local_address"] {
        let mut doc = graph(PROVENANCE);
        let original = observe(&doc, name);
        let reference = borrow(function(&mut doc, name)).as_object_mut().unwrap();
        assert!(reference.remove("adjustments").is_some());
        let expected = (Validity::Unknown, None, fragments.into());
        let outcome = observe(&doc, name);
        assert_eq!(single(&outcome), expected, "{name}");
        assert_eq!(outcome.entries, original.entries);
    }
}

#[test]
fn an_address_needs_one_resolved_place_naming_storage() {
    let changes: [(&str, Change); 5] = [
        ("no place", |f| borrow(f)["children"] = json!([])),
        ("synthetic place", |f| {
            row(f, "nodes", |n| n["type"] == "type:u8")["synthetic"] = json!(true);
        }),
        ("dependent", |f| place(f)["status"] = json!("dependent")),
        ("instance", |f| {
            place(f)["instance_arguments"] = json!(["type:u8"])
        }),
        ("field", |f| place(f)["target"]["kind"] = json!("field")),
    ];
    for (label, change) in changes {
        let mut doc = graph(PROVENANCE);
        change(function(&mut doc, "address"));
        let outcome = observe(&doc, "address");
        assert!(outcome.entries.is_empty(), "{label}");
        assert_eq!(outcome.root, None, "{label}");
    }
}

#[test]
fn an_annotated_local_is_not_followed_to_its_initializer() {
    // `let bytes: [u8; 2] = [3, 0];` records the annotation between binding and value.
    let mut doc = graph(INIT);
    let local = function(&mut doc, "local");
    let declaration = row(local, "nodes", |n| n["kind"] == "local_declaration");
    let children = declaration["children"].as_array_mut().unwrap();
    children.insert(1, json!("annotation"));
    local["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"annotation",
        "kind":"type_annotation","original_kind":"ty_annotation","children":[],
        "type":"type:[u8; 2]","provenance":{"origin":"source"}}));
    let outcome = observe(&doc, "local");
    assert!(outcome.entries.is_empty());
    assert_eq!(outcome.root, None);
}

#[test]
fn a_local_is_followed_only_within_the_access_bound() {
    for (total, root) in [(256, integer(3)), (257, None)] {
        let mut doc = graph(INIT);
        let accesses = function(&mut doc, "local")["accesses"]
            .as_array_mut()
            .unwrap();
        let start = accesses.len();
        accesses.extend(
            (start..total)
                .map(|i| json!({"mode":"read","node":format!("other.{i}"),"symbol":"other"})),
        );
        let outcome = observe(&doc, "local");
        assert_eq!(outcome.root, root, "{total}");
        assert_eq!(
            outcome.entries.len(),
            usize::from(root.is_some()),
            "{total}"
        );
    }
}
