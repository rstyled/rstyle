//! Scalar substitutions at call boundaries. The node used for an actual
//! matches value_argument, including receivers and named argument values.

use super::{Arg, Emitter, Node, NodeKind, Rel, Tables, Tests, Type, TypeKind, Unit};
use super::{bounds, formals, nullable};

use rstyle_core::cpg::model::Function;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Index<'a>(HashMap<&'a str, Snapshot<'a>>);

// Remember missing bindings too. Comparing only rows present in both
// documents would allow a stable read to overwrite an opaque argument.
#[derive(PartialEq, Eq)]
struct Snapshot<'a> {
    parameters: Vec<(&'a str, Option<Binding<'a>>)>,
    calls: Vec<(&'a str, &'a str)>,
    arguments: Vec<Argument<'a>>,
}

#[derive(PartialEq, Eq)]
struct Argument<'a> {
    call: &'a str,
    position: Option<usize>,
    node: &'a str,
    binding: Option<Binding<'a>>,
}

impl<'a> Index<'a> {
    pub fn emit(
        &mut self,
        emitter: &mut Emitter,
        unit: &'a Unit,
        tables: &Tables<'a>,
    ) -> Result<(), String> {
        for function in unit.functions.iter().flatten() {
            let owner = tables
                .definition(&function.definition)?
                .stable_identity
                .as_str();
            let snapshot = Snapshot::new(function, tables)?;
            if let Some(old) = self.0.get(owner) {
                if old != &snapshot {
                    emitter.row(Rel::PathBindingConflict, &[Arg::Str(owner)]);
                }
            } else {
                snapshot.emit(emitter, owner);
                self.0.insert(owner, snapshot);
            }
        }
        Ok(())
    }
}

impl<'a> Snapshot<'a> {
    fn new(function: &'a Function, tables: &Tables<'a>) -> Result<Self, String> {
        let parameters = formals(function)
            .map(|(symbol, ty)| {
                let binding = tables.ty(ty).ok().and_then(|t| Binding::formal(symbol, t));
                (symbol, binding)
            })
            .collect();
        let mut calls = Vec::new();
        let mut arguments = Vec::new();
        let inputs = Tests::new(function, tables)?;
        for call in function.nodes.iter().filter(|n| n.kind == NodeKind::Call) {
            let target = inputs
                .body
                .reference(&call.id)
                .and_then(|r| crate::emit_value_sites::callee(tables, r))
                .map_or("", |d| d.stable_identity.as_str());
            calls.push((call.id.as_str(), target));
            for arg in inputs.body.arguments(call)? {
                arguments.push(Argument {
                    call: &call.id,
                    position: arg.position,
                    node: &arg.value.id,
                    binding: inputs.actual(arg.value),
                });
            }
        }
        Ok(Self {
            parameters,
            calls,
            arguments,
        })
    }

    fn emit(&self, emitter: &mut Emitter, owner: &str) {
        let params = self.parameters.iter().map(|(s, b)| (*s, b.as_ref()));
        let args = self
            .arguments
            .iter()
            .map(|arg| (arg.node, arg.binding.as_ref()));
        for (id, binding) in params.chain(args) {
            if let Some(binding) = binding {
                binding.emit(emitter, owner, id);
            }
        }
    }
}

#[derive(PartialEq, Eq)]
struct Binding<'a> {
    symbol: &'a str,
    kind: &'static str,
    value: String,
    range: (i128, i128),
}

impl<'a> Binding<'a> {
    fn formal(symbol: &'a str, ty: &Type) -> Option<Self> {
        // Boxing a nil pointer into an interface changes its nullness.
        let (kind, range) = match ty.kind {
            TypeKind::Bool => ("bool", (0, 1)),
            TypeKind::Integer => ("integer", bounds(ty)?),
            TypeKind::Interface => return None,
            _ if nullable(ty) => ("nil", (0, 1)),
            _ => return None,
        };
        Some(Self {
            symbol,
            kind,
            value: String::new(),
            range,
        })
    }

    fn constant(kind: &'static str, value: i128) -> Self {
        Self {
            symbol: "",
            kind,
            value: value.to_string(),
            range: (value, value),
        }
    }

    fn emit(&self, emitter: &mut Emitter, owner: &str, node: &str) {
        emitter.row(
            Rel::PathBinding,
            &[
                Arg::Str(owner),
                Arg::Str(node),
                Arg::Str(self.symbol),
                Arg::Str(self.kind),
                Arg::Str(&self.value),
                Arg::Str(&self.range.0.to_string()),
                Arg::Str(&self.range.1.to_string()),
            ],
        );
    }
}

impl<'f> Tests<'_, 'f> {
    fn actual(&self, arg: &'f Node) -> Option<Binding<'f>> {
        if arg.adjustments.as_ref().is_some_and(|a| !a.is_empty()) {
            return None;
        }
        let (node, negated) = self.strip_not(arg)?;
        if let Some((symbol, ty)) = self.read(node) {
            let mut binding = Binding::formal(symbol, ty)?;
            if arg.id != node.id && binding.kind != "bool" {
                return None;
            }
            if negated {
                binding.value = "not".into();
            }
            return Some(binding);
        }
        if let Some(b) = self.boolean(node) {
            return Some(Binding::constant("bool", i128::from(b != negated)));
        }
        if let Some(value) = self.integer(arg) {
            return Some(Binding::constant("integer", value));
        }
        self.tables
            .nil_constant(self.definition(arg)?)
            .then(|| Binding::constant("nil", 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path_tests::tests::fixture;
    use crate::{CpgEngine, EmitLayers};
    use serde_json::json;

    #[test]
    fn query_only_binds_formals_and_argument_values() {
        let (doc, _) = fixture("Disable");
        let mut layers = EmitLayers::empty();
        layers.add_predicate("path_binding");
        let engine = CpgEngine::from_documents_with_layers(&[doc], layers).unwrap();
        let query = r#"path_binding("go::example.org/summary.Disable",N,S,K,V,L,H)"#;
        let report = engine.run(query).unwrap();
        let lo = i64::MIN.to_string();
        let hi = i64::MAX.to_string();
        assert_eq!(
            json!(report.tables[0].rows),
            json!([
                ["fe97eaf3a.n1", "fe97eaf3a.s1", "integer", "", lo, hi],
                ["fe97eaf3a.n3", "fe97eaf3a.s0", "bool", "not", "0", "1"],
                ["fe97eaf3a.s0", "fe97eaf3a.s0", "bool", "", "0", "1"],
                ["fe97eaf3a.s1", "fe97eaf3a.s1", "integer", "", lo, hi]
            ])
        );
    }

    #[test]
    fn constants_use_the_producer_contract_and_a_singleton_range() {
        for (name, index, kind, expected) in [
            ("Always", 2, "bool", 1),
            ("Constant", 2, "bool", 0),
            ("Multiple", 9, "integer", 2),
            ("Write", 1, "nil", 0),
        ] {
            let (doc, function) = fixture(name);
            let tables = Tables::for_producer(doc.unit.as_ref().unwrap(), &doc.producer).unwrap();
            let inputs = Tests::new(&function, &tables).unwrap();
            let binding = inputs.actual(&function.nodes[index]).unwrap();
            assert_eq!((binding.symbol, binding.kind), ("", kind));
            assert_eq!(binding.value, expected.to_string());
            assert_eq!(binding.range, (expected, expected));
        }
    }

    #[test]
    fn pointer_receivers_keep_nullness_and_interfaces_do_not() {
        let (doc, function) = fixture("Method");
        let tables = Tables::for_producer(doc.unit.as_ref().unwrap(), &doc.producer).unwrap();
        let inputs = Tests::new(&function, &tables).unwrap();
        let receiver = inputs.actual(&function.nodes[0]).unwrap();
        assert_eq!((receiver.symbol, receiver.kind), ("ff8bce17a.s1", "nil"));
        let mut ty = tables
            .ty(&function.signature.parameters[1].ty)
            .unwrap()
            .clone();
        ty.kind = TypeKind::Interface;
        assert!(Binding::formal("i", &ty).is_none());
    }

    #[test]
    fn unknown_adjustments_and_bitwise_not_cannot_bind() {
        let (doc, mut function) = fixture("Disable");
        let tables = Tables::for_producer(doc.unit.as_ref().unwrap(), &doc.producer).unwrap();
        function.nodes[3].children[0] = function.nodes[1].id.clone();
        function.nodes[4].children[1] = function.nodes[2].id.clone();
        let inputs = Tests::new(&function, &tables).unwrap();
        assert!(inputs.actual(&function.nodes[3]).is_none());
        function.nodes[1].adjustments =
            Some(serde_json::from_value(json!([{"kind":"autoref"}])).unwrap());
        let inputs = Tests::new(&function, &tables).unwrap();
        assert!(inputs.actual(&function.nodes[1]).is_none());
    }
}
