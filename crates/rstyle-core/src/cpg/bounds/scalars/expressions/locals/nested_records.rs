//! Records that hold records, in the shape the Rust producer gives them:
//! `let a = S { x: 1, y: N { v: 2 } }; let b = S { y: N { v: 7 }, ..a }; b.x`,
//! and `let c = b.x; let d = b.y; c.v * 10 + d.v` when both fields are records.

use super::super::tests::expression;
use super::super::{ExactValue, PureExpressions, result};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::Contracts;
use serde_json::{Value, json};

mod budget;

const NUMBER: &str = "type:u32";

fn node(id: &str, kind: &str, children: &[&str], ty: &str) -> Value {
    json!({"id":id, "kind":kind, "children":children, "type":ty,
           "original_kind":kind, "provenance":{"origin":"source"}})
}

#[derive(Default)]
struct Body {
    nodes: Vec<Value>,
    locals: Vec<(String, String)>,
    reads: Vec<(String, String)>,
}

impl Body {
    fn literal(&mut self, id: &str, value: u8) -> String {
        let mut literal = node(id, "literal", &[], NUMBER);
        literal["value"] = json!({"kind":"integer","value":value.to_string()});
        self.nodes.push(literal);
        id.to_owned()
    }

    /// `N { v }` with `v` a literal.
    fn inner(&mut self, id: &str, value: u8) -> String {
        let v = self.literal(&format!("{id}.v"), value);
        self.construction(id, ("inner", &["v"]), &[&v])
    }

    fn construction(
        &mut self,
        id: &str,
        (ty, members): (&str, &[&str]),
        operands: &[&str],
    ) -> String {
        let mut record = node(id, "record_construction", operands, ty);
        record["members"] = json!(members);
        self.nodes.push(record);
        id.to_owned()
    }

    fn read(&mut self, id: &str, local: &str, ty: &str) -> String {
        self.nodes.push(node(id, "identifier", &[], ty));
        self.reads.push((id.to_owned(), local.to_owned()));
        id.to_owned()
    }

    fn field(&mut self, id: &str, (member, index, ty): (&str, u32, &str), base: &str) -> String {
        let mut field = node(id, "field_access", &[base], ty);
        field["member"] = json!(member);
        field["member_index"] = json!(index);
        self.nodes.push(field);
        id.to_owned()
    }

    fn local(&mut self, name: &str, ty: &str, init: &str) -> String {
        let binding = format!("{name}.binding");
        self.nodes
            .push(node(name, "local_declaration", &[&binding, init], ty));
        let mut pattern = node(&binding, "pattern_binding", &[], ty);
        pattern["binding_mode"] = json!("value");
        self.nodes.push(pattern);
        self.locals.push((name.to_owned(), ty.to_owned()));
        name.to_owned()
    }

    fn operator(&mut self, id: &str, op: &str, operands: [&str; 2]) -> String {
        let mut sum = node(id, "operator", &operands, NUMBER);
        sum["operator"] = json!(op);
        self.nodes.push(sum);
        id.to_owned()
    }

    fn document(mut self, statements: &[&str], fields: [&str; 2]) -> Value {
        let children: Vec<&str> = statements.to_vec();
        self.nodes
            .insert(0, node("top.block", "block", &children, NUMBER));
        let mut doc = expression("add", 0, 0);
        let unit = &mut doc["unit"];
        unit["types"][1] = json!({"id":NUMBER,"spelling":"u8","kind":"integer","bits":8,
                                  "signed":false,"key":"rust:u8"});
        let declared = |name: &str, ty: &str| json!({"name":name,"type":ty});
        unit["types"].as_array_mut().unwrap().extend([
            json!({"id":"pair","spelling":"S","kind":"record","definition":"pair-decl",
                   "fields":[declared("x", fields[0]), declared("y", fields[1])]}),
            json!({"id":"inner","spelling":"N","kind":"record","definition":"inner-decl",
                   "fields":[declared("v", NUMBER)]}),
        ]);
        let identity = json!({"rust:compiler-identity":{"def_kind":"Struct"}});
        unit["definitions"].as_array_mut().unwrap().extend([
            json!({"id":"pair-decl","name":"S","kind":"type","scope":"unit",
                   "stable_identity":"example::S","extensions":identity}),
            json!({"id":"inner-decl","name":"N","kind":"type","scope":"unit",
                   "stable_identity":"example::N","extensions":identity}),
        ]);
        let f = &mut unit["functions"][1];
        f["nodes"] = json!(self.nodes);
        f["places"] = json!([]);
        f["symbols"] = json!(
            self.locals
                .iter()
                .map(|(name, ty)| json!({
                    "id":name,"node":format!("{name}.binding"),"type":ty,
                    "name":name,"kind":"local","mutable":false,"scope":"top"
                }))
                .collect::<Vec<_>>()
        );
        f["refs"] = json!(
            self.reads
                .iter()
                .map(|(node, symbol)| json!({
                    "node":node,"status":"resolved","target":{"kind":"symbol","id":symbol}
                }))
                .collect::<Vec<_>>()
        );
        let writes = self.locals.iter().map(
            |(name, _)| json!({"node":format!("{name}.binding"),"symbol":name,"mode":"write"}),
        );
        let reads = (self.reads.iter())
            .map(|(node, symbol)| json!({"node":node,"symbol":symbol,"mode":"read"}));
        f["accesses"] = json!(writes.chain(reads).collect::<Vec<_>>());
        doc
    }
}

/// `S { x: u8, y: N }`: `a = S { x: 1, y: N { v: 2 } }`, then `b` writes `member` with 7
/// and takes the other field from `a`. The tail reads `b.x`, or binds `c = b.y` and reads `c.v`.
fn mixed(member: &str, rebound: bool) -> Value {
    let mut body = Body::default();
    let x = body.literal("a.x", 1);
    let y = body.inner("a.y", 2);
    let a_init = body.construction("a.init", ("pair", &["x", "y"]), &[&x, &y]);
    let a = body.local("a", "pair", &a_init);
    let operand = if member == "x" {
        body.literal("b.named", 7)
    } else {
        body.inner("b.named", 7)
    };
    let base = body.read("b.base", "a", "pair");
    let b_init = body.construction("b.init", ("pair", &[member]), &[&operand, &base]);
    let b = body.local("b", "pair", &b_init);
    if !rebound {
        let read = body.read("tail.b", "b", "pair");
        let tail = body.field("tail", ("x", 0, NUMBER), &read);
        return body.document(&[&a, &b, &tail], [NUMBER, "inner"]);
    }
    let read = body.read("c.b", "b", "pair");
    let c_init = body.field("c.init", ("y", 1, "inner"), &read);
    let c = body.local("c", "inner", &c_init);
    let read = body.read("tail.c", "c", "inner");
    let tail = body.field("tail", ("v", 0, NUMBER), &read);
    body.document(&[&a, &b, &c, &tail], [NUMBER, "inner"])
}

/// `S { x: N, y: N }`: `a = S { x: N { v: 1 }, y: N { v: 2 } }`, `b` writes `member` with
/// `N { v: 3 }`, then `let c = b.x; let d = b.y; c.v * 10 + d.v`.
fn owned(member: &str) -> Value {
    let mut body = Body::default();
    let x = body.inner("a.x", 1);
    let y = body.inner("a.y", 2);
    let a_init = body.construction("a.init", ("pair", &["x", "y"]), &[&x, &y]);
    let a = body.local("a", "pair", &a_init);
    let operand = body.inner("b.named", 3);
    let base = body.read("b.base", "a", "pair");
    let b_init = body.construction("b.init", ("pair", &[member]), &[&operand, &base]);
    let b = body.local("b", "pair", &b_init);
    let mut moved = Vec::new();
    for (name, field, index) in [("c", "x", 0), ("d", "y", 1)] {
        let read = body.read(&format!("{name}.b"), "b", "pair");
        let init = body.field(&format!("{name}.init"), (field, index, "inner"), &read);
        moved.push(body.local(name, "inner", &init));
    }
    let c = body.read("tail.c", "c", "inner");
    let c = body.field("tail.c.v", ("v", 0, NUMBER), &c);
    let ten = body.literal("ten", 10);
    let tens = body.operator("tens", "mul", [&c, &ten]);
    let d = body.read("tail.d", "d", "inner");
    let d = body.field("tail.d.v", ("v", 0, NUMBER), &d);
    let tail = body.operator("tail", "add", [&tens, &d]);
    body.document(&[&a, &b, &moved[0], &moved[1], &tail], ["inner", "inner"])
}

fn rust() -> PureExpressions {
    let contracts = Contracts::embedded();
    contracts.pure_expressions("rust").unwrap().clone()
}

fn evaluate(doc: Value, contract: &PureExpressions) -> Option<i32> {
    let parsed: Document = serde_json::from_value(doc).unwrap();
    let mut value = None;
    with_facts(&parsed, "top", |facts| {
        let answer = result(facts, contract);
        if let Some((_, ExactValue::Integer(n))) = &answer {
            value = Some(n.parse::<i32>().unwrap());
        }
        let expected = value.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
        assert_eq!(answer, expected);
    });
    value
}

fn function(doc: &mut Value) -> &mut Value {
    &mut doc["unit"]["functions"][1]
}

fn node_mut<'a>(doc: &'a mut Value, id: &str) -> &'a mut Value {
    let nodes = function(doc)["nodes"].as_array_mut().unwrap();
    nodes.iter_mut().find(|n| n["id"] == id).unwrap()
}

fn named<'a>(doc: &'a mut Value, table: &str, id: &str) -> &'a mut Value {
    let rows = doc["unit"][table].as_array_mut().unwrap();
    rows.iter_mut().find(|row| row["id"] == id).unwrap()
}

fn symbol<'a>(doc: &'a mut Value, id: &str) -> &'a mut Value {
    let symbols = function(doc)["symbols"].as_array_mut().unwrap();
    symbols.iter_mut().find(|s| s["id"] == id).unwrap()
}

#[test]
fn an_update_keeps_or_replaces_a_nested_record_field() {
    let rust = rust();
    // `b.x` is written (7) or comes from `a` (1) beside a moved record field.
    assert_eq!(evaluate(mixed("x", false), &rust), Some(7));
    assert_eq!(evaluate(mixed("y", false), &rust), Some(1));
    // Binding `c = b.y` keeps the record from the base (2) or from the operand (7).
    assert_eq!(evaluate(mixed("x", true), &rust), Some(2));
    assert_eq!(evaluate(mixed("y", true), &rust), Some(7));
    assert_eq!(evaluate(owned("x"), &rust), Some(32));
    assert_eq!(evaluate(owned("y"), &rust), Some(13));
}

#[test]
fn nested_records_need_their_own_producer_contract() {
    let off = PureExpressions {
        nested_records: false,
        ..rust()
    };
    let no_locals = PureExpressions {
        record_locals: false,
        ..rust()
    };
    let no_base = PureExpressions {
        record_update_base: false,
        ..rust()
    };
    for contract in [off, no_locals, no_base] {
        assert_eq!(evaluate(mixed("x", false), &contract), None);
        assert_eq!(evaluate(mixed("y", true), &contract), None);
        assert_eq!(evaluate(owned("x"), &contract), None);
    }
}

#[test]
fn a_nested_record_without_an_update_needs_no_base_contract() {
    // `let a = S { x: 1, y: N { v: 2 } }; let c = a.y; c.v`
    let mut body = Body::default();
    let x = body.literal("a.x", 1);
    let y = body.inner("a.y", 2);
    let a_init = body.construction("a.init", ("pair", &["x", "y"]), &[&x, &y]);
    let a = body.local("a", "pair", &a_init);
    let read = body.read("c.a", "a", "pair");
    let c_init = body.field("c.init", ("y", 1, "inner"), &read);
    let c = body.local("c", "inner", &c_init);
    let read = body.read("tail.c", "c", "inner");
    let tail = body.field("tail", ("v", 0, NUMBER), &read);
    let doc = body.document(&[&a, &c, &tail], [NUMBER, "inner"]);
    let no_base = PureExpressions {
        record_update_base: false,
        ..rust()
    };
    assert_eq!(evaluate(doc.clone(), &rust()), Some(2));
    assert_eq!(evaluate(doc.clone(), &no_base), Some(2));
    let off = PureExpressions {
        nested_records: false,
        ..rust()
    };
    assert_eq!(evaluate(doc, &off), None);
}

#[test]
fn a_nested_type_with_code_or_without_a_disjoint_product_owner_is_unknown() {
    for (path, bad) in [
        ("destructor", json!(true)),
        (
            "extensions",
            json!({"rust:compiler-identity":{"def_kind":"Union"}}),
        ),
        ("extensions", json!({})),
        ("kind", json!("function")),
    ] {
        for doc in [mixed("x", false), mixed("y", true), owned("x")] {
            let mut doc = doc;
            named(&mut doc, "definitions", "inner-decl")[path] = bad.clone();
            assert_eq!(evaluate(doc, &rust()), None, "{path}");
        }
    }
    for (key, bad) in [
        ("modifiers", json!(["rust:needs-drop"])),
        ("modifiers", json!(["rust:copy"])),
        ("definition", json!("missing")),
        ("fields", json!([{"name":"v","type":"inner"}])),
        (
            "fields",
            json!([{"name":"v","type":NUMBER},{"name":"w","type":NUMBER}]),
        ),
        ("fields", json!([{"name":"","type":NUMBER}])),
        (
            "fields",
            json!([{"name":"v","type":NUMBER,"embedded":true}]),
        ),
    ] {
        for doc in [mixed("x", false), mixed("y", true), owned("x")] {
            let mut doc = doc;
            named(&mut doc, "types", "inner")[key] = bad.clone();
            assert_eq!(evaluate(doc, &rust()), None, "{key} {bad}");
        }
    }
    // The outer record's declared field type must be the nested construction's type.
    let mut doc = mixed("x", false);
    named(&mut doc, "types", "pair")["fields"][1]["type"] = json!(NUMBER);
    assert_eq!(evaluate(doc, &rust()), None);
}

#[test]
fn every_nested_construction_must_be_plain_complete_and_typed() {
    for (id, key, bad) in [
        ("a.y", "synthetic", json!(true)),
        ("a.y", "adjustments", json!([{"kind":"deref"}])),
        ("a.y", "modifiers", json!(["rust:needs-drop"])),
        ("a.y", "members", json!([])),
        ("a.y", "members", json!(["w"])),
        ("a.y", "members", Value::Null),
        ("a.y", "type", json!("pair")),
        ("a.y.v", "value", json!({"kind":"bool","value":"true"})),
        ("a.y.v", "type", json!("inner")),
        ("b.named", "synthetic", json!(true)),
        ("b.named", "members", json!(["w"])),
        ("b.named", "type", json!("pair")),
    ] {
        let mut doc = mixed("y", true);
        node_mut(&mut doc, id)[key] = bad.clone();
        assert_eq!(evaluate(doc, &rust()), None, "{id} {key}");
    }
    // Two initializers of the one nested field leave its value ambiguous.
    let mut doc = mixed("y", true);
    function(&mut doc)["nodes"]
        .as_array_mut()
        .unwrap()
        .push(node("a.y.w", "literal", &[], NUMBER));
    let nested = node_mut(&mut doc, "a.y");
    nested["children"] = json!(["a.y.v", "a.y.w"]);
    nested["members"] = json!(["v", "v"]);
    assert_eq!(evaluate(doc, &rust()), None);
    // The producer decodes an integer literal modulo its width; the base keeps that value.
    let mut doc = mixed("x", true);
    node_mut(&mut doc, "a.y.v")["value"] = json!({"kind":"integer","value":"256"});
    assert_eq!(evaluate(doc, &rust()), Some(0));
}

#[test]
fn a_whole_record_read_as_a_field_initializer_stays_unknown() {
    // `let n = N { v: 2 }; let a = S { x: 1, y: n };` keeps no copy of `n`.
    let mut body = Body::default();
    let n_init = body.inner("n.init", 2);
    let n = body.local("n", "inner", &n_init);
    let x = body.literal("a.x", 1);
    let y = body.read("a.y", "n", "inner");
    let a_init = body.construction("a.init", ("pair", &["x", "y"]), &[&x, &y]);
    let a = body.local("a", "pair", &a_init);
    let read = body.read("tail.a", "a", "pair");
    let tail = body.field("tail", ("x", 0, NUMBER), &read);
    let doc = body.document(&[&n, &a, &tail], [NUMBER, "inner"]);
    assert_eq!(evaluate(doc, &rust()), None);
}

#[test]
fn a_rebound_field_needs_an_immutable_unadjusted_local_and_a_consistent_selection() {
    for (path, bad) in [
        ("mutable", json!(true)),
        ("kind", json!("parameter")),
        ("type", json!(NUMBER)),
    ] {
        for local in ["b", "c"] {
            let mut doc = mixed("x", true);
            symbol(&mut doc, local)[path] = bad.clone();
            assert_eq!(evaluate(doc, &rust()), None, "{local} {path}");
        }
    }
    for (id, key, bad) in [
        ("c.init", "member", json!("x")),
        ("c.init", "member_index", json!(0)),
        ("c.init", "member_index", json!(2)),
        ("c.init", "type", json!(NUMBER)),
        ("c.init", "adjustments", json!([{"kind":"deref"}])),
        ("c.init", "synthetic", json!(true)),
        ("c.b", "adjustments", json!([{"kind":"deref"}])),
        ("c.b", "type", json!("inner")),
        ("c.b", "kind", json!("call")),
        ("c", "modifiers", json!(["rust:ref"])),
        ("c.binding", "binding_mode", json!("shared")),
        ("c.binding", "modifiers", json!(["rust:mut"])),
    ] {
        let mut doc = mixed("x", true);
        node_mut(&mut doc, id)[key] = bad.clone();
        assert_eq!(evaluate(doc, &rust()), None, "{id} {key}");
    }
}

#[test]
fn a_second_write_or_a_place_keeps_a_rebound_field_unknown() {
    for local in ["a", "b", "c"] {
        let mut doc = mixed("x", true);
        function(&mut doc)["accesses"]
            .as_array_mut()
            .unwrap()
            .push(json!({"node":"tail","symbol":local,"mode":"write"}));
        assert_eq!(evaluate(doc, &rust()), None, "{local}");
    }
    let mut doc = mixed("x", true);
    function(&mut doc)["places"] = json!([{"id":"p","node":"c.b","root":{"symbol":"b"},
        "path":[],"access":"read","mode":"value","type":"pair"}]);
    assert_eq!(evaluate(doc, &rust()), None);
}

#[test]
fn a_primitive_field_binding_keeps_the_scalar_path() {
    // `let c = b.x;` of a `u8` field is an ordinary scalar binding, also without nesting.
    let mut doc = mixed("y", true);
    let init = node_mut(&mut doc, "c.init");
    init["member"] = json!("x");
    init["member_index"] = json!(0);
    init["type"] = json!(NUMBER);
    for id in ["c", "c.binding", "tail.c"] {
        node_mut(&mut doc, id)["type"] = json!(NUMBER);
    }
    symbol(&mut doc, "c")["type"] = json!(NUMBER);
    let f = function(&mut doc);
    f["nodes"][0]["children"][3] = json!("tail.c");
    let nodes = f["nodes"].as_array_mut().unwrap();
    nodes.retain(|n| n["id"] != "tail");
    assert_eq!(evaluate(doc.clone(), &rust()), Some(1));
    // Without nesting, `a` has no stored record at all.
    let off = PureExpressions {
        nested_records: false,
        ..rust()
    };
    assert_eq!(evaluate(doc, &off), None);
}

/// `let a = R1 { f: R2 { f: … Rn { v: 5 } } }; let c = a.f; c.f.…` would need a chain of
/// projections; read the innermost through re-bound fields instead.
fn chain(levels: usize) -> Value {
    let mut body = Body::default();
    let ty = |level: usize| format!("level{level}");
    let mut inner = body.literal("v", 5);
    for level in (1..=levels).rev() {
        let member = if level == levels { "v" } else { "f" };
        inner = body.construction(&format!("r{level}"), (&ty(level), &[member]), &[&inner]);
    }
    let mut statements = vec![body.local("l1", &ty(1), &inner)];
    for level in 2..=levels {
        let read = body.read(
            &format!("l{level}.read"),
            &format!("l{}", level - 1),
            &ty(level - 1),
        );
        let init = body.field(&format!("l{level}.init"), ("f", 0, &ty(level)), &read);
        statements.push(body.local(&format!("l{level}"), &ty(level), &init));
    }
    let read = body.read("tail.read", &format!("l{levels}"), &ty(levels));
    let tail = body.field("tail", ("v", 0, NUMBER), &read);
    statements.push(tail);
    let statements: Vec<&str> = statements.iter().map(String::as_str).collect();
    let mut doc = body.document(&statements, [NUMBER, NUMBER]);
    let unit = &mut doc["unit"];
    let identity = json!({"rust:compiler-identity":{"def_kind":"Struct"}});
    for level in 1..=levels {
        let (member, field) = if level == levels {
            ("v", NUMBER.to_owned())
        } else {
            ("f", ty(level + 1))
        };
        unit["types"].as_array_mut().unwrap().push(json!({
            "id":ty(level),"spelling":ty(level),"kind":"record","definition":format!("{}-decl", ty(level)),
            "fields":[{"name":member,"type":field}]
        }));
        unit["definitions"].as_array_mut().unwrap().push(json!({
            "id":format!("{}-decl", ty(level)),"name":ty(level),"kind":"type","scope":"unit",
            "stable_identity":format!("example::{}", ty(level)),"extensions":identity
        }));
    }
    doc
}

#[test]
fn nesting_is_bounded_in_levels() {
    assert_eq!(evaluate(chain(1), &rust()), Some(5));
    assert_eq!(evaluate(chain(4), &rust()), Some(5));
    assert_eq!(evaluate(chain(5), &rust()), None);
}

/// `S { x: u8, y: N }` with `N` holding `width` fields; only `x` is read.
fn wide(width: usize) -> Value {
    let mut body = Body::default();
    let names: Vec<String> = (0..width).map(|i| format!("v{i}")).collect();
    let values: Vec<String> = (0..width)
        .map(|i| body.literal(&format!("a.y.{i}"), 1))
        .collect();
    let operands: Vec<&str> = values.iter().map(String::as_str).collect();
    let members: Vec<&str> = names.iter().map(String::as_str).collect();
    let y = body.construction("a.y", ("inner", &members), &operands);
    let x = body.literal("a.x", 4);
    let a_init = body.construction("a.init", ("pair", &["x", "y"]), &[&x, &y]);
    let a = body.local("a", "pair", &a_init);
    let read = body.read("tail.a", "a", "pair");
    let tail = body.field("tail", ("x", 0, NUMBER), &read);
    let mut doc = body.document(&[&a, &tail], [NUMBER, "inner"]);
    let fields: Vec<Value> = names
        .iter()
        .map(|name| json!({"name":name,"type":NUMBER}))
        .collect();
    named(&mut doc, "types", "inner")["fields"] = json!(fields);
    doc
}

#[test]
fn fields_at_every_level_share_one_width_budget() {
    // `x`, `y` and the fields of `y`: 2 + 30 = 32 fit, 2 + 31 do not.
    assert_eq!(evaluate(wide(30), &rust()), Some(4));
    assert_eq!(evaluate(wide(31), &rust()), None);
}

/// `let S { x: k, y: m } = S { x: 1, y: N { v: 2 } }; k`, or `S { x: k, .. }` with `rest`.
fn split(rest: bool) -> Value {
    let mut body = Body::default();
    let x = body.literal("s.x", 1);
    let y = body.inner("s.y", 2);
    let init = body.construction("s.init", ("pair", &["x", "y"]), &[&x, &y]);
    let mut parts = vec![("k", NUMBER)];
    if !rest {
        parts.push(("m", "inner"));
    }
    let mut children = Vec::new();
    for (name, ty) in parts {
        let id = format!("{name}.binding");
        let mut part = node(&id, "pattern_binding", &[], ty);
        part["binding_mode"] = json!("value");
        body.nodes.push(part);
        body.locals.push((name.to_owned(), ty.to_owned()));
        children.push(id);
    }
    let children: Vec<&str> = children.iter().map(String::as_str).collect();
    body.nodes
        .push(node("s.pattern", "pattern_constructor", &children, "pair"));
    body.nodes.push(node(
        "s",
        "local_declaration",
        &["s.pattern", &init],
        "pair",
    ));
    let tail = body.read("tail", "k", NUMBER);
    let mut doc = body.document(&["s", &tail], [NUMBER, "inner"]);
    let members = if rest {
        json!(["x"])
    } else {
        json!(["x", "y"])
    };
    let f = function(&mut doc);
    f["refs"].as_array_mut().unwrap().push(json!({
        "node":"s.pattern","status":"resolved","target":{"kind":"definition","id":"pair-decl"}
    }));
    f["extensions"] = json!({"rust:node-observations":{"s.pattern":{
        "pattern_fields":{"members":members,"rest":rest}
    }}});
    doc
}

#[test]
fn a_pattern_that_binds_a_nested_record_stays_unknown() {
    assert_eq!(evaluate(split(false), &rust()), None);
    // The rest pattern binds only `x`, after the whole initializer is evaluated.
    assert_eq!(evaluate(split(true), &rust()), Some(1));
    let off = PureExpressions {
        nested_records: false,
        ..rust()
    };
    assert_eq!(evaluate(split(true), &off), None);
    let mut doc = split(true);
    named(&mut doc, "definitions", "inner-decl")["destructor"] = json!(true);
    assert_eq!(evaluate(doc, &rust()), None);
}
