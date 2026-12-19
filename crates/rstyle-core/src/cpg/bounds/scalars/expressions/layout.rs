//! A target layout belongs to a particular call and its concrete type argument.
//! The operation contract determines which measurement the expression returns.

use super::{Evaluator, Node, NodeKind, Scalar, TypeKind};
use crate::cpg::model::{Definition, Dispatch, Ref, RefStatus, Scope, TargetKind};

impl Evaluator<'_, '_, '_> {
    pub(super) fn layout_query(&self, node: &Node) -> Option<Scalar> {
        let role = self.profile.layout.as_ref()?;
        let (callee, operands) = node.children.split_first()?;
        let call = self.facts.reference(node)?;
        let definition = self
            .facts
            .tables
            .resolved_function(call, Dispatch::Static)?;
        let [argument] = call.instance_arguments.as_deref()? else {
            return None;
        };
        let result = self.facts.ty(node)?;
        if node.kind != NodeKind::Call
            || !node.modifiers.is_empty()
            || node.value.is_some()
            || !direct(call)
            || call.calls_back.as_ref()?.value
            || result.kind != TypeKind::Integer
            || result.pointer_sized != Some(true)
            || result.signed != Some(false)
            || result.bits != Some(u32::from(self.facts.pointer_bits))
        {
            return None;
        }

        let callee = self.facts.body.node(callee).ok()?;
        self.check_query(callee, definition, node)?;
        let (size, alignment) = self.layout_measurements(node, &role.facts, argument)?;
        let operation = definition.operation.as_deref()?;
        let borrowed = role.borrowed_size.as_deref() == Some(operation);
        match (
            operation == role.size,
            operation == role.alignment,
            borrowed,
            operands,
        ) {
            (true, false, false, []) => Some(Scalar::Int(i128::from(size))),
            (false, true, false, []) => Some(Scalar::Int(i128::from(alignment))),
            (false, false, true, [_]) => {
                self.borrowed_product(node, callee, definition)?;
                Some(Scalar::Int(i128::from(size)))
            }
            _ => None,
        }
    }

    // A computed function operand could run arbitrary code before the query.
    fn check_query(&self, callee: &Node, definition: &Definition, call: &Node) -> Option<()> {
        let result = call.ty.as_deref()?;
        let arity = call.children.len().checked_sub(1)?;
        let reference = self.facts.reference(callee)?;
        let signature = definition.callable.as_ref()?;
        let ty = self.facts.ty(callee)?;
        if callee.kind != NodeKind::Identifier
            || !callee.children.is_empty()
            || !callee.modifiers.is_empty()
            || callee.synthetic
            || self.facts.adjusted_of(callee)
            || !direct(reference)
            || reference.dispatch.is_some()
            || reference.target.as_ref()?.id.as_ref()? != &definition.id
            || ty.kind != TypeKind::Function
            || ty.definition.as_ref()? != &definition.id
            || ty.result.as_deref()? != result
            || ty.parameters.as_ref()?.len() != arity
        {
            return None;
        }
        (definition.standard
            && definition.scope == Scope::Library
            && signature.generics == 1
            && signature.receiver.is_none()
            && signature.parameters.len() == arity
            && signature.result == result)
            .then_some(())
    }

    // The reference must reborrow the very same closed product. Even a known
    // target layout cannot justify skipping a computed argument or callback.
    fn borrowed_product(&self, call: &Node, callee: &Node, definition: &Definition) -> Option<()> {
        let reference = self.facts.reference(call)?;
        let argument = self.facts.body.child(call, 1).ok()?;
        let [base] = argument.children.as_slice() else {
            return None;
        };
        let base = self.facts.body.node(base).ok()?;
        let target = self.reborrowed_target(argument)?;
        let function = self.facts.ty(callee)?;
        if !function.modifiers.is_empty()
            || callee.label.is_some()
            || callee.definition.is_some()
            || callee.value.is_some()
            || reference.signature.is_some()
            || reference.arguments.is_some()
            || reference.drives.is_some()
            || reference.calls_back.as_ref()?.runs.is_some()
            || reference.instance_arguments.as_deref()? != std::slice::from_ref(&target.id)
            || argument.kind != NodeKind::Reference
            || argument.value.is_some()
            || self.facts.reference(argument).is_some()
            || argument.ty.as_ref()? != function.parameters.as_ref()?.first()?
            || base.ty.as_ref()? != &target.id
        {
            return None;
        }
        self.tuple_local(base)?;
        let formal = definition.callable.as_ref()?.parameters.first()?;
        let parameter = self.facts.type_of(formal)?;
        let generic = self.facts.type_of(parameter.target.as_deref()?)?;
        (parameter.kind == TypeKind::Reference
            && parameter.mode.as_deref()? == "shared"
            && generic.kind == TypeKind::Parameter
            && generic.index == Some(0))
        .then_some(())
    }

    fn layout_measurements(&self, node: &Node, key: &str, argument: &str) -> Option<(u64, u64)> {
        let ty = self.facts.type_of(argument)?;
        let row = self.observation(node, key, |o| &o.type_layout)?;
        let size = row.get("size")?.as_u64()?;
        let alignment = row.get("alignment")?.as_u64()?;
        if row.get("type")?.as_str()? != argument
            || matches!(
                ty.kind,
                TypeKind::Parameter | TypeKind::Opaque | TypeKind::Interface
            )
            || (ty.kind == TypeKind::Sequence && ty.fixed != Some(true))
            || !alignment.is_power_of_two()
            || !size.is_multiple_of(alignment)
        {
            return None;
        }
        Some((size, alignment))
    }
}

fn direct(reference: &Ref) -> bool {
    reference.status == RefStatus::Resolved
        && reference
            .target
            .as_ref()
            .is_some_and(|t| t.kind == TargetKind::Definition)
        && reference.selected.is_none()
        && reference.selected_arguments.is_none()
        && reference.via.is_none()
        && reference.closure.is_none()
        && reference.instance.is_none()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{expression, profile};
    use super::super::{ExactValue, result};
    use crate::cpg::bounds::scalars::test_support::with_facts;
    use crate::cpg::model::Document;
    use crate::runtime_bounds::contracts::LayoutQueries;
    use serde_json::{Value, json};

    fn tables(operation: &str) -> Value {
        let mut doc = expression("add", 0, 0);
        let unit = &mut doc["unit"];
        let types = unit["types"].as_array_mut().unwrap();
        types[1] = json!({"id":"word","spelling":"word","key":"example:number",
            "kind":"integer","bits":64,"signed":false,"pointer_sized":true});
        types.push(json!({"id":"packet","spelling":"Packet","kind":"record"}));
        types.push(json!({"id":"query","spelling":"query","kind":"function",
            "definition":"measure","parameters":[],"result":"word"}));
        unit["definitions"].as_array_mut().unwrap().push(json!({
            "id":"measure","kind":"function","name":"measure","stable_identity":"example.measure",
            "standard":true,"scope":"library","operation":operation,
            "callable":{"generics":1,"parameters":[],"result":"word"}
        }));
        doc
    }

    fn query(operation: &str) -> Value {
        let mut doc = tables(operation);
        let body = &mut doc["unit"]["functions"][1];
        let node = |id: &str, kind: &str, ty: &str, children: &[&str]| {
            json!({"id":id,"children":children,"kind":kind,"type":ty,"original_kind":kind,
                "provenance":{"origin":"source"}})
        };
        body["nodes"] = json!([
            node("top.block", "block", "word", &["call"]),
            node("call", "call", "word", &["target"]),
            node("target", "identifier", "query", &[]),
        ]);
        let target = json!({"kind":"definition","id":"measure"});
        body["refs"] = json!([
            {"node":"target","target":target,"status":"resolved"},
            {"node":"call","target":target,"status":"resolved","dispatch":"static",
                "instance_arguments":["packet"],"calls_back":{"value":false,"reason":"closed"}}
        ]);
        body["extensions"] = json!({"example:layouts":{
            "call":{"type":"packet","size":8,"alignment":4}
        }});
        doc
    }

    fn check(doc: Value, enabled: bool, expected: Option<u64>) {
        let mut contract = profile();
        contract.node_observations = Some(super::super::observations::roles());
        contract.layout = enabled.then(|| LayoutQueries {
            facts: "example:layouts".into(),
            size: "example:size".into(),
            alignment: "example:align".into(),
            borrowed_size: None,
        });
        let parsed: Document = serde_json::from_value(doc).unwrap();
        with_facts(&parsed, "top", |facts| {
            let want = expected.map(|n| ("top.block".into(), ExactValue::Integer(n.to_string())));
            assert_eq!(result(facts, &contract), want);
        });
    }

    #[test]
    fn the_trusted_operation_selects_the_measurement() {
        check(query("example:size"), true, Some(8));
        check(query("example:align"), true, Some(4));
        check(query("example:other"), true, None);
        check(query("example:size"), false, None);
        let mut shadowed = query("example:size");
        let definitions = shadowed["unit"]["definitions"].as_array_mut().unwrap();
        definitions.last_mut().unwrap()["standard"] = json!(false);
        check(shadowed, true, None);
    }

    #[test]
    fn conflicting_tables_never_establish_a_measurement() {
        let mut doc = query("example:size");
        let path = "/unit/functions/1/extensions";
        let tables = doc.pointer_mut(path).unwrap();
        tables["example:node-data"] =
            json!({"call":{"layout":{"type":"packet","size":4,"alignment":4}}});
        check(doc.clone(), true, None);
        doc.pointer_mut(path)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("example:layouts");
        check(doc, true, Some(4));
    }

    #[test]
    fn a_layout_requires_a_matching_type_and_direct_call() {
        for (path, value) in [
            ("/extensions", Value::Null),
            ("/extensions/example:layouts/call/type", json!("word")),
            ("/extensions/example:layouts/call/size", json!(7)),
            ("/extensions/example:layouts/call/alignment", json!(0)),
            ("/extensions/example:layouts/call/alignment", json!(3)),
            ("/refs/0/target/id", json!("def:LIMIT")),
            ("/refs/1/dispatch", json!("dynamic")),
            ("/refs/1/calls_back/value", json!(true)),
            ("/refs/1/instance_arguments", json!([])),
            ("/refs/1/status", json!("unresolved")),
            ("/nodes/2/kind", json!("block")),
        ] {
            let mut doc = query("example:align");
            *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = value;
            check(doc, true, None);
        }
    }
}
