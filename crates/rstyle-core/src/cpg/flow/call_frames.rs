//! Track what crosses a function boundary when an invocation is registered
//! for later execution or its results are returned to a caller.

use super::{Derived, Flow};
use crate::cpg::model::{Exit, Function, Node, NodeKind, Type, TypeKind};
use crate::cpg::tree::{Body, Tables};
use crate::runtime_bounds::contracts::{CallRoles, CallRule};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Invocation {
    pub call: String,
    pub mode: String,
    pub saved_operands: Vec<String>,
    pub caller_continuations: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discarded_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Target {
    pub entry: String,
    pub normal_exits: Vec<String>,
    pub shared_bindings: Vec<String>,
}

fn target(graph: Flow<'_>, exits: &[Exit], shared_bindings: Vec<String>) -> Target {
    let reached = graph.reached();
    Target {
        entry: graph.id(graph.entry()).to_owned(),
        normal_exits: exits
            .iter()
            .filter(|e| e.kind == "normal" && reached.contains(e.id.as_str()))
            .map(|e| e.id.clone())
            .collect(),
        shared_bindings,
    }
}

struct Frame<'a> {
    function: &'a Function,
    body: Body<'a>,
    tables: &'a Tables<'a>,
    roles: &'a CallRoles,
    channel_types: &'a str,
}

impl Frame<'_> {
    fn target(&self, call: &Node) -> Option<Target> {
        let reference = self.body.reference(&call.id)?;
        if let Some(id) = &reference.closure {
            let arm = self.function.cfg.closures.iter().find(|c| c.node == *id)?;
            let shared = self
                .body
                .node(id)
                .ok()?
                .captures
                .iter()
                .flatten()
                .filter(|c| matches!(c.mode.as_str(), "shared" | "exclusive" | "unique"))
                .map(|c| c.symbol.clone())
                .collect();
            return Some(target(Flow::of_closure(arm)?, &arm.exits, shared));
        }
        if reference.dispatch != Some(crate::cpg::model::Dispatch::Static) {
            return None;
        }
        let callee = self
            .tables
            .function(reference.target.as_ref()?.id.as_deref()?)?;
        Some(target(Flow::of(callee)?, &callee.cfg.exits, Vec::new()))
    }

    fn invocation(
        &self,
        node: &Node,
        graph: &Flow<'_>,
        reached: &HashSet<&str>,
    ) -> Option<Invocation> {
        if !self
            .roles
            .rules
            .contains(&CallRule::SaveOperandsAtRegistration)
        {
            return None;
        }
        let mode = self.roles.scheduled_mode(node.extension.as_deref())?;
        let call = self.body.node(node.children.first()?).ok()?;
        if call.kind != NodeKind::Call
            || call.children.iter().any(|c| !reached.contains(c.as_str()))
        {
            return None;
        }
        // Older captures put the async invocation in the caller's graph.
        if mode == self.roles.detached.mode && reached.contains(call.id.as_str()) {
            return None;
        }
        let site = graph.vertex(&node.id)?;
        let ty = self.tables.ty(call.ty.as_deref()?).ok()?;
        Some(Invocation {
            call: call.id.clone(),
            mode: mode.into(),
            saved_operands: call.children.clone(),
            caller_continuations: graph.forward.successors[site]
                .iter()
                .map(|v| graph.id(*v).to_owned())
                .collect(),
            discarded_type: (ty.kind != TypeKind::Unit).then(|| ty.id.clone()),
            target: self.target(call),
        })
    }

    fn result_types(&self, owner: Option<&str>) -> Option<Vec<&Type>> {
        let result = match owner {
            None => self.function.signature.result.as_str(),
            Some(closure) => self
                .tables
                .ty(self.body.node(closure).ok()?.ty.as_deref()?)
                .ok()?
                .result
                .as_deref()?,
        };
        let ty = self.tables.ty(result).ok()?;
        match ty.kind {
            TypeKind::Tuple if self.roles.rules.contains(&CallRule::SplitTupleResults) => ty
                .items
                .as_ref()?
                .iter()
                .map(|id| self.tables.ty(id).ok())
                .collect(),
            TypeKind::Unit => Some(Vec::new()),
            _ => Some(vec![ty]),
        }
    }

    fn initial_value(&self, ty: &Type) -> Option<&str> {
        let results = &self.roles.results;
        if self
            .tables
            .extension(self.channel_types)
            .and_then(|types| types.get(&ty.id))
            .is_some()
        {
            return results.channel_default.as_deref();
        }
        if ty.kind == TypeKind::Sequence && ty.fixed == Some(false) {
            return results.dynamic_sequence_default.as_deref();
        }
        results.defaults.get(&ty.kind).map(String::as_str)
    }

    fn slots(&self, owner: Option<&str>) -> Option<Vec<ResultSlot>> {
        let types = self.result_types(owner)?;
        let names = self
            .function
            .extensions
            .as_ref()
            .and_then(|m| m.get(&self.roles.results.named_slots))
            .and_then(|m| m.get(owner.unwrap_or(&self.function.id)))
            .and_then(|s| s.as_array())
            .filter(|names| names.len() == types.len());
        types
            .into_iter()
            .enumerate()
            .map(|(i, t)| {
                let symbol = names
                    .and_then(|items| items.get(i))
                    .and_then(|id| id.as_str())
                    .map(str::to_owned);
                Some(ResultSlot {
                    ty: t.id.clone(),
                    symbol,
                    initial: self.initial_value(t).map(str::to_owned),
                })
            })
            .collect()
    }

    fn implicit_sources(&self, slots: &[ResultSlot]) -> Option<Vec<ResultSource>> {
        if !self.roles.rules.contains(&CallRule::ImplicitSlotReturns) {
            return None;
        }
        slots
            .iter()
            .map(|slot| {
                Some(ResultSource::Binding {
                    symbol: slot.symbol.clone()?,
                })
            })
            .collect()
    }

    fn sources(&self, node: &Node, slots: &[ResultSlot]) -> Option<Vec<ResultSource>> {
        if node.children.is_empty() {
            return self.implicit_sources(slots);
        }
        let expr = self.body.node(node.children.first()?).ok()?;
        if expr.kind == NodeKind::Tuple && expr.original_kind == self.roles.results.expression_list
        {
            if expr.children.len() != slots.len() {
                return None;
            }
            return Some(
                expr.children
                    .iter()
                    .map(|id| ResultSource::Expression {
                        node: id.clone(),
                        component: None,
                    })
                    .collect(),
            );
        }
        if slots.len() == 1 {
            return Some(vec![ResultSource::Expression {
                node: expr.id.clone(),
                component: None,
            }]);
        }
        if expr.kind != NodeKind::Call {
            return None;
        }
        let ty = self.tables.ty(expr.ty.as_deref()?).ok()?;
        if ty.kind != TypeKind::Tuple || ty.items.as_ref()?.len() != slots.len() {
            return None;
        }
        Some(
            (0..slots.len())
                .map(|component| ResultSource::Expression {
                    node: expr.id.clone(),
                    component: Some(component),
                })
                .collect(),
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResultSlot {
    pub ty: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ResultSource {
    Binding {
        symbol: String,
    },
    Expression {
        node: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        component: Option<usize>,
    },
}

pub(crate) fn attach(tables: &Tables<'_>, function: &Function, derived: &mut Derived) {
    let Some(profile) = tables.flow_profile() else {
        return;
    };
    let roles = &profile.calls;
    if !(function
        .extensions
        .as_ref()
        .is_some_and(|m| m.contains_key(&roles.results.named_slots))
        || function.nodes.iter().any(|n| {
            n.original_kind == roles.results.return_statement
                || roles.scheduled_mode(n.extension.as_deref()).is_some()
        }))
    {
        return;
    }
    let Ok(body) = Body::new(function) else {
        return;
    };
    let frame = Frame {
        function,
        body,
        tables,
        roles,
        channel_types: &profile.communication.channel_types,
    };
    super::each_reached(function, derived, |graph, reached, own| {
        own.result_slots = frame.slots(graph.closure).unwrap_or_default();
        for id in &reached {
            let Ok(node) = frame.body.node(id) else {
                continue;
            };
            if let Some(call) = frame.invocation(node, graph, &reached) {
                own.scheduled_calls.insert(node.id.clone(), call);
            }
            if node.kind == NodeKind::Return
                && !own.result_slots.is_empty()
                && let Some(slots) = frame.sources(node, &own.result_slots)
            {
                own.return_sources.insert(node.id.clone(), slots);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{Derived, Function, Tables, attach};
    use crate::cpg::flow::panics;
    use crate::cpg::model::Document;
    use crate::cpg::test_captures::{FLOW, contract};
    use crate::runtime_bounds::contracts::Contracts;

    fn unwind(tables: &Tables<'_>, function: &Function) -> Derived {
        let mut flow = Derived::default();
        attach(tables, function, &mut flow);
        panics::attach(tables, function, &mut flow);
        flow
    }

    fn renamed_cleanup(namespace: &str) -> (Contracts, String) {
        let mut profile = contract();
        profile.insert("namespace".into(), namespace.into());
        let calls = &mut profile.get_mut("flow").unwrap()["calls"];
        let cleanup = &mut calls["cleanup"];
        let old = cleanup["extension"].as_str().unwrap().to_owned();
        cleanup["extension"] = "stage:finally".into();
        cleanup["mode"] = "on_exit".into();
        calls["unwind"]["argument_payload"] = "provided".into();

        let contracts = Contracts::parse_all(&[&toml::to_string(&profile).unwrap()]).unwrap();
        (contracts, old)
    }

    #[test]
    fn cleanup_frames_and_recovery_follow_the_registered_operation_and_mode() {
        let document: Document = serde_json::from_slice(&zstd::decode_all(FLOW).unwrap()).unwrap();
        let mut unit = document.unit.unwrap();
        unit.language.name = "stage".into();
        let (contracts, old) = renamed_cleanup(&unit.language.name);
        let tables = Tables::with_contracts(&unit, &contracts).unwrap();
        let mut caller = unit
            .functions
            .as_ref()
            .unwrap()
            .iter()
            .find(|f| f.name == "ordered")
            .unwrap()
            .clone();
        let unmatched = unwind(&tables, &caller);
        assert!(unmatched.scheduled_calls.is_empty());
        let path = unmatched.panic_paths.values().next().unwrap();
        assert!(path.direct_handlers.is_empty());

        for tag in caller.nodes.iter_mut().filter_map(|n| n.extension.as_mut()) {
            assert_eq!(*tag, old, "unexpected registration in this fixture");
            *tag = "stage:finally".into();
        }
        let matched = unwind(&tables, &caller);
        assert_eq!(matched.scheduled_calls.len(), 2);
        assert!(
            matched
                .scheduled_calls
                .values()
                .all(|call| call.mode == "on_exit")
        );
        let path = matched.panic_paths.values().next().unwrap();
        assert_eq!(path.payload, "provided");
        assert_eq!(path.cleanups.len(), 2);
        assert_eq!(path.direct_handlers.len(), 1);
    }

    fn with_rules_removed(removed: &[&str], check: impl FnOnce(&Tables<'_>, &[Function])) {
        let mut profile = contract();
        profile.insert("namespace".into(), "stage".into());
        let calls = &mut profile.get_mut("flow").unwrap()["calls"];
        let rules = calls["rules"].as_array_mut().unwrap();
        for name in removed {
            let index = rules.iter().position(|v| v.as_str() == Some(name)).unwrap();
            rules.remove(index);
        }
        let defaults = calls["results"]["defaults"].as_table_mut().unwrap();
        defaults.remove("reference").unwrap();
        defaults.insert("integer".into(), "unset".into());
        let contracts = Contracts::parse_all(&[&toml::to_string(&profile).unwrap()]).unwrap();
        let document: Document = serde_json::from_slice(&zstd::decode_all(FLOW).unwrap()).unwrap();
        let mut unit = document.unit.unwrap();
        unit.language.name = "stage".into();
        let tables = Tables::with_contracts(&unit, &contracts).unwrap();
        check(&tables, unit.functions.as_deref().unwrap());
    }

    fn named<'a>(functions: &'a [Function], name: &str) -> &'a Function {
        functions.iter().find(|f| f.name == name).unwrap()
    }

    #[test]
    fn detached_failure_and_reporting_are_independent_of_registration() {
        with_rules_removed(&["fatal_detached_failure"], |tables, f| {
            let flow = unwind(tables, named(f, "main"));
            assert!(!flow.scheduled_calls.is_empty());
            assert!(flow.async_panics.is_empty());
            assert!(flow.panic_paths.values().next().unwrap().report_payload);
        });
        with_rules_removed(&["report_unhandled_payload"], |tables, f| {
            let flow = unwind(tables, named(f, "main"));
            for path in [&flow.async_panics, &flow.panic_paths] {
                let failure = path.values().next().unwrap();
                assert!(failure.unhandled_program_exit && !failure.report_payload);
            }
            let json = serde_json::to_value(&flow).unwrap();
            assert_eq!(json["async_panics"].as_object().unwrap().len(), 1);
            let restored: Derived = serde_json::from_value(json).unwrap();
            assert_eq!(restored.async_panics.len(), 1);
        });
    }

    #[test]
    fn matching_registration_nodes_do_not_imply_saved_operands_or_recovery() {
        with_rules_removed(&["save_operands_at_registration"], |tables, f| {
            let flow = unwind(tables, named(f, "main"));
            assert!(flow.scheduled_calls.is_empty());
            assert!(flow.async_panics.is_empty());
            assert!(flow.panic_paths.is_empty());
            assert!(
                unwind(tables, named(f, "ordered"))
                    .inactive_handlers
                    .is_empty()
            );
        });
        with_rules_removed(&["direct_cleanup_handlers"], |tables, f| {
            let flow = unwind(tables, named(f, "ordered"));
            assert_eq!(flow.scheduled_calls.len(), 2);
            let path = flow.panic_paths.values().next().unwrap();
            assert_eq!(path.cleanups.len(), 2);
            assert!(path.direct_handlers.is_empty());
            assert!(
                unwind(tables, named(f, "main"))
                    .inactive_handlers
                    .is_empty()
            );
        });
    }

    #[test]
    fn copying_a_capture_cannot_share_the_result_slot() {
        with_rules_removed(&[], |tables, f| {
            let mut caller = named(f, "delayed").clone();
            let shared = |fun: &Function| {
                let flow = unwind(tables, fun);
                let invocation = flow.scheduled_calls.values().next().unwrap();
                invocation.target.as_ref().unwrap().shared_bindings.len()
            };
            assert_eq!(shared(&caller), 1);
            for capture in caller
                .nodes
                .iter_mut()
                .flat_map(|n| n.captures.iter_mut().flatten())
            {
                capture.mode = "value".into();
            }
            assert_eq!(shared(&caller), 0);
        });
    }

    #[test]
    fn result_and_initialization_policies_do_not_follow_from_type_shape() {
        with_rules_removed(
            &["implicit_slot_returns", "earliest_ready_initializer"],
            |tables, f| {
                let flow = unwind(tables, named(f, "zeros"));
                assert!(flow.return_sources.is_empty());
                assert_eq!(flow.result_slots[0].initial.as_deref(), Some("unset"));
                assert!(flow.result_slots[2].initial.is_none());
                assert!(
                    crate::cpg::flow::package_init::derive(tables, named(f, "$package.init"))
                        .is_none()
                );
            },
        );
        with_rules_removed(&["split_tuple_results"], |tables, f| {
            let flow = unwind(tables, named(f, "forward"));
            assert_eq!(flow.result_slots.len(), 1);
            assert!(flow.result_slots[0].initial.is_none());
            assert!(flow.result_slots[0].symbol.is_none());
        });
    }
}
