//! Read the bytes of compiler-decoded literals through contracted library methods.
//! Only the direct, shared views described by the producer contract are transparent.

use super::super::constants::exact_bytes;
use super::{Evaluator, Integer, Kind, Node, NodeKind, Scalar, TypeKind};
use crate::cpg::model::{Literal, Type};
use crate::runtime_bounds::contracts::ByteReads;
use std::borrow::Cow;

enum Use {
    Index,
    Receiver,
}

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn byte_length(&self, node: &Node) -> Option<Scalar> {
        let roles = self.profile.byte_reads.as_ref()?;
        if !matches!(self.kind(node)?, Kind::Int(_)) {
            return None;
        }
        let (operation, receiver) = self.unary_method(node)?;
        let length = if operation == roles.text_length {
            self.text_literal(receiver, roles)?.len()
        } else if operation == roles.sequence_length {
            self.byte_view(receiver, Use::Receiver, roles)?.0.len()
        } else {
            return None;
        };
        Some(Scalar::Int(i128::try_from(length).ok()?))
    }

    pub(super) fn byte_index(&self, node: &Node, depth: usize) -> Option<Scalar> {
        let roles = self.profile.byte_reads.as_ref()?;
        let [base, index] = node.children.as_slice() else {
            return None;
        };
        if node.kind != NodeKind::IndexAccess
            || !node.modifiers.is_empty()
            || self.kind(node)? != Kind::Int(Integer::unsigned(8))
        {
            return None;
        }
        let base = self.facts.body.node(base).ok()?;
        let (bytes, element) = self.byte_view(base, Use::Index, roles)?;
        let index = self.facts.body.node(index).ok()?;
        if node.ty.as_deref()? != element || !matches!(self.kind(index)?, Kind::Int(_)) {
            return None;
        }
        let Scalar::Int(offset) = self.value(index, depth)? else {
            return None;
        };
        let byte = bytes.get(usize::try_from(offset).ok()?)?;
        Some(Scalar::Int(i128::from(*byte)))
    }

    fn byte_view(
        &self,
        base: &'a Node,
        usage: Use,
        roles: &ByteReads,
    ) -> Option<(Cow<'a, [u8]>, &'a str)> {
        let sequence = self.shared_target(base, usage)?;
        let element = sequence.element.as_deref()?;
        let ty = self.facts.type_of(element)?;
        if sequence.kind != TypeKind::Sequence
            || self.facts.integer(Some(ty))? != Integer::unsigned(8)
            || !self.profile.types.contains(ty.key.as_ref()?)
        {
            return None;
        }
        let bytes = match base.kind {
            NodeKind::Literal if sequence.fixed == Some(true) => {
                let bytes = self.binary_literal(base, roles)?;
                if u64::try_from(bytes.len()).ok()? != sequence.length? {
                    return None;
                }
                Cow::Owned(bytes)
            }
            NodeKind::Call if sequence.fixed != Some(true) && sequence.length.is_none() => {
                self.method_bytes(base, roles)?
            }
            _ => return None,
        };
        Some((bytes, element))
    }

    fn method_bytes(&self, call: &Node, roles: &ByteReads) -> Option<Cow<'a, [u8]>> {
        let (operation, receiver) = self.unary_method(call)?;
        if operation == roles.text_bytes {
            return Some(Cow::Borrowed(self.text_literal(receiver, roles)?));
        }
        if operation != roles.without_terminator && operation != roles.with_terminator {
            return None;
        }
        let target = self.shared_target(receiver, Use::Receiver)?;
        if target.key.as_deref()? != roles.terminated_type {
            return None;
        }

        let mut bytes = self.binary_literal(receiver, roles)?;
        let (&0, data) = bytes.split_last()? else {
            return None;
        };
        if data.contains(&0) {
            return None;
        }
        if operation == roles.without_terminator {
            bytes.pop()?;
        }
        Some(Cow::Owned(bytes))
    }

    fn text_literal(&self, node: &'a Node, roles: &ByteReads) -> Option<&'a [u8]> {
        let target = self.shared_target(node, Use::Receiver)?;
        if target.kind != TypeKind::String || target.key.as_deref()? != roles.text_type {
            return None;
        }
        Some(self.string_literal(node)?.value.as_deref()?.as_bytes())
    }

    fn binary_literal(&self, node: &Node, roles: &ByteReads) -> Option<Vec<u8>> {
        if self.string_literal(node)?.value.is_some() {
            return None;
        }
        exact_bytes(self.observation(node, &roles.byte_constants, |o| &o.binary_literal)?)
    }

    fn string_literal<'n>(&self, node: &'n Node) -> Option<&'n Literal> {
        let value = node.value.as_ref()?;
        (node.kind == NodeKind::Literal
            && node.children.is_empty()
            && self.facts.reference(node).is_none()
            && value.kind == "string"
            && value.items.is_none()
            && value.fields.is_none()
            && value.variant.is_none())
        .then_some(value)
    }

    pub(super) fn reborrowed_target(&self, node: &Node) -> Option<&'a Type> {
        self.shared_target(node, Use::Receiver)
    }

    /// A receiver reborrows the same referent. Indexing stops after the dereference.
    fn shared_target(&self, node: &Node, usage: Use) -> Option<&'a Type> {
        let reference = self.facts.ty(node)?;
        let target = reference.target.as_deref()?;
        let [first, rest @ ..] = node.adjustments.as_deref()? else {
            return None;
        };
        if node.synthetic
            || node.label.is_some()
            || node.definition.is_some()
            || !node.modifiers.is_empty()
            || reference.kind != TypeKind::Reference
            || reference.mode.as_deref()? != "shared"
            || first.kind != "auto_deref"
            || first.target.as_deref()? != target
            || first.mode.is_some()
        {
            return None;
        }
        match (usage, rest) {
            (Use::Index, []) => {}
            (Use::Receiver, [borrow])
                if borrow.kind == "auto_ref"
                    && borrow.mode.as_deref()? == "shared"
                    && borrow.target.as_ref()? == &reference.id => {}
            _ => return None,
        }
        self.facts.type_of(target)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{expression, profile};
    use super::super::{ExactValue, result};
    use crate::cpg::bounds::scalars::test_support::with_facts;
    use crate::cpg::model::Document;
    use serde_json::{Value, json};

    fn document() -> Value {
        let mut doc = expression("add", 0, 0);
        let unit = &mut doc["unit"];
        unit["types"] = json!([
            {"id":"byte","kind":"integer","spelling":"byte","key":"example:byte","bits":8,"signed":false},
            {"id":"count","kind":"integer","spelling":"count","key":"example:number","bits":32,"signed":true},
            {"id":"text","kind":"string","spelling":"text","key":"example:text"},
            {"id":"terminated","kind":"record","spelling":"buffer","key":"example:buffer"},
            {"id":"fixed","kind":"sequence","spelling":"pair","element":"byte","fixed":true,"length":2},
            {"id":"view","kind":"sequence","spelling":"view","element":"byte"}
        ]);
        for id in ["text", "terminated", "fixed", "view"] {
            unit["types"].as_array_mut().unwrap().push(json!({
                "id":format!("ref:{id}"), "kind":"reference","spelling":"borrow",
                "mode":"shared","target":id
            }));
        }
        let operations = ["size", "bytes", "count", "data", "storage"];
        unit["definitions"] = json!(operations.map(|op| json!({
            "id":op, "name":"method", "stable_identity":op, "kind":"method",
            "operation":format!("example:{op}"), "scope":"library", "standard":true
        })));
        doc
    }

    fn adjustments(target: &str, receiver: bool) -> Value {
        let deref = json!({"kind":"auto_deref","target":target});
        if receiver {
            json!([deref, {"kind":"auto_ref","mode":"shared","target":format!("ref:{target}")}])
        } else {
            json!([deref])
        }
    }

    fn method(node: &str, operation: &str, input: &str, output: &str) -> Value {
        json!({
            "node":node, "status":"resolved", "dispatch":"method",
            "target":{"kind":"definition","id":operation},
            "signature":{"parameters":[format!("ref:{input}")],"result":output},
            "calls_back":{"value":false,"reason":"example"}
        })
    }

    fn read(input: &str, view: Option<&str>, index: Option<i32>) -> Value {
        let mut doc = document();
        let output = if index.is_some() { "byte" } else { "count" };
        let payload = (input == "text").then_some("é");
        let mut nodes = vec![
            json!({"id":"top.block","kind":"block","type":output,"original_kind":"block",
                   "children":["read"],"provenance":{"origin":"source"}}),
            json!({"id":"source","kind":"literal","type":format!("ref:{input}"),
                   "children":[],"original_kind":"constant","provenance":{"origin":"source"},
                   "adjustments":adjustments(input, view.is_some() || index.is_none()),
                   "value":{"kind":"string","value":payload}}),
        ];
        let mut refs = vec![];
        let (base, target) = if let Some(op) = view {
            nodes.push(
                json!({"id":"view","kind":"call","type":"ref:view","children":["source"],
                "original_kind":"method","provenance":{"origin":"source"},
                "adjustments":adjustments("view", index.is_none())}),
            );
            refs.push(method("view", op, input, "ref:view"));
            ("view", "view")
        } else {
            ("source", input)
        };
        if let Some(offset) = index {
            nodes.extend([
                json!({"id":"index","kind":"literal","type":"count","children":[],"original_kind":"constant",
                    "value":{"kind":"integer","value":offset.to_string()},"provenance":{"origin":"source"}}),
                json!({"id":"read","kind":"index_access","type":output,"children":[base,"index"],
                    "original_kind":"index","provenance":{"origin":"source"}})
            ]);
        } else {
            let op = if target == "text" { "size" } else { "count" };
            refs.push(method("read", op, target, output));
            nodes.push(
                json!({"id":"read","kind":"call","type":output,"children":[base],
                "original_kind":"method","provenance":{"origin":"source"}}),
            );
        }
        let f = &mut doc["unit"]["functions"][1];
        f["refs"] = json!(refs);
        f["nodes"] = json!(nodes);
        if input != "text" {
            let bytes = if input == "fixed" { "09ff" } else { "09ff00" };
            f["extensions"] = json!({"example:exact":{"source":{"kind":"string","bytes":bytes}}});
        }
        doc
    }

    fn check(doc: Value, enabled: bool, expected: Option<i32>) {
        let parsed: Document = serde_json::from_value(doc).unwrap();
        let mut contract = profile();
        contract.types.insert("example:byte".into());
        contract.byte_reads = enabled.then(|| serde_json::from_value(json!({
            "byte_constants":"example:exact", "text_type":"example:text", "terminated_type":"example:buffer",
            "text_length":"example:size", "text_bytes":"example:bytes", "sequence_length":"example:count",
            "without_terminator":"example:data", "with_terminator":"example:storage"
        })).unwrap());
        with_facts(&parsed, "top", |facts| {
            let want =
                expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
            assert_eq!(result(facts, &contract), want);
        });
    }

    #[test]
    fn text_operations_use_the_decoded_utf8_bytes() {
        check(read("text", None, None), true, Some(2));
        check(read("text", Some("bytes"), Some(1)), true, Some(169));
        check(read("text", Some("bytes"), Some(2)), true, None);
        check(read("text", None, None), false, None);
        check(read("text", Some("data"), Some(0)), true, None);
    }

    #[test]
    fn view_operations_distinguish_bytes_from_the_terminating_zero() {
        check(read("terminated", Some("data"), None), true, Some(2));
        check(read("terminated", Some("data"), Some(1)), true, Some(255));
        check(read("terminated", Some("data"), Some(2)), true, None);
        check(read("terminated", Some("storage"), Some(2)), true, Some(0));
        check(read("terminated", Some("storage"), Some(3)), true, None);
        let mut empty = read("terminated", Some("data"), None);
        empty["unit"]["functions"][1]["extensions"]["example:exact"]["source"]["bytes"] =
            json!("00");
        check(empty, true, Some(0));
    }

    #[test]
    fn binary_literals_require_a_complete_payload_for_this_function() {
        check(read("fixed", None, Some(1)), true, Some(255));
        check(read("fixed", None, Some(1)), false, None);
        check(read("fixed", None, Some(-1)), true, None);
        check(read("fixed", None, Some(2)), true, None);
        let mut wrong_length = read("fixed", None, Some(0));
        wrong_length["unit"]["types"][4]["length"] = json!(3);
        check(wrong_length, true, None);
        let mut missing = read("fixed", None, Some(0));
        missing["unit"]["extensions"] = missing["unit"]["functions"][1]["extensions"].take();
        check(missing, true, None);
    }

    #[test]
    fn malformed_or_unterminated_bytes_do_not_authorize_a_view() {
        for payload in ["", "ff", "00ff00", "+100", "fff", "ß00", "gg00"] {
            let mut doc = read("terminated", Some("data"), None);
            doc["unit"]["functions"][1]["extensions"]["example:exact"]["source"]["bytes"] =
                json!(payload);
            check(doc, true, None);
        }
    }

    #[test]
    fn methods_need_a_standard_target_matching_signature_and_shared_borrow() {
        for (key, value) in [
            ("/definitions/0/scope", json!("workspace")),
            ("/definitions/0/standard", json!(false)),
            ("/definitions/0/operation", json!("example:other")),
            ("/functions/1/refs/0/status", json!("dependent")),
            ("/functions/1/refs/0/dispatch", json!("dynamic")),
            ("/functions/1/refs/0/calls_back/value", json!(true)),
            ("/functions/1/refs/0/signature/result", json!("byte")),
            (
                "/functions/1/refs/0/signature/parameters/0",
                json!("ref:view"),
            ),
            ("/functions/1/nodes/1/adjustments/0/target", json!("view")),
            (
                "/functions/1/nodes/1/adjustments/1/mode",
                json!("exclusive"),
            ),
        ] {
            let mut doc = read("text", None, None);
            *doc["unit"].pointer_mut(key).unwrap() = value;
            check(doc, true, None);
        }
    }

    #[test]
    fn an_index_needs_two_operands_and_the_exact_byte_element_type() {
        for (path, bad) in [
            ("/functions/1/nodes/3/children", json!(["source"])),
            ("/types/4/element", json!("count")),
            ("/types/4/fixed", json!(false)),
            ("/functions/1/nodes/1/value/value", json!("09ff")),
        ] {
            let mut doc = read("fixed", None, Some(1));
            *doc["unit"].pointer_mut(path).unwrap() = bad;
            check(doc, true, None);
        }
        let mut modified = read("fixed", None, Some(1));
        modified["unit"]["functions"][1]["nodes"][3]["modifiers"] = json!(["checked"]);
        check(modified, true, None);

        // A distinct element with the same width cannot stand in for the result type.
        let mut doc = read("fixed", None, Some(1));
        let types = doc["unit"]["types"].as_array_mut().unwrap();
        let mut other = types[0].clone();
        other["id"] = json!("octet");
        types.push(other);
        types[4]["element"] = json!("octet");
        check(doc, true, None);
    }

    #[test]
    fn a_text_view_must_identify_the_referent_operation_and_numeric_result() {
        check(read("text", Some("bytes"), Some(0)), true, Some(195));
        check(read("text", Some("count"), Some(0)), true, None);
        let mut wrong_type = read("text", None, None);
        wrong_type["unit"]["types"][2]["key"] = json!("example:other");
        check(wrong_type, true, None);
        let mut flag = read("text", None, None);
        flag["unit"]["types"][1] = json!({
            "id":"count","kind":"bool","spelling":"flag","key":"example:number"
        });
        check(flag, true, None);
    }
}
