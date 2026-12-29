use super::super::{Evaluator, ExactValue, PureExpressions, Scalar, result};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use serde_json::{Value, json};

fn contract(widths: &str) -> PureExpressions {
    toml::from_str(&format!(
        r#"
        producer = {{ name = "example", versions = ["1"] }}
        types = ["example:word", "example:byte", "example:short", "example:long", "example:signed",
                 "example:huge"]
        operators = ["add"]
        casts = ["integer_to_integer"]
        local_bindings = true
        [address_transfer]
        mode = "raw"
        pointees = ["example:byte"]
        pointer_widths = {widths}
    "#
    ))
    .unwrap()
}

fn roles() -> PureExpressions {
    contract("[16, 32, 64]")
}

fn types(width: u32) -> Value {
    let int = |id: &str, bits: u32, signed: bool| {
        json!({"id":id,"kind":"integer","spelling":id,"key":format!("example:{id}"),
               "bits":bits,"signed":signed})
    };
    let pointer = |id: &str, target: &str, mode: &str| json!({"id":id,"kind":"pointer","spelling":id,"mode":mode,"target":target});
    let mut word = int("word", width, false);
    word["pointer_sized"] = json!(true);
    json!([
        word,
        int("byte", 8, false),
        int("short", 16, false),
        int("long", 64, false),
        int("signed", 8, true),
        int("huge", 128, false),
        {"id":"pair","kind":"tuple","spelling":"(byte, byte)","items":["byte","byte"]},
        {"id":"T","kind":"parameter","spelling":"T","index":0},
        pointer("ptr", "byte", "raw"),
        pointer("ptr_long", "long", "raw"),
        pointer("ptr_pair", "pair", "raw"),
        pointer("ptr_param", "T", "raw"),
        pointer("ptr_ref", "byte", "shared"),
    ])
}

fn node(id: &str, kind: &str, ty: &str, children: &[&str]) -> Value {
    json!({"id":id,"kind":kind,"children":children,"type":ty,"original_kind":kind,
           "provenance":{"origin":"source"}})
}

fn literal(id: &str, ty: &str, n: i128) -> Value {
    let mut lit = node(id, "literal", ty, &[]);
    lit["value"] = json!({"kind":"integer","value":n.to_string()});
    lit
}

/// `n as <pointer> as <to>`, the tail of a block of type `to`.
fn direct(n: i128, from: &str, pointer: &str, to: &str) -> Vec<Value> {
    vec![
        node("top.block", "block", to, &["out"]),
        node("out", "cast", to, &["in"]),
        node("in", "cast", pointer, &["n"]),
        literal("n", from, n),
    ]
}

fn document(width: u32, nodes: Vec<Value>) -> Value {
    let mut doc: Value =
        serde_json::from_str(include_str!("../../../../testdata/example.cpg.json")).unwrap();
    doc["unit"]["target"]["pointer_width"] = json!(width);
    doc["unit"]["types"] = types(width);
    let function = &mut doc["unit"]["functions"][1];
    for field in ["refs", "symbols", "accesses", "places", "values"] {
        function[field] = json!([]);
    }
    function["nodes"] = json!(nodes);
    doc
}

/// `let a = n as ptr; a as <to>`, optionally with a mutable local.
fn staged(n: i128, to: &str, mutable: bool) -> Value {
    let mut pattern = node("pat", "pattern_binding", "ptr", &[]);
    pattern["binding_mode"] = json!("value");
    let mut doc = document(
        64,
        vec![
            node("top.block", "block", to, &["decl", "out"]),
            node("decl", "local_declaration", "ptr", &["pat", "in"]),
            pattern,
            node("in", "cast", "ptr", &["n"]),
            literal("n", "word", n),
            node("out", "cast", to, &["read"]),
            node("read", "identifier", "ptr", &[]),
        ],
    );
    let function = &mut doc["unit"]["functions"][1];
    function["symbols"] = json!([{"id":"s.a","name":"a","kind":"local","scope":"top",
        "node":"pat","mutable":mutable,"type":"ptr"}]);
    function["refs"] =
        json!([{"node":"read","status":"resolved","target":{"kind":"symbol","id":"s.a"}}]);
    function["accesses"] = json!([
        {"node":"read","symbol":"s.a","mode":"read"},
        {"node":"pat","symbol":"s.a","mode":"write"}
    ]);
    doc
}

fn evaluate(doc: Value, roles: &PureExpressions) -> Option<String> {
    let parsed: Document = serde_json::from_value(doc).unwrap();
    let mut found = None;
    with_facts(&parsed, "top", |facts| {
        found = result(facts, roles).map(|(root, value)| {
            assert_eq!(root, "top.block");
            match value {
                ExactValue::Integer(n) => n,
                other => panic!("{other:?}"),
            }
        });
    });
    found
}

fn check(doc: Value, expected: Option<&str>) {
    assert_eq!(evaluate(doc, &roles()).as_deref(), expected);
}

#[test]
fn a_direct_round_trip_keeps_the_address_and_narrows_it_to_the_destination() {
    for (n, to, want) in [
        (258, "byte", "2"),
        (2, "byte", "2"),
        (259, "byte", "3"),
        (514, "byte", "2"),
        (258, "word", "258"),
        (514, "word", "514"),
        (65794, "short", "258"),
        (258, "long", "258"),
        (258, "huge", "258"),
    ] {
        check(document(64, direct(n, "word", "ptr", to)), Some(want));
    }
    // Without the contract the cast stays unknown, as before.
    let mut plain = roles();
    plain.address_transfer = None;
    assert_eq!(
        evaluate(document(64, direct(258, "word", "ptr", "byte")), &plain),
        None
    );
}

#[test]
fn the_target_pointer_width_bounds_the_source_and_must_be_listed() {
    // `(4294967298 as word) as ptr as long` reduces the integer to the pointer width first.
    for (width, want) in [(16, "2"), (32, "2"), (64, "4294967298")] {
        let mut nodes = direct(4294967298, "word", "ptr", "long");
        nodes[3] = node("n", "cast", "word", &["wide"]);
        nodes.push(literal("wide", "long", 4294967298));
        check(document(width, nodes), Some(want));
        check(
            document(width, direct(258, "word", "ptr", "byte")),
            Some("2"),
        );
        check(
            document(width, direct(258, "short", "ptr", "word")),
            Some("258"),
        );
    }
    // A source wider than the pointer is not converted here.
    for (width, want) in [(16, None), (32, None), (64, Some("4294967298"))] {
        check(
            document(width, direct(4294967298, "long", "ptr", "long")),
            want,
        );
    }
    let only_wide = contract("[64]");
    let narrow = document(32, direct(258, "word", "ptr", "byte"));
    assert_eq!(evaluate(narrow, &only_wide), None);
    // A pointer-sized integer must have the target's width.
    let mut doc = document(64, direct(258, "word", "ptr", "byte"));
    doc["unit"]["types"][0]["bits"] = json!(32);
    check(doc, None);
}

#[test]
fn an_immutable_local_carries_the_address_to_a_later_cast() {
    check(staged(258, "byte", false), Some("2"));
    check(staged(258, "word", false), Some("258"));
    check(staged(258, "byte", true), None);
    // Any other write to the local, or a read that resolves elsewhere, refuses the binding.
    let mut written = staged(258, "byte", false);
    written["unit"]["functions"][1]["accesses"][0]["mode"] = json!("write");
    check(written, None);
    let mut elsewhere = staged(258, "byte", false);
    elsewhere["unit"]["functions"][1]["refs"][0]["status"] = json!("unresolved");
    check(elsewhere, None);
}

#[test]
fn only_unsigned_integers_and_listed_raw_pointees_carry_an_address() {
    for doc in [
        document(64, direct(2, "word", "ptr", "signed")),
        document(64, direct(2, "signed", "ptr", "byte")),
        document(64, direct(258, "word", "ptr_long", "byte")),
        document(64, direct(258, "word", "ptr_pair", "byte")),
        document(64, direct(258, "word", "ptr_param", "byte")),
        document(64, direct(258, "word", "ptr_ref", "byte")),
    ] {
        check(doc, None);
    }
}

#[test]
fn adjusted_indirect_or_unknown_pointers_have_no_address() {
    let mut adjusted = document(64, direct(258, "word", "ptr", "byte"));
    adjusted["unit"]["functions"][1]["nodes"][2]["adjustments"] = json!([{"kind":"deref"}]);
    check(adjusted, None);
    let mut synthetic = document(64, direct(258, "word", "ptr", "byte"));
    synthetic["unit"]["functions"][1]["nodes"][2]["synthetic"] = json!(true);
    check(synthetic, None);
    // A pointer-to-pointer cast in between.
    let mut nodes = direct(258, "word", "ptr", "byte");
    nodes[1]["children"] = json!(["again"]);
    nodes.push(node("again", "cast", "ptr", &["in"]));
    check(document(64, nodes), None);
    // An integer that is not known.
    let mut unknown = direct(258, "word", "ptr", "byte");
    unknown[3] = node("n", "identifier", "word", &[]);
    check(document(64, unknown), None);
}

#[test]
fn a_pointer_is_never_a_result() {
    let mut nodes = direct(258, "word", "ptr", "byte");
    nodes.remove(1);
    nodes[0] = node("top.block", "block", "ptr", &["in"]);
    check(document(64, nodes), None);
}

#[test]
fn a_pointer_sized_destination_must_have_the_target_width() {
    let to_word = |bits: u32| {
        let mut doc = document(64, direct(258, "short", "ptr", "word"));
        doc["unit"]["types"][0]["bits"] = json!(bits);
        doc
    };
    check(to_word(64), Some("258"));
    // The kind takes the target's width, but the type's own width disagrees.
    check(to_word(32), None);
}

#[test]
fn only_a_plain_cast_or_a_local_is_followed_to_an_address() {
    check(document(64, direct(258, "word", "ptr", "byte")), Some("2"));
    // `{ n as ptr } as byte`: a block that yields the pointer is not followed.
    let mut nodes = direct(258, "word", "ptr", "byte");
    nodes[1]["children"] = json!(["inner"]);
    nodes.push(node("inner", "block", "ptr", &["in"]));
    check(document(64, nodes), None);
    // A cast that resolves to a declared conversion is not a plain cast.
    let mut converted = document(64, direct(258, "word", "ptr", "byte"));
    converted["unit"]["functions"][1]["refs"] = json!([{"node":"in","status":"resolved",
        "target":{"kind":"definition","id":"def:larger"}}]);
    check(converted, None);
}

#[test]
fn a_known_non_integer_source_is_not_an_address() {
    let mut roles = roles();
    roles.types.insert("example:flag".into());
    let flagged = |nodes: Vec<Value>| {
        let mut doc = document(64, nodes);
        doc["unit"]["types"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"flag","kind":"bool","spelling":"flag","key":"example:flag"}));
        doc
    };
    let word = flagged(direct(1, "word", "ptr", "byte"));
    assert_eq!(evaluate(word, &roles).as_deref(), Some("1"));
    // `true as ptr as byte`: the source has a known value, but no address.
    let mut nodes = direct(1, "word", "ptr", "byte");
    nodes[3] = node("n", "literal", "flag", &[]);
    nodes[3]["value"] = json!({"kind":"bool","value":"true"});
    assert_eq!(evaluate(flagged(nodes), &roles), None);
}

#[test]
fn a_destructuring_declaration_binds_no_address() {
    let mut doc = staged(258, "byte", false);
    let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
    nodes[2]["children"] = json!(["inner"]);
    let mut inner = node("inner", "pattern_binding", "ptr", &[]);
    inner["binding_mode"] = json!("value");
    nodes.push(inner);
    check(doc, None);
}

/// The address of the staged read after its local is bound to `binding`.
fn read_address(binding: Scalar) -> Option<i128> {
    let parsed: Document = serde_json::from_value(staged(258, "byte", false)).unwrap();
    let roles = roles();
    let mut found = None;
    with_facts(&parsed, "top", |facts| {
        let mut eval = Evaluator {
            facts,
            profile: &roles,
            locals: Default::default(),
            parameters: Default::default(),
        };
        eval.locals.insert("pat".into(), binding);
        found = eval.address(facts.body.node("read").unwrap(), 8);
    });
    found
}

#[test]
fn a_pointer_read_has_an_address_only_from_an_address_binding() {
    assert_eq!(read_address(Scalar::ExactAddress(258)), Some(258));
    // Declarations never bind a number to a pointer local; such a binding is still no address.
    for other in [Scalar::Int(258), Scalar::Bool(true)] {
        assert_eq!(read_address(other), None);
    }
}
