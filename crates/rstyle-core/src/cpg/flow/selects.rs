//! Recover each possible communication and the destinations of selected
//! receives. Only explicit availability facts establish intrinsic readiness.
//! Other channels may change concurrently.

use super::{Derived, channels::operands};
use crate::cpg::model::{Function, Node, NodeKind};
use crate::cpg::tree::{Body, Tables};
use crate::runtime_bounds::contracts::{CommunicationRoles, CommunicationRule};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Selection {
    pub when_none: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    pub cases: BTreeMap<String, Communication>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Communication {
    pub node: String,
    pub channel: String,
    pub readiness: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_value: Option<String>,
    /// Destination of each receive result, in component order (value, then ok).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub receive_targets: Vec<String>,
}

fn communication<'a>(
    body: &Body<'a>,
    arm: &Node,
    roles: &CommunicationRoles,
) -> Option<(&'a Node, Vec<String>)> {
    let header = body.child(arm, 1).ok()?;
    if header.original_kind != roles.select_header {
        return None;
    }
    let mut stmt = body.child(header, 0).ok()?;
    if stmt.kind == NodeKind::ExpressionStatement {
        stmt = body.child(stmt, 0).ok()?;
    }
    if matches!(stmt.kind, NodeKind::Assignment | NodeKind::LocalDeclaration) {
        let lhs = body.child(stmt, 0).ok()?;
        let receive = body.child(stmt, 1).ok()?;
        if receive.operator.as_deref() != Some(roles.receive.as_str()) {
            return None;
        }
        let targets = if matches!(lhs.kind, NodeKind::Tuple | NodeKind::PatternTuple) {
            lhs.children.clone()
        } else {
            vec![lhs.id.clone()]
        };
        return Some((receive, targets));
    }
    Some((stmt, Vec::new()))
}

fn fallback(cases: &BTreeMap<String, Communication>, has_default: bool) -> &'static str {
    if cases.values().any(|c| c.readiness == "ready") {
        "impossible"
    } else if has_default {
        "default"
    } else if cases.values().all(|c| c.readiness == "disabled") {
        "permanent_block"
    } else {
        "suspend"
    }
}

fn readiness(
    roles: &CommunicationRoles,
    fact: Option<&str>,
    reachable: bool,
) -> Option<&'static str> {
    match (fact, reachable) {
        (Some(kind), true) if kind == roles.ready_buffered_send => Some("ready"),
        (Some(kind), false)
            if roles
                .disabled_channels
                .iter()
                .any(|disabled| disabled == kind) =>
        {
            Some("disabled")
        }
        (None, true) => Some("depends_on_channel"),
        _ => None,
    }
}

fn decision(
    body: &Body<'_>,
    node: &Node,
    roles: &CommunicationRoles,
    reached: &HashSet<&str>,
) -> Option<Selection> {
    let availability = body
        .function
        .extensions
        .as_ref()
        .and_then(|e| e.get(&roles.channel_availability));
    let mut default = None;
    let mut cases = BTreeMap::new();
    for id in node.children.iter().skip(1) {
        let arm = body.node(id).ok()?;
        let pattern = body.child(arm, 0).ok()?;
        if pattern.original_kind == roles.implicit_pattern {
            continue;
        }
        if pattern.original_kind == roles.default_pattern {
            default = Some(arm.id.clone());
            continue;
        }
        let (comm, receive_targets) = communication(body, arm, roles)?;
        let (channel, sent_value) = operands(roles, comm)?;
        let fact = availability
            .and_then(|v| v.get(&comm.id))
            .and_then(|v| v.as_str());
        let readiness = readiness(roles, fact, reached.contains(comm.id.as_str()))?;
        cases.insert(
            arm.id.clone(),
            Communication {
                node: comm.id.clone(),
                channel: channel.to_owned(),
                readiness: readiness.into(),
                sent_value: sent_value.map(str::to_owned),
                receive_targets,
            },
        );
    }
    let when_none = fallback(&cases, default.is_some());
    Some(Selection {
        when_none: when_none.into(),
        default,
        cases,
    })
}

pub(crate) fn attach(tables: &Tables<'_>, function: &Function, derived: &mut Derived) {
    let Some(profile) = tables.flow_profile() else {
        return;
    };
    let roles = &profile.communication;
    if !roles.rules.contains(&CommunicationRule::BlockingSelection) {
        return;
    }
    let heads: Vec<_> = function
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Match && n.original_kind == roles.select_statement)
        .collect();
    if heads.is_empty() {
        return;
    }
    let Ok(body) = Body::new(function) else {
        return;
    };
    super::each_reached(function, derived, |_, reached, own| {
        for head in &heads {
            let Some(header) = head.children.first() else {
                continue;
            };
            if reached.contains(header.as_str())
                && let Some(row) = decision(&body, head, roles, &reached)
            {
                own.select_cases.insert(header.clone(), row);
            }
        }
    });
}
