//! Root-only fallback for bounded local writes. The statement tree
//! determines evaluation order and every runtime step must agree with the CFG.
//! An unsuccessful walk discards its private copy of the local environment.

mod alias;
mod control;
mod discarded;
mod projected;

use super::{Evaluator, Kind, Node, NodeKind, Scalar, TypeKind, binary, fits};
use crate::cpg::model::{Access, AccessMode, Function, Place, PlaceMode, RefStatus, Symbol};
use std::collections::{BTreeMap, BTreeSet};

const LIMIT: usize = 256;

struct Cursor<'a> {
    at: &'a str,
    next: BTreeMap<&'a str, &'a str>,
    accesses: BTreeMap<&'a str, AccessMode>,
    writes: BTreeSet<&'a str>,
}

impl<'a> Cursor<'a> {
    fn linear(
        function: &'a Function,
        accepts: impl Fn(&Access) -> bool,
        writes: impl FnOnce() -> Option<BTreeSet<&'a str>>,
    ) -> Option<Self> {
        let cfg = &function.cfg;
        if !cfg.closures.is_empty()
            || cfg.edges.len() > LIMIT + 1
            || function.accesses.len() > LIMIT
            || function.places.is_empty()
            || function.places.len() > LIMIT
        {
            return None;
        }
        let mut next = BTreeMap::new();
        for edge in &cfg.edges {
            if edge.kind != "normal"
                || edge.loop_role.is_some()
                || next
                    .insert(edge.source.as_str(), edge.target.as_str())
                    .is_some()
            {
                return None;
            }
        }
        let mut accesses = BTreeMap::new();
        for access in &function.accesses {
            if !accepts(access) || accesses.insert(access.node.as_str(), access.mode).is_some() {
                return None;
            }
        }
        Some(Self {
            at: &cfg.entry,
            next,
            accesses,
            writes: writes()?,
        })
    }

    fn visit(&mut self, node: &'a Node, access: Option<AccessMode>) -> Option<()> {
        if self.next.remove(self.at)? != node.id || self.accesses.remove(node.id.as_str()) != access
        {
            return None;
        }
        self.at = &node.id;
        Some(())
    }

    fn write(&mut self, place: &'a Node, mode: AccessMode, operation: &'a Node) -> Option<()> {
        if !self.writes.remove(place.id.as_str()) {
            return None;
        }
        self.visit(place, Some(mode))?;
        self.visit(operation, None)
    }

    fn finished(&self, function: &Function) -> bool {
        let [exit] = function.cfg.exits.as_slice() else {
            return false;
        };
        exit.kind == "normal"
            && exit.id != function.cfg.entry
            && self.next.len() == 1
            && self.next.get(self.at).copied() == Some(exit.id.as_str())
            && self.accesses.is_empty()
            && self.writes.is_empty()
    }
}

fn direct_writes<'a>(function: &'a Function, symbol: &Symbol) -> Option<BTreeSet<&'a str>> {
    let mut writes = BTreeSet::new();
    for place in &function.places {
        if !direct_place(place, symbol) || !writes.insert(place.node.as_str()) {
            return None;
        }
    }
    Some(writes)
}

fn direct_place(place: &Place, symbol: &Symbol) -> bool {
    place.root.symbol.as_ref() == Some(&symbol.id)
        && place.root.definition.is_none()
        && place.mode == PlaceMode::Value
        && place.access == AccessMode::Write
        && place.path.is_empty()
        && place.escapes == Some(false)
        && place.region.is_none()
        && place.adjustments.as_ref().is_none_or(|a| a.is_empty())
        && place.ty == symbol.ty
}

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn updated_result(&self, root: &'a Node, depth: usize) -> Option<Scalar> {
        let function = self.facts.body.function;
        if matches!(function.symbols.as_slice(), [a, b] if a.mutable != b.mutable) {
            return self
                .alias_result(root, depth)
                .or_else(|| self.borrowed_field_result(root, depth));
        }
        let [exit] = function.cfg.exits.as_slice() else {
            return None;
        };
        if !self.profile.mutable_locals
            || !self.profile.local_bindings
            || !self.locals.is_empty()
            || function.nodes.len() > LIMIT
            || !(1..=2).contains(&function.symbols.len())
            || function
                .symbols
                .iter()
                .any(|s| !s.mutable || s.kind != "local")
            || function
                .nodes
                .iter()
                .any(|n| n.id == function.cfg.entry || n.id == exit.id)
            || !function.nodes.iter().all(|node| self.direct_node(node))
        {
            return None;
        }

        let [symbol] = function.symbols.as_slice() else {
            return self.projected_result(root, depth);
        };
        if function.places.first().is_some_and(|p| !p.path.is_empty()) {
            return self.projected_result(root, depth);
        }
        if function
            .nodes
            .iter()
            .any(|n| n.kind == NodeKind::PatternWildcard)
        {
            self.discard_inputs(root, symbol)?;
        }
        let mut cursor = Cursor::linear(
            function,
            |a| a.symbol == symbol.id,
            || direct_writes(function, symbol),
        )?;
        let value = self.clone().run_block(root, &mut cursor, depth)?;
        cursor.finished(function).then_some(value)
    }

    fn direct_node(&self, node: &Node) -> bool {
        !node.synthetic && self.plain_node(node)
    }

    fn plain_node(&self, node: &Node) -> bool {
        node.label.is_none()
            && node.definition.is_none()
            && node.modifiers.is_empty()
            && !self.facts.adjusted_of(node)
            && (node.kind == NodeKind::Literal || node.value.is_none())
            && (node.operator.is_none()
                || matches!(node.kind, NodeKind::Operator | NodeKind::CompoundAssignment))
            && (node.kind == NodeKind::Identifier || self.facts.reference(node).is_none())
    }

    fn run_block(
        &mut self,
        node: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<Scalar> {
        let depth = depth.checked_sub(1)?;
        let (tail, statements) = node.children.split_last()?;
        let tail = self.facts.body.node(tail).ok()?;
        if node.kind != NodeKind::Block || node.ty != tail.ty {
            return None;
        }
        for id in statements {
            let statement = self.facts.body.node(id).ok()?;
            self.run_statement(statement, cursor, depth)?;
        }

        let value = self.run_tail(tail, cursor, depth)?;
        cursor.visit(node, None)?;
        Some(value)
    }

    fn run_tail(
        &mut self,
        tail: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<Scalar> {
        if tail.kind == NodeKind::Block {
            self.run_block(tail, cursor, depth)
        } else {
            self.operand(tail, cursor, depth)
        }
    }

    fn run_statement(
        &mut self,
        node: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<()> {
        let depth = depth.checked_sub(1)?;
        match (node.kind, node.children.as_slice()) {
            // The contract excludes item declarations from the runtime path.
            (NodeKind::ItemDeclaration, []) => self.inert_item(node).then_some(()),
            (NodeKind::LocalDeclaration, [_, _]) if self.locals.is_empty() => {
                self.initialize_local(node, cursor, depth)
            }
            (NodeKind::LocalDeclaration, [_, _]) => self.discard_aggregate(node, cursor, depth),
            (NodeKind::ExpressionStatement, [_])
                if node.ty.is_none() && !self.locals.is_empty() =>
            {
                self.discarded_statement(node, cursor, depth)
            }
            _ => None,
        }
    }

    fn discarded_statement(
        &mut self,
        node: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<()> {
        let child = self.facts.body.child(node, 0).ok()?;
        if child.kind == NodeKind::Block {
            // A nested block can update the existing binding but cannot declare another.
            self.run_block(child, cursor, depth)?;
        } else {
            self.update_local(child, cursor, depth)?;
        }
        cursor.visit(node, None)
    }

    fn initialize_local(
        &mut self,
        node: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<()> {
        let (binding, init) = self.local_inputs(node)?;
        let initial = self.operand(init, cursor, depth)?;
        cursor.visit(node, None)?;
        cursor.visit(binding, Some(AccessMode::Write))?;
        self.locals.insert(binding.id.clone(), initial);
        Some(())
    }

    fn mutable_slot(&self) -> Option<&'a Symbol> {
        let mut slots = self.facts.body.function.symbols.iter().filter(|s| {
            s.mutable
                && !s
                    .ty
                    .as_deref()
                    .and_then(|id| self.facts.type_of(id))
                    .is_some_and(|ty| matches!(ty.kind, TypeKind::Sum | TypeKind::Sequence))
        });
        let slot = slots.next()?;
        slots.next().is_none().then_some(slot)
    }

    fn local_inputs(&self, node: &'a Node) -> Option<(&'a Node, &'a Node)> {
        let binding = self.facts.body.child(node, 0).ok()?;
        let init = self.facts.body.child(node, 1).ok()?;
        let symbol = self.mutable_slot()?;
        if binding.kind != NodeKind::PatternBinding
            || binding.binding_mode.as_deref()? != "value"
            || !binding.children.is_empty()
            || symbol.node.as_ref()? != &binding.id
            || binding.ty != symbol.ty
            || init.ty != symbol.ty
            || node.ty != symbol.ty
            || !matches!(self.kind(binding)?, Kind::Int(_) | Kind::Bool | Kind::Char)
        {
            return None;
        }
        Some((binding, init))
    }

    fn update_local(
        &mut self,
        node: &'a Node,
        cursor: &mut Cursor<'a>,
        depth: usize,
    ) -> Option<()> {
        let (place, rhs, mode) = self.write_inputs(node)?;
        let symbol = self.mutable_slot()?;
        let next = self.operand(rhs, cursor, depth.checked_sub(1)?)?;
        cursor.write(place, mode, node)?;
        let key = symbol.node.as_ref()?;
        let value = self.updated_value(node, (key, self.kind(place)?), next)?;
        *self.locals.get_mut(key)? = value;
        Some(())
    }

    fn write_inputs(&self, node: &'a Node) -> Option<(&'a Node, &'a Node, AccessMode)> {
        let mode = match node.kind {
            NodeKind::Assignment if node.operator.is_none() => AccessMode::Write,
            NodeKind::CompoundAssignment => AccessMode::ReadWrite,
            _ => return None,
        };
        let [left, right] = node.children.as_slice() else {
            return None;
        };
        let place = self.facts.body.node(left).ok()?;
        let rhs = self.facts.body.node(right).ok()?;
        let symbol = self.mutable_slot()?;
        let reference = self.facts.reference(place)?;
        if self.facts.ty(node)?.kind != TypeKind::Unit
            || !place.children.is_empty()
            || self.facts.local(place)? != symbol.id
            || reference.status != RefStatus::Resolved
            || reference.dispatch.is_some()
            || reference.selected.is_some()
            || reference.via.is_some()
            || reference.selected_arguments.is_some()
            || reference.closure.is_some()
            || reference.instance.is_some()
            || place.ty != symbol.ty
            || rhs.ty != symbol.ty
        {
            return None;
        }
        Some((place, rhs, mode))
    }

    fn updated_value(
        &self,
        node: &Node,
        (key, kind): (&str, Kind),
        next: Scalar,
    ) -> Option<Scalar> {
        if node.kind != NodeKind::CompoundAssignment {
            return fits(&next, kind).then_some(next);
        }
        self.compound(node, kind, (self.locals.get(key)?.clone(), next))
    }

    fn compound(&self, node: &Node, kind: Kind, inputs: (Scalar, Scalar)) -> Option<Scalar> {
        let op = self.operator(node)?;
        if !matches!(
            op,
            "add" | "sub" | "mul" | "div" | "rem" | "bit_and" | "bit_or" | "bit_xor"
        ) {
            return None;
        }
        let value = binary(op, inputs, (kind, kind), kind)?;
        fits(&value, kind).then_some(value)
    }

    fn operand(&self, node: &'a Node, cursor: &mut Cursor<'a>, depth: usize) -> Option<Scalar> {
        self.check_operand(node, cursor, depth)?;
        self.value(node, depth)
    }

    // Only effect-free scalar leaves and operators may appear as operands.
    // An assignment in a nested expression must never run on a cloned scope.
    fn check_operand(&self, node: &'a Node, cursor: &mut Cursor<'a>, depth: usize) -> Option<()> {
        let depth = depth.checked_sub(1)?;
        let access = match (node.kind, node.children.len()) {
            (NodeKind::Literal, 0) => None,
            (NodeKind::Identifier, 0) => self.facts.local(node).map(|_| AccessMode::Read),
            (NodeKind::Operator, 1 | 2) | (NodeKind::Cast, 1) => {
                for child in &node.children {
                    self.check_operand(self.facts.body.node(child).ok()?, cursor, depth)?;
                }
                None
            }
            _ => return None,
        };
        cursor.visit(node, access)
    }
}

#[cfg(test)]
mod tests {
    mod alias;
    mod discarded;
    use super::super::tests::{expression, profile};
    use super::super::{ExactValue, PureExpressions, result};
    use crate::cpg::bounds::scalars::test_support::with_facts;
    use crate::cpg::model::Document;
    use serde_json::{Value, json};

    fn node(id: &str, kind: &str, children: &[&str]) -> Value {
        let ty = match kind {
            "compound_assignment" => Some("type:unit"),
            "expression_statement" | "item_declaration" => None,
            _ => Some("scalar"),
        };
        json!({"id":id, "kind":kind, "children":children, "type":ty, "original_kind":kind,
               "provenance":{"origin":"source"}})
    }

    fn number(id: &str, n: i32) -> Value {
        let mut value = node(id, "literal", &[]);
        value["value"] = json!({"kind":"integer","value":n.to_string()});
        value
    }

    fn compound(op: &str, left: &str, right: &str) -> Value {
        let mut update = node(op, "compound_assignment", &[left, right]);
        update["operator"] = json!(op);
        update
    }

    // The first update is nested in a block whose tail is evaluated then discarded.
    fn nodes(reverse: bool) -> Value {
        let mut binding = node("slot", "pattern_binding", &[]);
        binding["binding_mode"] = json!("value");
        let (first, second) = if reverse {
            ("scale", "discard")
        } else {
            ("discard", "scale")
        };
        json!([
            node("top.block", "block", &["body"]),
            node(
                "body",
                "block",
                &["declare", "item", first, second, "result"]
            ),
            node("declare", "local_declaration", &["slot", "init"]),
            binding,
            number("init", 2),
            node("item", "item_declaration", &[]),
            node("discard", "expression_statement", &["nested"]),
            node("nested", "block", &["sum", "ignored"]),
            node("sum", "expression_statement", &["add"]),
            compound("add", "a", "limit"),
            node("a", "identifier", &[]),
            node("limit", "identifier", &[]),
            number("ignored", 7),
            node("scale", "expression_statement", &["mul"]),
            compound("mul", "b", "factor"),
            node("b", "identifier", &[]),
            number("factor", 2),
            node("result", "identifier", &[])
        ])
    }

    fn cfg(reverse: bool) -> Value {
        let add = ["limit", "a", "add", "sum", "ignored", "nested", "discard"].as_slice();
        let mul = ["factor", "b", "mul", "scale"].as_slice();
        let (first, second) = if reverse { (mul, add) } else { (add, mul) };
        let path = [
            ["in", "init", "declare", "slot"].as_slice(),
            first,
            second,
            &["result", "body", "top.block", "out"],
        ]
        .concat();
        let edges: Vec<_> = path.windows(2).enumerate().map(|(i, edge)| {
            json!({"id":format!("edge{i}"),"source":edge[0],"target":edge[1],"kind":"normal"})
        }).collect();
        json!({"entry":"in","exits":[{"id":"out","kind":"normal"}],"edges":edges})
    }

    fn place(id: &str) -> Value {
        json!({"id":format!("write-{id}"), "node":id,"mode":"value","access":"write",
            "root":{"symbol":"local"},"path":[],"type":"scalar","escapes":false})
    }

    fn local_reference(id: &str) -> Value {
        json!({"node":id,"status":"resolved","target":{"id":"local","kind":"symbol"}})
    }

    fn evidence(function: &mut Value) {
        function["refs"] = json!([
            local_reference("a"), local_reference("b"), local_reference("result"),
            {"node":"limit","status":"resolved","target":{"id":"def:LIMIT","kind":"definition"}}
        ]);
        function["places"] = json!([place("a"), place("b")]);
        function["accesses"] = json!([
            {"node":"slot","symbol":"local","mode":"write"},
            {"node":"a","symbol":"local","mode":"read_write"},
            {"node":"b","symbol":"local","mode":"read_write"},
            {"node":"result","symbol":"local","mode":"read"}
        ]);
    }

    fn document(reverse: bool) -> Value {
        let mut doc = expression("add", 0, 0);
        let unit = &mut doc["unit"];
        unit["types"][1]["id"] = json!("scalar");
        unit["values"][0]["type"] = json!("scalar");
        let f = &mut unit["functions"][1];
        body(f, reverse);
        evidence(f);
        doc
    }

    fn body(f: &mut Value, reverse: bool) {
        f["nodes"] = nodes(reverse);
        f["cfg"] = cfg(reverse);
        f["symbols"] = json!([{"id":"local","name":"a","kind":"local","mutable":true,
                             "node":"slot","type":"scalar","scope":"top"}]);
    }

    fn check(doc: Value, enabled: bool, expected: Option<i32>) {
        let parsed: Document = serde_json::from_value(doc).unwrap();
        let mut contract = PureExpressions {
            local_bindings: true,
            named_constants: true,
            inert_items: true,
            mutable_locals: enabled,
            ..profile()
        };
        contract.operators.insert("mul".to_owned());
        with_facts(&parsed, "top", |facts| {
            let want =
                expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
            assert_eq!(result(facts, &contract), want);
        });
    }

    #[test]
    fn nested_writes_update_the_outer_binding_in_execution_order() {
        check(document(false), true, Some(10));
        check(document(true), true, Some(7));
        check(document(false), false, None);
    }

    #[test]
    fn simple_assignment_requires_a_write_only_access() {
        let mut doc = document(false);
        let f = &mut doc["unit"]["functions"][1];
        f["nodes"][14]["kind"] = json!("assignment");
        f["nodes"][14]["operator"] = Value::Null;
        check(doc.clone(), true, None);
        doc["unit"]["functions"][1]["accesses"][2]["mode"] = json!("write");
        check(doc, true, Some(2));
    }

    #[test]
    fn inconsistent_or_aliased_writes_cannot_supply_a_result() {
        for (path, replacement) in [
            ("/symbols/0/mutable", json!(false)),
            ("/symbols/0/node", json!("a")),
            ("/refs/0/status", json!("unresolved")),
            ("/refs/0/target/id", json!("other")),
            ("/nodes/3/binding_mode", json!("shared")),
            ("/nodes/10/type", json!("type:bool")),
            ("/accesses/1/mode", json!("read")),
            ("/places/0/escapes", json!(true)),
            ("/places/0/path", json!([{"deref":true}])),
            ("/places/0/mode", json!("exclusive")),
            ("/places/1/root/symbol", json!("other")),
            ("/places/1/node", json!("a")),
            ("/places", json!([])),
        ] {
            let mut doc = document(false);
            *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = replacement;
            check(doc, true, None);
        }
    }

    #[test]
    fn every_step_must_be_supported_and_agree_with_the_path() {
        for (path, replacement) in [
            ("/cfg", cfg(true)),
            ("/cfg/edges/2/kind", json!("true")),
            ("/nodes/5/kind", json!("return")),
            ("/nodes/9/operator", json!("unknown")),
            ("/nodes/12/kind", json!("call")),
            ("/nodes/16/kind", json!("block")),
            ("/nodes/16/value/value", json!("30")),
            ("/nodes/4/value/value", json!("127")),
        ] {
            let mut doc = document(false);
            *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = replacement;
            check(doc, true, None);
        }
    }
}
