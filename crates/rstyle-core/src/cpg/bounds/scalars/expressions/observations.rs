//! The producer contract identifies observations by node and role. Never
//! choose between competing deliveries of one fact.

use super::{Evaluator, Kind, Node, Scalar, decode, literal};
use crate::runtime_bounds::contracts::NodeObservations;
use serde_json::Value;

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn observation(
        &self,
        node: &Node,
        legacy: &str,
        role: fn(&NodeObservations) -> &str,
    ) -> Option<&'a Value> {
        let extensions = self.facts.body.function.extensions.as_ref()?;
        let old = extensions.get(legacy);
        if let Some(roles) = self.profile.node_observations.as_ref()
            && let Some(table) = extensions.get(&roles.extension)
        {
            if old.is_some() {
                return None;
            }
            return table.get(&node.id)?.get(role(roles));
        }
        old?.get(&node.id)
    }

    /// Field identities have no legacy encoding. Absence means unknown.
    pub(super) fn field_observation(
        &self,
        node: &Node,
    ) -> Option<&'a serde_json::Map<String, Value>> {
        let table = &self.profile.node_observations.as_ref()?.extension;
        let role = &self.profile.field_patterns.as_ref()?.fields;
        let extensions = self.facts.body.function.extensions.as_ref()?;
        extensions.get(table)?.get(&node.id)?.get(role)?.as_object()
    }

    pub(super) fn pattern_constant(&self, node: &Node, kind: Kind) -> Option<Scalar> {
        let roles = self.profile.node_observations.as_ref();
        let extensions = self.facts.body.function.extensions.as_ref();
        let table = roles.and_then(|o| extensions?.get(&o.extension));
        let observed = table.and_then(|t| t.get(&node.id)?.get(&roles?.pattern_literal));
        if self.facts.reference(node).is_some() {
            if observed.is_some() {
                return None;
            }
            return self.named(node, kind);
        }
        if table.is_none() {
            return literal(node, kind);
        }
        if node.value.is_some() {
            return None;
        }
        let value = serde_json::from_value(observed?.clone()).ok()?;
        decode(&value, kind)
    }
}

#[cfg(test)]
pub(super) fn roles() -> NodeObservations {
    NodeObservations {
        extension: "example:node-data".into(),
        pattern_literal: "value".into(),
        binary_literal: "binary".into(),
        type_layout: "layout".into(),
    }
}
