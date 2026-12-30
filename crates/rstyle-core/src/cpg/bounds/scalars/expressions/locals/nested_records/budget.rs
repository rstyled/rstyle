//! One shared budget per stored record, observed through the count it has left after a
//! call. Each record level takes its whole width when it is entered, before any of its
//! fields is evaluated, so any level entered before a refusal would lower that count.

use super::super::super::destructure::Allowance;
use super::super::super::{Evaluator, PureExpressions, Scalar};
use super::{Body, NUMBER, chain, evaluate, node_mut, rust};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Declares the product record type `id`, with an owner identity and no destructor.
fn declare(doc: &mut Value, id: &str, fields: &[(String, String)]) {
    let unit = &mut doc["unit"];
    let fields: Vec<Value> = (fields.iter())
        .map(|(name, ty)| json!({"name":name,"type":ty}))
        .collect();
    unit["types"].as_array_mut().unwrap().push(json!({
        "id":id,"spelling":id,"kind":"record","definition":format!("{id}-decl"),"fields":fields
    }));
    unit["definitions"].as_array_mut().unwrap().push(json!({
        "id":format!("{id}-decl"),"name":id,"kind":"type","scope":"unit",
        "stable_identity":format!("example::{id}"),
        "extensions":{"rust:compiler-identity":{"def_kind":"Struct"}}
    }));
}

/// `count` field names `{prefix}0…`, each followed by `pad` bytes.
fn names(prefix: &str, count: usize, pad: usize) -> Vec<String> {
    (0..count)
        .map(|i| format!("{prefix}{i}{}", "_".repeat(pad)))
        .collect()
}

impl Body {
    /// A construction of `ty` whose every field is the literal `value`.
    fn flat(&mut self, id: &str, (ty, members): (&str, &[String]), value: u8) -> String {
        let operands: Vec<String> = (0..members.len())
            .map(|i| self.literal(&format!("{id}.{i}"), value))
            .collect();
        let operands: Vec<&str> = operands.iter().map(String::as_str).collect();
        let members: Vec<&str> = members.iter().map(String::as_str).collect();
        self.construction(id, (ty, &members), &operands)
    }
}

/// `let q = P { k0: 4, …, r0: R0 { v0: 1, … }, … }; q.k0` (or a literal tail without a
/// `k0`): `prims` primitive fields, then a record field of each width; names padded by `pad`.
fn outer(prims: usize, widths: &[usize], pad: usize) -> Value {
    let mut body = Body::default();
    let primitive = names("k", prims, pad);
    let records = names("r", widths.len(), pad);
    let mut operands: Vec<String> = (primitive.iter())
        .map(|name| body.literal(&format!("q.{name}"), 4))
        .collect();
    let mut declared = Vec::new();
    for (i, width) in widths.iter().enumerate() {
        let fields = names("v", *width, pad);
        let ty = format!("rec{i}");
        operands.push(body.flat(&format!("q.r{i}"), (&ty, &fields), 1));
        declared.push((ty, fields));
    }
    let members: Vec<String> = primitive.iter().chain(&records).cloned().collect();
    let member_refs: Vec<&str> = members.iter().map(String::as_str).collect();
    let operand_refs: Vec<&str> = operands.iter().map(String::as_str).collect();
    let init = body.construction("q.init", ("outer", &member_refs), &operand_refs);
    let q = body.local("q", "outer", &init);
    let tail = match primitive.first() {
        Some(k0) => {
            let read = body.read("tail.q", "q", "outer");
            body.field("tail", (k0.as_str(), 0, NUMBER), &read)
        }
        None => body.literal("tail", 4),
    };
    let mut doc = body.document(&[&q, &tail], [NUMBER, NUMBER]);
    let mut fields: Vec<(String, String)> = (primitive.iter())
        .map(|name| (name.clone(), NUMBER.to_owned()))
        .collect();
    for (name, (ty, inner)) in records.iter().zip(&declared) {
        let inner: Vec<_> = (inner.iter())
            .map(|v| (v.clone(), NUMBER.to_owned()))
            .collect();
        declare(&mut doc, ty, &inner);
        fields.push((name.clone(), ty.clone()));
    }
    declare(&mut doc, "outer", &fields);
    doc
}

/// Builds the record construction `id` with a fresh allowance, after storing each
/// `(binding, construction)` as an ordinary local. Gives whether it was kept and the
/// fields its allowance has left.
fn held(doc: Value, id: &str, stored: &[(&str, &str)], profile: &PureExpressions) -> (bool, usize) {
    let parsed: Document = serde_json::from_value(doc).unwrap();
    let mut outcome = None;
    with_facts(&parsed, "top", |facts| {
        let mut eval = Evaluator {
            facts,
            profile,
            locals: Default::default(),
            parameters: Default::default(),
        };
        for (binding, init) in stored {
            let init = facts.body.node(init).unwrap();
            let value = eval.stored_record(init, 32).unwrap();
            eval.locals.insert((*binding).to_owned(), value);
        }
        let node = facts.body.node(id).unwrap();
        let mut allowance = Allowance::default();
        let kept = eval.held_record(node, (32, allowance.budget())).is_some();
        outcome = Some((kept, allowance.left()));
    });
    outcome.unwrap()
}

#[test]
fn a_parent_takes_its_whole_level_before_any_nested_child() {
    let rust = rust();
    // 32 fields of 32 fields each: the parent takes all 32, and its first child is refused
    // on entry, so no child field is evaluated and no child map is built.
    let doc = outer(0, &[32; 32], 0);
    assert_eq!(held(doc.clone(), "q.init", &[], &rust), (false, 0));
    assert_eq!(evaluate(doc, &rust), None);
    // 31 primitives and one record of one field, the record last: 32 + 1.
    let doc = outer(31, &[1], 0);
    assert_eq!(held(doc.clone(), "q.init", &[], &rust), (false, 0));
    assert_eq!(evaluate(doc, &rust), None);
}

#[test]
fn siblings_share_one_count_and_the_exact_boundary_is_kept() {
    let rust = rust();
    // 3 + 15 + 14 = 32.
    let doc = outer(1, &[15, 14], 0);
    assert_eq!(held(doc.clone(), "q.init", &[], &rust), (true, 0));
    assert_eq!(evaluate(doc, &rust), Some(4));
    // 3 + 15 leave 14 for a second sibling of 15, refused on entry.
    let doc = outer(1, &[15, 15], 0);
    assert_eq!(held(doc.clone(), "q.init", &[], &rust), (false, 14));
    assert_eq!(evaluate(doc, &rust), None);
    // The first sibling is refused on entry, and the second is never entered.
    let doc = outer(1, &[30, 1], 0);
    assert_eq!(held(doc.clone(), "q.init", &[], &rust), (false, 29));
    assert_eq!(evaluate(doc, &rust), None);
}

#[test]
fn member_lists_and_long_names_are_refused_on_entry() {
    let rust = rust();
    // A nested construction that lists 40 members and operands for a type of one field.
    let mut doc = outer(1, &[1], 0);
    let extra: Vec<Value> = (1..40)
        .map(|i| {
            let mut literal = super::node(&format!("q.r0.{i}"), "literal", &[], NUMBER);
            literal["value"] = json!({"kind":"integer","value":"1"});
            literal
        })
        .collect();
    super::function(&mut doc)["nodes"]
        .as_array_mut()
        .unwrap()
        .extend(extra);
    let nested = node_mut(&mut doc, "q.r0");
    nested["children"] = json!((0..40).map(|i| format!("q.r0.{i}")).collect::<Vec<_>>());
    nested["members"] = json!(names("v", 40, 0));
    assert_eq!(held(doc.clone(), "q.init", &[], &rust), (false, 30));
    assert_eq!(evaluate(doc, &rust), None);
    // Long names count as fields, not bytes: 4 KiB names keep the same boundary.
    let doc = outer(1, &[15, 14], 4096);
    assert_eq!(held(doc.clone(), "q.init", &[], &rust), (true, 0));
    assert_eq!(evaluate(doc, &rust), Some(4));
    let doc = outer(1, &[15, 15], 4096);
    assert_eq!(held(doc.clone(), "q.init", &[], &rust), (false, 14));
    assert_eq!(evaluate(doc, &rust), None);
}

#[test]
fn a_fifth_level_is_refused_before_its_field() {
    let rust = rust();
    // Four levels of one field each take 4; the fifth is refused on entry.
    assert_eq!(held(chain(4), "r1", &[], &rust), (true, 28));
    assert_eq!(held(chain(5), "r1", &[], &rust), (false, 28));
}

/// `S { k: u8, x: X, y: Y }` with `X { v0 }` and `Y` of `wy` fields, all `u8`, and
/// `a = S { k: 1, x: X { v0: 2 }, y: Y { 1, … } }`. Gives the body after `a`.
fn based(wy: usize) -> (Body, String) {
    let mut body = Body::default();
    let k = body.literal("a.k", 1);
    let x = body.flat("a.x", ("ux", &names("v", 1, 0)), 2);
    let y = body.flat("a.y", ("uy", &names("v", wy, 0)), 1);
    let a_init = body.construction("a.init", ("us", &["k", "x", "y"]), &[&k, &x, &y]);
    let a = body.local("a", "us", &a_init);
    (body, a)
}

/// `S { x: X { v0: 3 }, ..a }` at `id`.
fn update(body: &mut Body, id: &str) -> String {
    let operand = body.flat(&format!("{id}.x"), ("ux", &names("v", 1, 0)), 3);
    let base = body.read(&format!("{id}.base"), "a", "us");
    body.construction(id, ("us", &["x"]), &[&operand, &base])
}

/// Declares `X`, `Y`, `S` and `P { s: S, j: u8 }` for `based(wy)`.
fn update_types(doc: &mut Value, wy: usize) {
    let fields = |names: Vec<String>| -> Vec<(String, String)> {
        let rows = names.into_iter().map(|n| (n, NUMBER.to_owned()));
        rows.collect()
    };
    declare(doc, "ux", &fields(names("v", 1, 0)));
    declare(doc, "uy", &fields(names("v", wy, 0)));
    let owned = |rows: &[(&str, &str)]| -> Vec<(String, String)> {
        let rows = rows.iter().map(|(n, t)| ((*n).to_owned(), (*t).to_owned()));
        rows.collect()
    };
    declare(
        doc,
        "us",
        &owned(&[("k", NUMBER), ("x", "ux"), ("y", "uy")]),
    );
    declare(doc, "up", &owned(&[("s", "us"), ("j", NUMBER)]));
}

/// `let a = …; let q = P { s: S { x: X { v0: 3 }, ..a }, j: 4 }; q.j`
fn nested_update(wy: usize) -> Value {
    let (mut body, a) = based(wy);
    let s = update(&mut body, "q.s");
    let j = body.literal("q.j", 4);
    let init = body.construction("q.init", ("up", &["s", "j"]), &[&s, &j]);
    let q = body.local("q", "up", &init);
    let read = body.read("tail.q", "q", "up");
    let tail = body.field("tail", ("j", 1, NUMBER), &read);
    let mut doc = body.document(&[&a, &q, &tail], [NUMBER, NUMBER]);
    update_types(&mut doc, wy);
    doc
}

#[test]
fn an_update_charges_its_base_fields_before_its_operands() {
    let rust = rust();
    let a = [("a.binding", "a.init")];
    // `P` (2) + `S` (3) + `X` (1) + `Y` (26) = 32.
    assert_eq!(held(nested_update(26), "q.init", &a, &rust), (true, 0));
    assert_eq!(evaluate(nested_update(26), &rust), Some(4));
    // `Y` of 27 fits, and the written `X { v0: 3 }` is refused on entry.
    assert_eq!(held(nested_update(27), "q.init", &a, &rust), (false, 0));
    assert_eq!(evaluate(nested_update(27), &rust), None);
    // `Y` of 28 is refused as it is kept, before the operand is entered (that would leave 26).
    assert_eq!(held(nested_update(28), "q.init", &a, &rust), (false, 27));
    assert_eq!(evaluate(nested_update(28), &rust), None);
}

/// `let a = …; let b = S { x: X { v0: 3 }, ..a }; let c = b.<field>; c.v0`
fn rebound(wy: usize, field: &str) -> Value {
    let (mut body, a) = based(wy);
    let init = update(&mut body, "b.init");
    let b = body.local("b", "us", &init);
    let read = body.read("c.b", "b", "us");
    let (index, ty) = if field == "x" { (1, "ux") } else { (2, "uy") };
    let init = body.field("c.init", (field, index, ty), &read);
    let c = body.local("c", ty, &init);
    let read = body.read("tail.c", "c", ty);
    let tail = body.field("tail", ("v0", 0, NUMBER), &read);
    let mut doc = body.document(&[&a, &b, &c, &tail], [NUMBER, NUMBER]);
    update_types(&mut doc, wy);
    doc
}

#[test]
fn a_root_update_at_the_boundary_is_kept() {
    let rust = rust();
    // `S` (3) + `X` (1) + `Y` (28) = 32, the same shape as its base `a`.
    let a = [("a.binding", "a.init")];
    assert_eq!(held(rebound(28, "x"), "b.init", &a, &rust), (true, 0));
    assert_eq!(evaluate(rebound(28, "x"), &rust), Some(3));
    assert_eq!(evaluate(rebound(28, "y"), &rust), Some(1));
    // The projected update `S { x: X { v0: 3 }, ..a }.k` takes `k` from `a`.
    let (mut body, a) = based(28);
    let base = update(&mut body, "p.s");
    let tail = body.field("tail", ("k", 0, NUMBER), &base);
    let mut doc = body.document(&[&a, &tail], [NUMBER, NUMBER]);
    update_types(&mut doc, 28);
    assert_eq!(evaluate(doc, &rust), Some(1));
}

/// A record of `count` fields `v0…`, each 1.
fn fields(count: usize) -> Scalar {
    let rows = names("v", count, 0)
        .into_iter()
        .map(|n| (n, Scalar::Int(1)));
    Scalar::Record(rows.collect::<BTreeMap<_, _>>().into())
}

/// `levels` records, each the only field `f` of the one above it, around `{ v0: 1 }`.
fn levels(count: usize) -> Scalar {
    (1..count).fold(fields(1), |inner, _| {
        Scalar::Record(BTreeMap::from([("f".to_owned(), inner)]).into())
    })
}

#[test]
fn a_rebound_record_gets_its_own_allowance() {
    let doc: Document = serde_json::from_value(rebound(1, "y")).unwrap();
    let profile = rust();
    with_facts(&doc, "top", |facts| {
        let mut eval = Evaluator {
            facts,
            profile: &profile,
            locals: Default::default(),
            parameters: Default::default(),
        };
        let init = facts.body.node("c.init").unwrap();
        // A local `b` set by hand, so that its field `y` can exceed what a stored record holds.
        for (y, kept) in [
            (fields(32), true),
            (fields(33), false),
            (levels(4), true),
            (levels(5), false),
        ] {
            let b = [("k", Scalar::Int(1)), ("x", fields(1)), ("y", y)];
            let b = b.into_iter().map(|(n, v)| (n.to_owned(), v));
            let b = Scalar::Record(b.collect::<BTreeMap<_, _>>().into());
            eval.locals.insert("b.binding".to_owned(), b);
            assert_eq!(eval.selected_record(init).is_some(), kept);
        }
    });
}

#[test]
fn a_direct_projection_with_a_nested_sibling_stays_unknown() {
    let rust = rust();
    // `S { k: 1, x: X { v0: 2 }, y: Y { v0: 1 } }.k` evaluates no nested sibling.
    let mut body = Body::default();
    let k = body.literal("p.k", 1);
    let x = body.flat("p.x", ("ux", &names("v", 1, 0)), 2);
    let y = body.flat("p.y", ("uy", &names("v", 1, 0)), 1);
    let base = body.construction("p", ("us", &["k", "x", "y"]), &[&k, &x, &y]);
    let tail = body.field("tail", ("k", 0, NUMBER), &base);
    let mut doc = body.document(&[&tail], [NUMBER, NUMBER]);
    update_types(&mut doc, 1);
    assert_eq!(evaluate(doc, &rust), None);
    // The same construction stored in `a` and read as `a.k` is known.
    let (mut body, a) = based(1);
    let read = body.read("tail.a", "a", "us");
    let tail = body.field("tail", ("k", 0, NUMBER), &read);
    let mut doc = body.document(&[&a, &tail], [NUMBER, NUMBER]);
    update_types(&mut doc, 1);
    assert_eq!(evaluate(doc, &rust), Some(1));
}

#[test]
fn without_nested_records_flat_records_keep_their_width() {
    let off = PureExpressions {
        nested_records: false,
        ..rust()
    };
    assert_eq!(held(outer(32, &[], 0), "q.init", &[], &off), (true, 0));
    assert_eq!(evaluate(outer(32, &[], 0), &off), Some(4));
    // 33 fields are refused by the width check before any level is entered.
    assert_eq!(held(outer(33, &[], 0), "q.init", &[], &off), (false, 32));
    assert_eq!(evaluate(outer(33, &[], 0), &off), None);
    assert_eq!(evaluate(outer(1, &[15, 14], 0), &off), None);
}

#[test]
fn a_rebound_record_requires_one_base_and_a_stored_record() {
    let doc: Document = serde_json::from_value(rebound(1, "y")).unwrap();
    let profile = rust();
    with_facts(&doc, "top", |facts| {
        let mut eval = Evaluator {
            facts,
            profile: &profile,
            locals: Default::default(),
            parameters: Default::default(),
        };
        let init = facts.body.node("c.init").unwrap();
        let base = facts.body.node(&init.children[0]).unwrap();
        let record = |y| {
            let b = [("k", Scalar::Int(1)), ("x", fields(1)), ("y", y)];
            let b = b.into_iter().map(|(n, v)| (n.to_owned(), v));
            Scalar::Record(b.collect::<BTreeMap<_, _>>().into())
        };
        eval.locals
            .insert("b.binding".to_owned(), record(fields(1)));
        assert!(eval.selected_record(init).is_some());

        let mut malformed = init.clone();
        malformed.children.clear();
        assert!(eval.selected_record(&malformed).is_none());
        malformed.children.extend_from_slice(&init.children);
        malformed.children.extend_from_slice(&init.children);
        assert!(eval.selected_record(&malformed).is_none());

        eval.locals
            .insert("b.binding".to_owned(), record(Scalar::Int(1)));
        assert!(matches!(eval.local_field(init, base), Some(Scalar::Int(1))));
        assert!(eval.selected_record(init).is_none());
    });
}
