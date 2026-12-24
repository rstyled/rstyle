//! Pure calls must resolve to specific operations, not just a matching name.
use super::{Evaluator, Kind, Node, NodeKind, Scalar};
use crate::cpg::model::{DefinitionKind, Dispatch, Id, RefStatus, Scope, TargetKind};

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn call(&self, node: &Node, depth: usize) -> Option<Scalar> {
        self.layout_query(node)
            .or_else(|| self.byte_length(node))
            .or_else(|| self.metadata_length(node, depth))
            .or_else(|| self.float_bits(node, depth))
    }

    fn float_bits(&self, node: &Node, depth: usize) -> Option<Scalar> {
        let (operation, receiver) = self.unary_method(node)?;
        if !self.profile.float_bits.contains(operation) {
            return None;
        }
        let Kind::Int(integer) = self.kind(node)? else {
            return None;
        };
        let Kind::Real(width) = self.kind(receiver)? else {
            return None;
        };
        if integer.signed || u32::from(integer.bits) != width {
            return None;
        }
        let number = self.value(receiver, depth)?.into_real()?;
        representation(number, width).map(Scalar::Int)
    }

    pub(super) fn unary_method(&self, node: &Node) -> Option<(&'a str, &'a Node)> {
        let [receiver] = node.children.as_slice() else {
            return None;
        };
        let receiver = self.facts.body.node(receiver).ok()?;
        let operation = self.library_method(node, std::slice::from_ref(&receiver.ty))?;
        Some((operation, receiver))
    }

    /// The standard library's operation behind a method call. Require the instantiated
    /// signature: a generic declaration alone does not identify the element type seen by
    /// this call.
    pub(super) fn library_method(&self, node: &Node, parameters: &[Option<Id>]) -> Option<&'a str> {
        let reference = self.facts.reference(node)?;
        let signature = reference.signature.as_ref()?;
        let (kind, definition) = self.facts.resolved(node)?;
        if node.kind != NodeKind::Call
            || !node.modifiers.is_empty()
            || node.value.is_some()
            || reference.status != RefStatus::Resolved
            || reference.dispatch != Some(Dispatch::Method)
            || reference.selected.is_some()
            || reference.selected_arguments.is_some()
            || reference.closure.is_some()
            || reference.instance.is_some()
            || reference.via.is_some()
            || reference.calls_back.as_ref()?.value
            || reference.drives.is_some()
            || kind != TargetKind::Definition
            || definition.kind != DefinitionKind::Method
            || definition.scope != Scope::Library
            || !definition.standard
            || signature.parameters.as_slice() != parameters
            || signature.result != node.ty
        {
            return None;
        }
        definition.operation.as_deref()
    }
}

// A widened NaN may already have lost its original payload.
fn representation(number: f64, width: u32) -> Option<i128> {
    if number.is_nan() {
        return None;
    }
    match width {
        32 if super::reals::fits(number, width) => Some(i128::from((number as f32).to_bits())),
        64 => Some(i128::from(number.to_bits())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{expression, profile};
    use super::super::{Evaluator, ExactValue, result};
    use super::representation;
    use crate::cpg::bounds::scalars::test_support::with_facts;
    use crate::cpg::model::Document;
    use serde_json::{Value, json};

    #[test]
    fn only_lossless_representations_are_published() {
        assert_eq!(representation(f64::INFINITY, 32), Some(0x7f80_0000));
        assert_eq!(representation(f64::NEG_INFINITY, 32), Some(0xff80_0000));
        assert_eq!(representation(-0.0, 64), Some(1i128 << 63));
        assert_eq!(representation(f64::NAN, 32), None);
        assert_eq!(representation(f64::NAN, 64), None);
        assert_eq!(representation(16_777_217., 32), None);
        assert_eq!(representation(1., 16), None);
    }

    fn bits(width: u32, text: &str) -> Value {
        let mut doc = expression("add", 0, 0);
        let u = &mut doc["unit"];
        u["types"] = json!([
            {"id":"real","spelling":"real","kind":"float","key":"example:real","bits":width},
            {"id":"word","spelling":"word","kind":"integer","key":"example:number","bits":width,"signed":false}
        ]);
        u["definitions"] = json!([{"id":"view", "kind":"method","scope":"library",
            "name":"bits","stable_identity":"view","standard":true,"operation":"example:bits"}]);
        let f = &mut u["functions"][1];
        f["refs"] = json!([{"node":"read","status":"resolved","dispatch":"method",
            "calls_back":{"value":false,"reason":"primitive"},
            "target":{"kind":"definition","id":"view"},
            "signature":{"parameters":["real"],"result":"word"}}]);
        f["nodes"] = json!([
            {"id":"top.block","children":["read"],"kind":"block","original_kind":"block",
             "type":"word","provenance":{"origin":"source"}},
            {"id":"read","children":["x"],"kind":"call","original_kind":"method","type":"word",
             "provenance":{"origin":"source"}},
            {"id":"x","children":[],"kind":"literal","original_kind":"value","type":"real",
             "value":{"kind":"float","value":text},"provenance":{"origin":"source"}}
        ]);
        doc
    }

    fn check(doc: Value, want: Option<u64>) {
        let parsed: Document = serde_json::from_value(doc).unwrap();
        let mut roles = profile();
        roles.types.insert("example:real".into());
        roles.float_bits.insert("example:bits".into());
        with_facts(&parsed, "top", |facts| {
            let expected =
                want.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
            assert_eq!(result(facts, &roles), expected);
        });
    }

    #[test]
    fn bit_views_preserve_negative_zero_and_require_the_exact_primitive_width() {
        check(bits(32, "1.5"), Some(0x3fc0_0000));
        check(bits(64, "-0.0"), Some(1u64 << 63));
        for (path, bad) in [
            ("/types/1/signed", json!(true)),
            ("/types/1/bits", json!(64)),
            ("/types/1/kind", json!("float")),
            ("/definitions/0/standard", json!(false)),
            ("/definitions/0/operation", json!("example:other")),
            ("/functions/1/refs/0/calls_back/value", json!(true)),
            ("/functions/1/refs/0/signature/parameters/0", json!("word")),
        ] {
            let mut doc = bits(32, "1.5");
            *doc["unit"].pointer_mut(path).unwrap() = bad;
            check(doc, None);
        }
        let mut integer = bits(32, "1");
        integer["unit"]["types"][0]["kind"] = json!("integer");
        integer["unit"]["types"][0]["signed"] = json!(false);
        integer["unit"]["functions"][1]["nodes"][2]["value"]["kind"] = json!("integer");
        check(integer, None);
    }

    #[test]
    fn a_receiver_is_required_even_when_the_definition_is_registered() {
        let mut doc = bits(32, "1");
        doc["unit"]["functions"][1]["nodes"][1]["children"] = json!([]);
        let parsed: Document = serde_json::from_value(doc).unwrap();
        let roles = profile();
        with_facts(&parsed, "top", |facts| {
            let eval = Evaluator {
                facts,
                profile: &roles,
                locals: Default::default(),
                parameters: Default::default(),
            };
            let call = facts.body.node("read").unwrap();
            assert!(eval.unary_method(call).is_none());
        });
    }
}
