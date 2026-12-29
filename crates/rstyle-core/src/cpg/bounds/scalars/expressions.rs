//! Evaluate closed primitive expressions for producers with typed block tails.
//! Only publish the root. A statically reducible operand can still be skipped
//! by short circuiting. Never infer that the skipped node executed.

mod addresses;
mod byte_states;
mod bytes;
mod constructors;
mod destructure;
mod intervals;
mod layout;
mod leaf;
mod locals;
mod magnitudes;
mod methods;
mod named;
mod observations;
pub(in crate::cpg::bounds) mod outcomes;
mod patterns;
mod projections;
mod reals;
pub(in crate::cpg::bounds) mod representations;
mod slice_metadata;
mod tag_cast;
mod tuples;
mod updates;
mod wide;

use super::operations::{compare, integers, narrow};
use super::{Facts, Node, NodeKind, Scalar, TypeKind};
use crate::cpg::bounds::ExactValue;
use crate::cpg::model::Type;
use crate::runtime_bounds::Integer;
use crate::runtime_bounds::contracts::PureExpressions;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bool,
    Char,
    Int(Integer),
    Real(u32),
}

#[derive(Clone)]
struct Evaluator<'b, 'f, 'a> {
    facts: &'b Facts<'f, 'a>,
    profile: &'b PureExpressions,
    locals: std::collections::BTreeMap<String, Scalar>,
    parameters: std::collections::BTreeMap<String, Scalar>,
}

pub(in crate::cpg::bounds) fn result(
    facts: &Facts<'_, '_>,
    profile: &PureExpressions,
) -> Option<(String, ExactValue)> {
    let root = facts.body.root().ok()?;
    let eval = Evaluator {
        facts,
        profile,
        locals: Default::default(),
        parameters: Default::default(),
    };
    let kind = eval.kind(root)?;
    if let Some(tag) = eval.tag_cast(root) {
        return Some((root.id.clone(), tag));
    }
    let value = eval
        .value(root, 32)
        .or_else(|| eval.updated_result(root, 32))
        .or_else(|| eval.transferred_result(root, 32))
        .or_else(|| eval.controlled_result(root, 32))?;
    let exact = match (kind, value) {
        (Kind::Bool, Scalar::Bool(b)) => ExactValue::Boolean(b),
        (Kind::Int(_), Scalar::Int(i)) => ExactValue::Integer(i.to_string()),
        _ => return None,
    };
    Some((root.id.clone(), exact))
}

impl Evaluator<'_, '_, '_> {
    fn kind(&self, node: &Node) -> Option<Kind> {
        let ty = self.facts.ty(node)?;
        if self.facts.adjusted_of(node)
            || (!matches!(
                node.kind,
                NodeKind::Identifier | NodeKind::PatternLiteral | NodeKind::Call
            ) && self.facts.reference(node).is_some())
            || node.synthetic
            || node.label.is_some()
            || node.definition.is_some()
        {
            return None;
        }
        self.primitive(ty)
    }

    fn primitive(&self, ty: &Type) -> Option<Kind> {
        if !self.profile.types.contains(ty.key.as_ref()?) {
            return None;
        }
        match ty.kind {
            TypeKind::Bool => Some(Kind::Bool),
            TypeKind::Char => Some(Kind::Char),
            TypeKind::Float => ty.bits.filter(|w| matches!(w, 32 | 64)).map(Kind::Real),
            TypeKind::Integer if ty.bits == Some(128) && ty.pointer_sized != Some(true) => {
                Some(Kind::Int(Integer {
                    bits: 128,
                    signed: ty.signed?,
                }))
            }
            TypeKind::Integer => self
                .facts
                .integer(Some(ty))
                .filter(|t| matches!(t.bits, 8 | 16 | 32 | 64))
                .map(Kind::Int),
            _ => None,
        }
    }

    fn value(&self, node: &Node, depth: usize) -> Option<Scalar> {
        let depth = depth.checked_sub(1)?;
        let kind = self.kind(node)?;
        let child = |id: &String| self.facts.body.node(id).ok();
        let value = match (node.kind, node.children.as_slice()) {
            (NodeKind::Literal, [])
                if self.profile.modular_literals && matches!(kind, Kind::Int(_)) =>
            {
                magnitudes::integer_literal(node, kind, false)?
            }
            (NodeKind::Literal, []) => literal(node, kind)?,
            (NodeKind::Block, [tail]) if child(tail)?.ty == node.ty => {
                self.value(child(tail)?, depth)?
            }
            (NodeKind::FieldAccess | NodeKind::IndexAccess, _) => self
                .projection(node, depth)
                .or_else(|| self.byte_index(node, depth))?,
            (NodeKind::Block, [_, _, ..]) => self.block(node, depth)?,
            (NodeKind::Identifier, []) => self.read(node).or_else(|| self.named(node, kind))?,
            (NodeKind::Match, _) => self.match_value(node, depth)?,
            (NodeKind::If, [condition, yes, no]) => {
                let parts = [child(condition)?, child(yes)?, child(no)?];
                self.tuple_condition(node, parts, depth)
                    .or_else(|| self.constructor_condition(node, parts, depth))?
            }
            (NodeKind::Call, [_, ..]) => self.call_value(node, depth)?,
            (NodeKind::Cast, [_]) => self.cast_value(node, kind, depth)?,
            (NodeKind::Operator, _) => self.operation(node, kind, depth)?,
            _ => return None,
        };
        fits(&value, kind).then_some(value)
    }

    fn cast_value(&self, node: &Node, kind: Kind, depth: usize) -> Option<Scalar> {
        let arg = self.facts.body.node(node.children.first()?).ok()?;
        match self.facts.ty(arg)?.kind {
            TypeKind::Sum => return self.tag_operand(node),
            TypeKind::Pointer => return self.address_cast(node, kind, depth),
            _ => {}
        }
        let from = self.kind(arg)?;
        match self.value(arg, depth) {
            Some(x) => convert(self.profile, x, from, kind),
            None => self.wide_float(arg, kind, depth),
        }
    }

    fn call_value(&self, node: &Node, depth: usize) -> Option<Scalar> {
        let intrinsic = match node.children.as_slice() {
            [_] => self.call(node, depth),
            [receiver, argument] => self
                .layout_query(node)
                .or_else(|| self.membership(node, receiver, argument)),
            _ => None,
        };
        intrinsic
            .or_else(|| self.read_value(node, depth))
            .or_else(|| self.leaf(node, depth))
    }

    fn operation(&self, node: &Node, kind: Kind, depth: usize) -> Option<Scalar> {
        let op = self.operator(node)?;
        let child = |id: &String| self.facts.body.node(id).ok();
        match node.children.as_slice() {
            [id] => {
                let arg = child(id)?;
                if self.kind(arg)? != kind {
                    return None;
                }
                // The magnitude of a signed minimum is only in range after negation.
                let input =
                    if op == "neg" && arg.kind == NodeKind::Literal && arg.children.is_empty() {
                        if self.profile.modular_literals && matches!(kind, Kind::Int(_)) {
                            return magnitudes::integer_literal(arg, kind, true);
                        }
                        literal(arg, kind)?
                    } else {
                        self.value(arg, depth)?
                    };
                unary(op, input, kind)
            }
            [a, b] => {
                let (left, right) = (child(a)?, child(b)?);
                let operands = (self.value(left, depth)?, self.value(right, depth)?);
                let kinds = (self.kind(left)?, self.kind(right)?);
                binary(op, operands, kinds, kind)
            }
            _ => None,
        }
    }

    fn operator<'a>(&self, node: &'a Node) -> Option<&'a str> {
        let op = node.operator.as_deref()?;
        self.profile.operators.contains(op).then_some(op)
    }
}

fn literal(node: &Node, kind: Kind) -> Option<Scalar> {
    decode(node.value.as_ref()?, kind)
}

fn decode(literal: &crate::cpg::model::Literal, kind: Kind) -> Option<Scalar> {
    let content = literal.scalar_text()?;
    match (kind, literal.kind.as_str()) {
        (Kind::Real(bits), "float") => reals::literal(content, bits),
        (Kind::Bool, "bool") => Some(Scalar::Bool(content.parse().ok()?)),
        (Kind::Char, "char") => Some(Scalar::Int(content.parse::<char>().ok()? as i128)),
        (Kind::Int(_), "integer") => Some(Scalar::Int(content.parse().ok()?)),
        _ => None,
    }
}

fn fits(value: &Scalar, kind: Kind) -> bool {
    match (value, kind) {
        (Scalar::Real(x), Kind::Real(bits)) => reals::fits(*x, bits),
        (Scalar::Int(n), Kind::Int(ty)) if ty.bits == 128 => ty.signed || *n >= 0,
        (Scalar::Int(n), Kind::Int(ty)) => narrow(*n, ty) == *n,
        (Scalar::Int(n), Kind::Char) => u32::try_from(*n).ok().and_then(char::from_u32).is_some(),
        (Scalar::Bool(_), Kind::Bool) => true,
        _ => false,
    }
}

fn convert(profile: &PureExpressions, value: Scalar, from: Kind, to: Kind) -> Option<Scalar> {
    if matches!(from, Kind::Real(_)) || matches!(to, Kind::Real(_)) {
        return reals::convert(profile, value, from, to);
    }
    let (role, n) = match (value, from, to) {
        (Scalar::Int(n), Kind::Int(_), Kind::Int(_)) => ("integer_to_integer", n),
        (Scalar::Bool(b), Kind::Bool, Kind::Int(_)) => ("bool_to_integer", i128::from(b)),
        (Scalar::Int(n), Kind::Char, Kind::Int(_)) => ("char_to_integer", n),
        (Scalar::Int(n), Kind::Int(ty), Kind::Char) if ty == Integer::unsigned(8) => {
            ("byte_to_char", n)
        }
        _ => return None,
    };
    if !profile.casts.contains(role) {
        return None;
    }
    Some(Scalar::Int(match to {
        Kind::Int(ty) if ty.bits < 128 => narrow(n, ty),
        _ => n,
    }))
}

fn unary(op: &str, input: Scalar, kind: Kind) -> Option<Scalar> {
    match (op, input, kind) {
        ("neg", Scalar::Real(n), Kind::Real(_)) => Some(Scalar::Real(-n)),
        ("not", Scalar::Bool(b), Kind::Bool) => Some(Scalar::Bool(!b)),
        ("not", Scalar::Int(n), Kind::Int(ty)) if ty.bits < 128 => {
            Some(Scalar::Int(narrow(!n, ty)))
        }
        ("neg", Scalar::Int(n), Kind::Int(ty)) if ty.signed => Some(Scalar::Int(n.checked_neg()?)),
        _ => None,
    }
}

fn binary(
    op: &str,
    operands: (Scalar, Scalar),
    kinds: (Kind, Kind),
    result: Kind,
) -> Option<Scalar> {
    let (left, right) = kinds;
    let shift = matches!(op, "shl" | "shr");
    if left != right && !shift {
        return None;
    }
    match operands {
        (Scalar::Real(a), Scalar::Real(b)) if left == right => {
            reals::binary(op, (a, b), left, result)
        }
        (Scalar::Bool(a), Scalar::Bool(b)) => Some(Scalar::Bool(match op {
            "bit_and" | "and" => a && b,
            "bit_or" | "or" => a || b,
            "bit_xor" => a ^ b,
            _ => return compare(a.cmp(&b), op),
        })),
        (Scalar::Int(a), Scalar::Int(b)) if result == Kind::Bool && !shift => {
            compare(a.cmp(&b), op)
        }
        (Scalar::Int(a), Scalar::Int(b)) if left == result => {
            let (Kind::Int(width), Kind::Int(_)) = kinds else {
                return None;
            };
            if shift {
                if !(0..i128::from(width.bits)).contains(&b) || width.bits == 128 {
                    return None;
                }
                let n = integers(op, (a, b), Some(width), true)?.into_integer()?;
                return Some(Scalar::Int(narrow(n, width)));
            }
            if op == "rem"
                && b == -1
                && a.checked_neg().is_none_or(|n| !fits(&Scalar::Int(n), left))
            {
                return None;
            }
            // Out-of-range results stay unknown even on a wrapping target.
            integers(op, (a, b), Some(width), false)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::with_facts;
    use super::*;
    use crate::cpg::model::Document;
    use serde_json::{Value, json};

    pub(super) fn profile() -> PureExpressions {
        toml::from_str(
            r#"
            producer = { name = "example", versions = ["1"] }
            types = ["example:number"]
            operators = ["add", "div", "rem", "shl", "shr", "neg", "not"]
            casts = ["integer_to_integer"]
        "#,
        )
        .unwrap()
    }

    pub(super) fn expression(op: &str, a: i32, b: i32) -> Value {
        let mut doc: Value =
            serde_json::from_str(include_str!("../../testdata/example.cpg.json")).unwrap();
        let ty = &mut doc["unit"]["types"][1];
        *ty = json!({"id":"type:u32","spelling":"number","kind":"integer","bits":8,
                     "signed":true,"key":"example:number"});
        let arg = |id: &str, n: i32| {
            json!({"id":id,"children":[],"kind":"literal","type":"type:u32",
            "value":{"kind":"integer","value":n.to_string()},"original_kind":"value","provenance":{"origin":"source"}})
        };
        let function = &mut doc["unit"]["functions"][1];
        function["refs"] = json!([]);
        function["nodes"] = json!([
            {"id":"top.block","children":["sum"],"kind":"block","original_kind":"block",
                "type":"type:u32","provenance":{"origin":"source"}},
            {"id":"sum","children":["x","y"],"kind":"operator","operator":op,
                "type":"type:u32","original_kind":"op","provenance":{"origin":"source"}},
            arg("x",a),arg("y",b)
        ]);
        doc
    }

    fn check(doc: Value, expected: Option<i32>) {
        let parsed: Document = serde_json::from_value(doc).unwrap();
        with_facts(&parsed, "top", |facts| {
            let value = result(facts, &profile());
            let want =
                expected.map(|v| ("top.block".to_owned(), ExactValue::Integer(v.to_string())));
            assert_eq!(value, want);
        });
    }

    #[test]
    fn closed_arithmetic_rejects_overflow_and_invalid_shift_counts() {
        check(expression("add", 100, 27), Some(127));
        check(expression("add", 100, 28), None);
        check(expression("div", -128, -1), None);
        check(expression("rem", -128, -1), None);
        check(expression("div", 1, 0), None);
        check(expression("shl", 64, 1), Some(-128));
        check(expression("shr", -10, 2), Some(-3));
        check(expression("shr", 10, 8), None);
        check(expression("shl", 1, -1), None);
    }

    #[test]
    fn unchecked_facts_cannot_authorize_a_result() {
        let base = expression("add", 2, 3);
        for (field, value) in [
            ("operator", json!("sub")),
            ("adjustments", json!([{"kind":"deref"}])),
            ("label", json!("jump")),
            ("synthetic", json!(true)),
            ("type", json!("type:bool")),
            ("children", json!(["x"])),
        ] {
            let mut doc = base.clone();
            doc["unit"]["functions"][1]["nodes"][1][field] = value;
            check(doc, None);
        }
    }

    #[test]
    fn only_a_single_typed_tail_can_supply_the_block_result() {
        let mut doc = expression("add", 1, 2);
        let nodes = &mut doc["unit"]["functions"][1]["nodes"];
        let mut other = nodes[2].clone();
        other["id"] = json!("other");
        nodes.as_array_mut().unwrap().push(other);
        nodes[0]["children"] = json!(["other", "sum"]);
        check(doc, None);
    }

    #[test]
    fn conversions_require_an_explicit_contract() {
        let signed = Kind::Int(Integer {
            bits: 8,
            signed: true,
        });
        let byte = Kind::Int(Integer::unsigned(8));
        assert_eq!(
            convert(&profile(), Scalar::Int(255), byte, signed),
            Some(Scalar::Int(-1))
        );
        assert_eq!(convert(&profile(), Scalar::Int(65), byte, Kind::Char), None);
        assert_eq!(
            convert(&profile(), Scalar::Bool(true), Kind::Bool, byte),
            None
        );
    }

    fn unary_expression(op: &str, magnitude: i32) -> Value {
        let mut doc = expression(op, magnitude, 0);
        let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
        nodes[1]["children"] = json!(["x"]);
        nodes.pop();
        doc
    }

    #[test]
    fn literal_negation_checks_the_result_width_after_applying_the_sign() {
        check(unary_expression("neg", 128), Some(-128));
        check(unary_expression("neg", 129), None);
        check(unary_expression("not", 0), Some(-1));
        check(unary_expression("not", -128), Some(127));

        let doc: Document = serde_json::from_value(unary_expression("neg", 129)).unwrap();
        let mut roles = profile();
        roles.modular_literals = true;
        with_facts(&doc, "top", |facts| {
            assert_eq!(
                result(facts, &roles),
                Some(("top.block".into(), ExactValue::Integer("127".into())))
            );
        });
    }

    #[test]
    fn operators_need_a_compatible_operand_type_and_the_declared_arity() {
        let mut doc = unary_expression("neg", 1);
        let u = &mut doc["unit"];
        u["types"].as_array_mut().unwrap().push(json!({
            "id":"wide","kind":"integer","key":"example:number","spelling":"wide","signed":true,"bits":16
        }));
        u["functions"][1]["nodes"][2]["type"] = json!("wide");
        check(doc, None);
        let mut empty = unary_expression("neg", 1);
        empty["unit"]["functions"][1]["nodes"][1]["children"] = json!([]);
        check(empty, None);
        let mut aggregate = expression("add", 1, 2);
        aggregate["unit"]["types"][1]["kind"] = json!("tuple");
        check(aggregate, None);
        let mut ambiguous = expression("add", 1, 2);
        ambiguous["unit"]["functions"][1]["nodes"][2]["value"]["items"] = json!([]);
        check(ambiguous, None);
    }

    #[test]
    fn a_character_cast_uses_one_unicode_scalar_and_keeps_wide_destinations() {
        let mut doc = unary_expression("neg", 0);
        let u = &mut doc["unit"];
        u["types"][1]["bits"] = json!(128);
        u["types"].as_array_mut().unwrap().push(json!({
            "id":"character","kind":"char","key":"example:character","spelling":"character"
        }));
        let nodes = &mut u["functions"][1]["nodes"];
        nodes[1]["kind"] = json!("cast");
        nodes[1].as_object_mut().unwrap().remove("operator");
        nodes[2]["type"] = json!("character");
        let mut roles = profile();
        roles.types.insert("example:character".into());
        roles.casts.insert("char_to_integer".into());
        for (text, want) in [("𝄞", Some("119070")), ("ab", None), ("", None)] {
            doc["unit"]["functions"][1]["nodes"][2]["value"] = json!({"kind":"char","value":text});
            let parsed: Document = serde_json::from_value(doc.clone()).unwrap();
            with_facts(&parsed, "top", |facts| {
                let expected = want.map(|n| ("top.block".into(), ExactValue::Integer(n.into())));
                assert_eq!(result(facts, &roles), expected);
            });
        }
        assert!(!fits(&Scalar::Int(0xd800), Kind::Char));
        assert_eq!(
            convert(&roles, Scalar::Bool(true), Kind::Bool, Kind::Char),
            None
        );
    }

    #[test]
    fn booleans_have_logical_and_comparison_semantics_without_numeric_coercion() {
        let bools = (Kind::Bool, Kind::Bool);
        let yes = Scalar::Bool(true);
        let no = Scalar::Bool(false);
        assert_eq!(unary("not", yes.clone(), Kind::Bool), Some(no.clone()));
        for (op, rhs, want) in [
            ("or", false, true),
            ("bit_or", false, true),
            ("bit_xor", true, false),
            ("bit_xor", false, true),
            ("eq", true, true),
            ("eq", false, false),
        ] {
            assert_eq!(
                binary(op, (yes.clone(), Scalar::Bool(rhs)), bools, Kind::Bool),
                Some(Scalar::Bool(want))
            );
        }
        let byte = Kind::Int(Integer::unsigned(8));
        assert_eq!(
            binary(
                "add",
                (Scalar::Int(1), yes.clone()),
                (byte, Kind::Bool),
                byte
            ),
            None
        );
        assert_eq!(
            binary("shl", (yes, Scalar::Int(1)), (Kind::Bool, byte), Kind::Bool),
            None
        );
        assert_eq!(
            binary(
                "add",
                (Scalar::Int(65), Scalar::Int(1)),
                (Kind::Char, Kind::Char),
                Kind::Char
            ),
            None
        );
        assert!(!fits(&no, byte));
    }

    #[test]
    fn a_real_root_stays_private_even_when_the_intermediate_is_exact() {
        let mut doc = unary_expression("neg", 1);
        doc["unit"]["types"][1] = json!({"id":"type:u32","key":"example:real","kind":"float","bits":32,"spelling":"real"});
        doc["unit"]["functions"][1]["nodes"][2]["value"] = json!({"kind":"float","value":"1.5"});
        let doc: Document = serde_json::from_value(doc).unwrap();
        let mut roles = profile();
        roles.types.insert("example:real".into());
        with_facts(&doc, "top", |facts| {
            let eval = Evaluator {
                facts,
                profile: &roles,
                locals: Default::default(),
                parameters: Default::default(),
            };
            assert_eq!(
                eval.value(facts.body.root().unwrap(), 32),
                Some(Scalar::Real(-1.5))
            );
            assert_eq!(result(facts, &roles), None);
        });
    }
}
