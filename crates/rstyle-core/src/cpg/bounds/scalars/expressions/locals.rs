//! Closed, by-value locals. Each block evaluates its declarations in a private
//! scope so a binding is visible only after its initializer and within its block.

use super::destructure::Allowance;
use super::{Evaluator, Node, NodeKind, Scalar, fits};
use crate::cpg::model::{AccessMode, RefStatus, Symbol, TargetKind, TypeKind};
use std::collections::BTreeSet;

const MAX_LOCALS: usize = 32;
const MAX_ACCESSES: usize = 256;

impl<'a> Evaluator<'_, '_, 'a> {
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

    pub(super) fn declare(&mut self, node: &Node, depth: usize) -> Option<()> {
        if node.kind == NodeKind::ItemDeclaration {
            return self.inert_item(node).then_some(());
        }
        let (NodeKind::LocalDeclaration, [binding, init]) = (node.kind, node.children.as_slice())
        else {
            return None;
        };
        let pattern = self.facts.body.node(binding).ok()?;
        let init = self.facts.body.node(init).ok()?;
        if !node.modifiers.is_empty() || pattern.ty != init.ty || pattern.ty != node.ty {
            return None;
        }
        let depth = depth.checked_sub(1)?;
        if matches!(
            pattern.kind,
            NodeKind::PatternConstructor | NodeKind::PatternTuple | NodeKind::PatternSequence
        ) && self.plain(node)
        {
            return self.destructure(pattern, init, depth);
        }
        let aggregate = match init.kind {
            NodeKind::Tuple | NodeKind::RecordConstruction => true,
            NodeKind::FieldAccess => self.nested_field(init),
            _ => false,
        };
        if pattern.kind == NodeKind::PatternBinding && aggregate && self.plain(node) {
            return self.store_aggregate(pattern, init, depth);
        }
        self.declare_single(node, (pattern, init), depth)
    }

    /// A declaration of one symbol: a thin pointer's exact address or a primitive value.
    fn declare_single(
        &mut self,
        node: &Node,
        (pattern, init): (&Node, &Node),
        depth: usize,
    ) -> Option<()> {
        if self.address_declaration(node) {
            return self.declare_address(pattern, init, depth);
        }
        if self
            .byte_declaration(node, (pattern, init), depth)
            .is_some()
        {
            return Some(());
        }
        self.kind(node)?;
        if !pattern.children.is_empty() {
            return None;
        }
        let value = self.value(init, depth)?;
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
        self.bind_sites(&[pattern], Some(value))
    }

    pub(super) fn bind_sites(&mut self, sites: &[&Node], value: Option<Scalar>) -> Option<()> {
        let pattern = sites.first()?;
        let kind = self.kind(pattern)?;
        if value.as_ref().is_some_and(|v| !fits(v, kind)) {
            return None;
        }
        self.binding_symbol(sites)?;
        if let Some(value) = value {
            self.locals.insert(pattern.id.clone(), value);
        }
        Some(())
    }

    pub(super) fn binding_symbol(&self, sites: &[&Node]) -> Option<&'a Symbol> {
        let (pattern, alternatives) = sites.split_first()?;
        if !self.profile.local_bindings
            || self.locals.len() >= MAX_LOCALS
            || self.locals.contains_key(&pattern.id)
            || pattern.kind != NodeKind::PatternBinding
            || pattern.binding_mode.as_deref() != Some("value")
            || !pattern.modifiers.is_empty()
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
            || !self.access(sites, &symbol.id, AccessMode::Write)
            || !alternatives
                .iter()
                .all(|p| self.aliases(p, pattern, &symbol.id))
        {
            return None;
        }
        Some(symbol)
    }

    fn store_aggregate(&mut self, pattern: &Node, init: &Node, depth: usize) -> Option<()> {
        if !self.plain(pattern) || !pattern.children.is_empty() {
            return None;
        }
        let symbol = self.binding_symbol(&[pattern])?;
        if symbol.mutable || !self.facts.body.function.places.is_empty() {
            return None;
        }
        let value = match init.kind {
            NodeKind::Tuple if self.empty_product(init) && self.plain(init) => {
                Scalar::Tuple(Vec::new())
            }
            NodeKind::Tuple if self.profile.tuple_locals => {
                let values = self.scrutinee(init, depth)?.into_tuple()?;
                // Keep only flat products of primitive values, including ignored fields.
                if values.is_empty() || values.iter().any(|v| matches!(v, Scalar::Tuple(_))) {
                    return None;
                }
                Scalar::Tuple(values)
            }
            NodeKind::RecordConstruction => self.stored_record(init, depth)?,
            NodeKind::FieldAccess => self.selected_record(init)?,
            _ => return None,
        };
        self.locals.insert(pattern.id.clone(), value);
        Some(())
    }

    /// Under the producer contract, a field of a product record type read from a local.
    fn nested_field(&self, node: &Node) -> bool {
        self.profile.nested_records
            && self.product_fields(node).is_some()
            && self
                .facts
                .ty(node)
                .is_some_and(|ty| ty.kind == TypeKind::Record)
    }

    /// The record that a by-value read of one field of an immutable record local holds.
    fn selected_record(&self, node: &Node) -> Option<Scalar> {
        let [base] = node.children.as_slice() else {
            return None;
        };
        let base = self.facts.body.node(base).ok()?;
        if !self.nested_field(node) || base.kind != NodeKind::Identifier {
            return None;
        }
        let value = self.local_field(node, base)?;
        if !matches!(value, Scalar::Record(_)) {
            return None;
        }
        // Bound as a record of its own, it gets an allowance of its own.
        Allowance::default().budget().keep(&value)?;
        Some(value)
    }

    fn empty_product(&self, node: &Node) -> bool {
        self.profile.tuple_locals
            && self.profile.tuple_patterns
            && self.profile.unit_tuple
            && node.children.is_empty()
            && self.facts.ty(node).is_some_and(|ty| {
                ty.kind == TypeKind::Unit
                    && ty.items.is_none()
                    && ty.definition.is_none()
                    && ty.modifiers.is_empty()
            })
    }

    /// A local carries the values of its initializer, but has no child nodes
    /// for the ordinary element-by-element pattern matcher.
    pub(super) fn tuple_local(&self, node: &Node) -> Option<Vec<Scalar>> {
        let ty = self.facts.ty(node)?;
        if !self.profile.tuple_locals || !self.profile.tuple_patterns {
            return None;
        }
        let values = self.aggregate_local(node)?.into_tuple()?;
        let width = match ty.kind {
            TypeKind::Unit if self.empty_product(node) => 0,
            TypeKind::Tuple => ty.items.as_ref()?.len(),
            _ => return None,
        };
        (width == values.len()).then_some(values)
    }

    pub(super) fn aggregate_local(&self, node: &Node) -> Option<Scalar> {
        let symbol = self.facts.body.symbol(self.facts.local(node)?).ok()?;
        let reference = self.facts.reference(node)?;
        if !node.children.is_empty()
            || node.synthetic
            || node.label.is_some()
            || node.definition.is_some()
            || node.value.is_some()
            || self.facts.adjusted_of(node)
            || symbol.kind != "local"
            || symbol.mutable
            || reference.instance.is_some()
            || reference.closure.is_some()
        {
            return None;
        }
        self.read(node)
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
            || !self.access(&[node], &symbol.id, AccessMode::Read)
        {
            return None;
        }
        if symbol.kind == "parameter" {
            return self.parameters.get(&symbol.id).cloned();
        }
        self.locals.get(symbol.node.as_ref()?).cloned()
    }

    fn aliases(&self, node: &Node, origin: &Node, symbol: &str) -> bool {
        let Some(reference) = self.facts.reference(node) else {
            return false;
        };
        node.kind == NodeKind::PatternBinding
            && node.binding_mode == origin.binding_mode
            && node.ty == origin.ty
            && !self.facts.adjusted_of(node)
            && !node.synthetic
            && node.modifiers.is_empty()
            && reference.status == RefStatus::Resolved
            && reference.dispatch.is_none()
            && reference.selected.is_none()
            && reference.via.is_none()
            && reference.target.as_ref().is_some_and(|target| {
                target.kind == TargetKind::Symbol && target.id.as_deref() == Some(symbol)
            })
    }

    // Each alternative must write exactly once to the same symbol. No write
    // anywhere else is allowed. Ordinary declarations pass just one site.
    fn access(&self, sites: &[&Node], symbol: &str, mode: AccessMode) -> bool {
        let accesses = &self.facts.body.function.accesses;
        if accesses.len() > MAX_ACCESSES {
            return false;
        }
        let expected: BTreeSet<_> = sites.iter().map(|n| n.id.as_str()).collect();
        let mut seen = BTreeSet::new();
        for access in accesses {
            if expected.contains(access.node.as_str()) {
                if !seen.insert(&access.node) || access.symbol != symbol || access.mode != mode {
                    return false;
                }
            } else if mode == AccessMode::Write
                && access.symbol == symbol
                && access.mode != AccessMode::Read
            {
                return false;
            }
        }
        seen.len() == sites.len()
    }
}

#[cfg(test)]
mod nested_records;
#[cfg(test)]
mod record_reads;
#[cfg(test)]
mod record_updates;
#[cfg(test)]
mod rest;
#[cfg(test)]
mod tuple_reads;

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
            ("/nodes/1/type", json!("type:bool")),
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

    fn with_locals(doc: Value, test: impl FnOnce(&mut super::Evaluator<'_, '_, '_>)) {
        let parsed: Document = serde_json::from_value(doc).unwrap();
        let mut contract = profile();
        contract.local_bindings = true;
        with_facts(&parsed, "top", |facts| {
            test(&mut super::Evaluator {
                facts,
                profile: &contract,
                locals: Default::default(),
                parameters: Default::default(),
            });
        });
    }

    #[test]
    fn an_out_of_range_value_does_not_publish_or_reserve_the_binding() {
        use super::Scalar;
        with_locals(locals(), |eval| {
            let pattern = eval.facts.body.node("b").unwrap();
            assert!(eval.bind(pattern, Scalar::Int(128)).is_none());
            assert!(eval.locals.is_empty());
            assert_eq!(eval.bind(pattern, Scalar::Int(127)), Some(()));
            assert_eq!(eval.locals.get("b"), Some(&Scalar::Int(127)));
        });
    }

    #[test]
    fn alternative_sites_need_a_reference_to_the_primary_symbol() {
        for linked in [true, false] {
            let mut doc = locals();
            let f = &mut doc["unit"]["functions"][1];
            f["nodes"].as_array_mut().unwrap().push(binding("alias"));
            f["accesses"].as_array_mut().unwrap().push(json!({
                "node":"alias","symbol":"s2","mode":"write"
            }));
            if linked {
                f["refs"].as_array_mut().unwrap().push(read("alias", "s2"));
            }
            with_locals(doc, |eval| {
                let body = eval.facts.body;
                let sites = [body.node("b").unwrap(), body.node("alias").unwrap()];
                assert_eq!(eval.bind_sites(&sites, None).is_some(), linked);
            });
        }
    }

    // Balance the operand tree so only the access limit changes at the boundary.
    fn repeated_reads(nodes: &mut Vec<Value>, start: usize, end: usize) -> String {
        if start + 1 == end {
            let id = format!("use-{start}");
            nodes.push(node(&id, "identifier", &[]));
            return id;
        }
        let middle = start + (end - start) / 2;
        let left = repeated_reads(nodes, start, middle);
        let right = repeated_reads(nodes, middle, end);
        let id = format!("sum-{start}-{end}");
        let mut add = node(&id, "operator", &[&left, &right]);
        add["operator"] = json!("add");
        nodes.push(add);
        id
    }

    #[test]
    fn the_access_budget_includes_both_writes_and_every_read() {
        for (count, expected) in [
            (super::MAX_ACCESSES, Some(0)),
            (super::MAX_ACCESSES + 1, None),
        ] {
            let mut doc = locals();
            let f = &mut doc["unit"]["functions"][1];
            let extra = count - f["accesses"].as_array().unwrap().len();
            let nodes = f["nodes"].as_array_mut().unwrap();
            nodes[3]["value"]["value"] = json!("0");
            let tail = repeated_reads(nodes, 0, extra);
            nodes[0]["children"][2] = json!("total");
            let mut total = node("total", "operator", &["sum", &tail]);
            total["operator"] = json!("add");
            nodes.push(total);
            f["refs"]
                .as_array_mut()
                .unwrap()
                .extend((0..extra).map(|i| read(&format!("use-{i}"), "s2")));
            f["accesses"].as_array_mut().unwrap().extend(
                (0..extra).map(|i| json!({"node":format!("use-{i}"),"symbol":"s2","mode":"read"})),
            );
            check(doc, true, expected);
        }
    }
}
