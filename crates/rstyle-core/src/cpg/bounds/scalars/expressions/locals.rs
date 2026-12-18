//! Closed, by-value locals. Each block evaluates its declarations in a private
//! scope so a binding is visible only after its initializer and within its block.

use super::{Evaluator, Node, NodeKind, Scalar, fits};
use crate::cpg::model::{AccessMode, RefStatus};

const MAX_LOCALS: usize = 32;
const MAX_ACCESSES: usize = 256;

impl Evaluator<'_, '_, '_> {
    pub(super) fn block(&self, node: &Node, depth: usize) -> Option<Scalar> {
        let (tail, declarations) = node.children.split_last()?;
        let tail = self.facts.body.node(tail).ok()?;
        if !self.profile.local_bindings
            || self.locals.len() + declarations.len() > MAX_LOCALS
            || tail.ty != node.ty
        {
            return None;
        }

        let mut scope = self.clone();
        for id in declarations {
            scope.declare(self.facts.body.node(id).ok()?, depth)?;
        }
        scope.value(tail, depth)
    }

    fn declare(&mut self, node: &Node, depth: usize) -> Option<()> {
        if node.kind == NodeKind::ItemDeclaration {
            return self.inert_item(node).then_some(());
        }
        let (NodeKind::LocalDeclaration, [binding, init]) = (node.kind, node.children.as_slice())
        else {
            return None;
        };
        let pattern = self.facts.body.node(binding).ok()?;
        let init = self.facts.body.node(init).ok()?;
        self.kind(node)?;
        if !pattern.children.is_empty()
            || !node.modifiers.is_empty()
            || pattern.ty != init.ty
            || pattern.ty != node.ty
        {
            return None;
        }

        let value = self.value(init, depth.checked_sub(1)?)?;
        self.bind(pattern, value)
    }

    pub(super) fn inert_item(&self, node: &Node) -> bool {
        self.profile.inert_items
            && node.children.is_empty()
            && node.ty.is_none()
            && node.value.is_none()
            && node.modifiers.is_empty()
            && node.label.is_none()
            && !node.synthetic
            && self.facts.reference(node).is_none()
            && !self
                .facts
                .body
                .function
                .cfg
                .edges
                .iter()
                .any(|edge| edge.source == node.id || edge.target == node.id)
    }

    pub(super) fn bind(&mut self, pattern: &Node, value: Scalar) -> Option<()> {
        if !self.profile.local_bindings
            || self.locals.len() >= MAX_LOCALS
            || self.locals.contains_key(&pattern.id)
            || pattern.kind != NodeKind::PatternBinding
            || pattern.binding_mode.as_deref() != Some("value")
            || !pattern.modifiers.is_empty()
            || !fits(&value, self.kind(pattern)?)
        {
            return None;
        }

        let function = self.facts.body.function;
        let mut matches = function
            .symbols
            .iter()
            .filter(|s| s.node.as_ref() == Some(&pattern.id));
        let symbol = matches.next()?;
        if matches.next().is_some()
            || symbol.kind != "local"
            || symbol.ty != pattern.ty
            || !self.access(pattern, &symbol.id, AccessMode::Write)
        {
            return None;
        }
        self.locals.insert(pattern.id.clone(), value);
        Some(())
    }

    pub(super) fn read(&self, node: &Node) -> Option<Scalar> {
        let reference = self.facts.reference(node)?;
        let symbol = self.facts.body.symbol(self.facts.local(node)?).ok()?;
        if !self.profile.local_bindings
            || reference.status != RefStatus::Resolved
            || reference.dispatch.is_some()
            || reference.selected.is_some()
            || reference.via.is_some()
            || !node.modifiers.is_empty()
            || symbol.ty != node.ty
            || !self.access(node, &symbol.id, AccessMode::Read)
        {
            return None;
        }
        if symbol.kind == "parameter" {
            return self.parameters.get(&symbol.id).cloned();
        }
        self.locals.get(symbol.node.as_ref()?).cloned()
    }

    // A mutable binding is inert only if the declaration is its sole write.
    fn access(&self, node: &Node, symbol: &str, mode: AccessMode) -> bool {
        let accesses = &self.facts.body.function.accesses;
        if accesses.len() > MAX_ACCESSES {
            return false;
        }
        let mut found = false;
        for access in accesses {
            if access.node == node.id {
                if found || access.symbol != symbol || access.mode != mode {
                    return false;
                }
                found = true;
            } else if mode == AccessMode::Write
                && access.symbol == symbol
                && access.mode != AccessMode::Read
            {
                return false;
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{expression, profile};
    use super::super::{ExactValue, result};
    use crate::cpg::bounds::scalars::test_support::with_facts;
    use crate::cpg::model::Document;
    use serde_json::{Value, json};

    fn node(id: &str, kind: &str, children: &[&str]) -> Value {
        json!({"id":id,"kind":kind,"children":children,"type":"type:u32",
               "original_kind":kind,"provenance":{"origin":"source"}})
    }

    fn binding(id: &str) -> Value {
        let mut pattern = node(id, "pattern_binding", &[]);
        pattern["binding_mode"] = json!("value");
        pattern
    }

    fn read(id: &str, symbol: &str) -> Value {
        json!({"node":id,"status":"resolved","target":{"kind":"symbol","id":symbol}})
    }

    fn nodes(initializer: &Value) -> Value {
        let mut sum = node("sum", "operator", &["left", "right"]);
        sum["operator"] = json!("add");
        json!([
            node("top.block", "block", &["first", "second", "sum"]),
            node("first", "local_declaration", &["a", "x"]),
            binding("a"),
            initializer,
            node("second", "local_declaration", &["b", "copy"]),
            binding("b"),
            node("copy", "identifier", &[]),
            sum,
            node("left", "identifier", &[]),
            node("right", "identifier", &[])
        ])
    }

    // The second local copies the first, then the tail adds both.
    fn locals() -> Value {
        let mut doc = expression("add", 4, 7);
        let function = &mut doc["unit"]["functions"][1];
        function["nodes"] = nodes(&function["nodes"][2]);
        add_symbols(function);
        doc
    }

    fn add_symbols(function: &mut Value) {
        function["symbols"] = json!([
            {"id":"s1","name":"a","kind":"local","scope":"top","node":"a","mutable":true,"type":"type:u32"},
            {"id":"s2","name":"b","kind":"local","scope":"top","node":"b","mutable":false,"type":"type:u32"}
        ]);
        function["refs"] = json!([read("copy", "s1"), read("left", "s1"), read("right", "s2")]);
        function["accesses"] = json!([
            {"node":"a","symbol":"s1","mode":"write"},{"node":"b","symbol":"s2","mode":"write"},
            {"node":"copy","symbol":"s1","mode":"read"},{"node":"left","symbol":"s1","mode":"read"},
            {"node":"right","symbol":"s2","mode":"read"}
        ]);
    }

    fn check(doc: Value, enabled: bool, expected: Option<i32>) {
        let parsed: Document = serde_json::from_value(doc).unwrap();
        let mut contract = profile();
        contract.local_bindings = enabled;
        with_facts(&parsed, "top", |facts| {
            let want =
                expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
            assert_eq!(result(facts, &contract), want);
        });
    }

    #[test]
    fn only_explicitly_inert_items_can_be_skipped() {
        let mut doc = locals();
        let function = &mut doc["unit"]["functions"][1];
        function["nodes"][0]["children"] = json!(["item", "first", "second", "sum"]);
        let mut item = node("item", "item_declaration", &[]);
        item["type"] = Value::Null;
        function["nodes"].as_array_mut().unwrap().push(item);
        check(doc.clone(), true, None);

        let parsed: Document = serde_json::from_value(doc).unwrap();
        let mut contract = profile();
        contract.local_bindings = true;
        contract.inert_items = true;
        with_facts(&parsed, "top", |facts| {
            assert_eq!(
                result(facts, &contract),
                Some(("top.block".into(), ExactValue::Integer("8".into())))
            );
        });
        let mut executed = parsed;
        executed.unit.as_mut().unwrap().functions.as_mut().unwrap()[1]
            .cfg
            .edges[0]
            .target = "item".into();
        with_facts(&executed, "top", |facts| {
            assert_eq!(result(facts, &contract), None)
        });
    }

    #[test]
    fn declarations_are_evaluated_in_order_only_when_enabled() {
        check(locals(), true, Some(8));
        check(locals(), false, None);
        let mut doc = locals();
        doc["unit"]["functions"][1]["nodes"][0]["children"] = json!(["second", "first", "sum"]);
        check(doc, true, None);
    }

    #[test]
    fn bindings_cannot_escape_an_initializer_block() {
        let mut doc = locals();
        let nodes = &mut doc["unit"]["functions"][1]["nodes"];
        nodes[0]["children"] = json!(["second", "sum"]);
        nodes[4]["children"] = json!(["b", "inner"]);
        nodes
            .as_array_mut()
            .unwrap()
            .push(node("inner", "block", &["first", "copy"]));
        check(doc, true, None);
    }

    #[test]
    fn bindings_require_unique_typed_symbols_and_consistent_reads() {
        for (path, replacement) in [
            ("/symbols/1/node", json!("a")),
            ("/symbols/1/type", json!("type:bool")),
            ("/nodes/2/binding_mode", json!("shared")),
            ("/nodes/4/kind", json!("expression_statement")),
            ("/refs/1/status", json!("unresolved")),
            ("/refs/1/target/id", json!("s2")),
            ("/refs/1/target/kind", json!("definition")),
            ("/accesses/0/mode", json!("read")),
            ("/accesses/3/mode", json!("read_write")),
        ] {
            let mut doc = locals();
            *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = replacement;
            check(doc, true, None);
        }
    }

    #[test]
    fn a_second_write_invalidates_the_binding() {
        let mut doc = locals();
        let accesses = &mut doc["unit"]["functions"][1]["accesses"];
        accesses
            .as_array_mut()
            .unwrap()
            .push(json!({"node":"sum","symbol":"s1","mode":"write"}));
        check(doc, true, None);
    }

    #[test]
    fn declarations_cannot_skip_a_subpattern_or_reference() {
        let mut doc = locals();
        let nodes = &mut doc["unit"]["functions"][1]["nodes"];
        nodes[2]["children"] = json!(["test"]);
        nodes
            .as_array_mut()
            .unwrap()
            .push(node("test", "pattern_literal", &[]));
        check(doc, true, None);

        let mut doc = locals();
        let refs = &mut doc["unit"]["functions"][1]["refs"];
        refs.as_array_mut().unwrap().push(read("a", "s1"));
        check(doc, true, None);
    }
}
