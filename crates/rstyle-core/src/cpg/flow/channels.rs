//! Describe when a reached communication completes and the source of a sent
//! value. A channel's capacity alone does not determine its current occupancy.
use super::{Derived, Flow, channel_buffers};
use crate::cpg::model::{AccessMode, Function, Node, Ref, Type};
use crate::cpg::tree::{Body, Tables};
use crate::runtime_bounds::contracts::{CommunicationRoles, CommunicationRule};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Communication {
    pub operation: String,
    pub channel: String,
    pub element: String,
    pub completion: String,
    pub on_close: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_value_source: Option<String>,
}

/// The first operand identifies the channel. Only sends supply a payload.
pub(super) fn operands<'a>(
    roles: &CommunicationRoles,
    node: &'a Node,
) -> Option<(&'a str, Option<&'a str>)> {
    match (node.operator.as_deref()?, node.children.as_slice()) {
        (op, [channel]) if op == roles.receive => Some((channel, None)),
        (op, [channel, value]) if op == roles.send => Some((channel, Some(value))),
        _ => None,
    }
}

pub(super) fn channel_type<'a>(
    tables: &Tables<'a>,
    roles: &CommunicationRoles,
    ty: &Type,
) -> Option<(&'a str, &'a Type)> {
    let (direction, element) = tables.channel_type(&roles.channel_types, ty)?;
    [
        roles.bidirectional.as_str(),
        &roles.send_only,
        &roles.receive_only,
    ]
    .contains(&direction)
    .then_some((direction, element))
}

struct Frame<'a, 'b> {
    body: Body<'a>,
    roles: &'b CommunicationRoles,
    tables: &'b Tables<'b>,
    reads: HashMap<&'a str, &'a str>,
}

impl Frame<'_, '_> {
    fn fact(&self, name: &str, site: &str) -> Option<&Value> {
        self.body.function.extensions.as_ref()?.get(name)?.get(site)
    }

    fn on_close(&self, send: bool) -> Option<String> {
        let (rule, effect) = if send {
            (CommunicationRule::ClosedSendPanics, "panic")
        } else {
            (
                CommunicationRule::ClosedReceiveDrainsThenZero,
                "buffer_then_zero",
            )
        };
        self.roles.rules.contains(&rule).then(|| effect.into())
    }

    fn event(&self, n: &Node) -> Option<(bool, Communication)> {
        let (ch, val) = operands(self.roles, n)?;
        let send = val.is_some();
        let ty = self
            .tables
            .ty(self.body.node(ch).ok()?.ty.as_deref()?)
            .ok()?;
        let (dir, element) = channel_type(self.tables, self.roles, ty)?;
        let required = if send {
            &self.roles.send_only
        } else {
            &self.roles.receive_only
        };
        if dir != self.roles.bidirectional && dir != required {
            return None;
        }
        let fact = self.fact(&self.roles.channel_operands, &n.id);
        let binding = self.reads.get(ch).copied();
        let saved = fact.filter(|f| f.get("binding").and_then(Value::as_str) == binding);
        let capacity = saved
            .and_then(|r| r.get("capacity"))
            .and_then(Value::as_u64);
        let closed = saved.and_then(|r| r.get("closed")).and_then(Value::as_bool) == Some(true);
        Some((
            closed,
            Communication {
                channel: ch.to_owned(),
                element: element.id.clone(),
                operation: if send { "send" } else { "receive" }.into(),
                sent_value: val.map(str::to_owned),
                queued_value_source: None,
                binding: binding.map(str::to_owned),
                capacity,
                completion: String::new(),
                on_close: self.on_close(send)?,
            },
        ))
    }

    fn completion(
        &self,
        n: &Node,
        ch: (&Communication, bool),
        flow: (&Flow<'_>, &Derived),
    ) -> &'static str {
        let (event, closed) = ch;
        let (graph, own) = flow;
        let availability = self
            .fact(&self.roles.channel_availability, &n.id)
            .and_then(Value::as_str);
        if own.permanent_blocks.contains_key(&n.id)
            && graph
                .vertex(&n.id)
                .is_some_and(|v| graph.edges[v].is_empty())
        {
            return "permanent_block";
        }
        let send = event.sent_value.is_some();
        if closed && !send {
            return "immediate_closed_receive";
        }
        if own
            .panic_paths
            .get(&n.id)
            .is_some_and(|p| p.cause == self.roles.closed_send_cause)
        {
            return "immediate_panic";
        }
        if availability == Some(self.roles.ready_buffered_send.as_str()) && send {
            return channel_buffers::BUFFERED_SEND;
        }
        match (send, event.capacity) {
            (true, Some(0)) => "waiting_receiver_or_closed",
            (false, Some(0)) => "waiting_sender_or_closed",
            (true, _) => "buffer_space_or_waiting_receiver_or_closed",
            (false, _) => "buffered_value_or_waiting_sender_or_closed",
        }
    }
}

pub(crate) fn attach(tables: &Tables<'_>, f: &Function, derived: &mut Derived) {
    let Some(profile) = tables.flow_profile() else {
        return;
    };
    let roles = &profile.communication;
    if !roles.rules.contains(&CommunicationRule::BlockingChannels) {
        return;
    }
    if tables.extension(&roles.channel_types).is_none() {
        return;
    };
    if !f.nodes.iter().any(|n| operands(roles, n).is_some())
        && !f
            .refs
            .iter()
            .any(|r| observed_operation(tables, roles, r).is_some())
    {
        return;
    }
    let Ok(body) = Body::new(f) else { return };
    let frame = Frame {
        body,
        roles,
        tables,
        reads: f
            .accesses
            .iter()
            .filter(|a| a.mode == AccessMode::Read)
            .map(|a| (a.node.as_str(), a.symbol.as_str()))
            .collect(),
    };
    super::each_reached(f, derived, |graph, reached, own| {
        for n in f.nodes.iter().filter(|n| reached.contains(n.id.as_str())) {
            if let Some((closed, mut comm)) = frame.event(n) {
                comm.completion = frame.completion(n, (&comm, closed), (graph, own)).into();
                own.communications.insert(n.id.clone(), comm);
            } else if let Some(row) = observations(&frame, n) {
                own.channel_observations.insert(n.id.clone(), row);
            }
        }
        if roles.rules.contains(&CommunicationRule::FifoDelivery) {
            channel_buffers::attach(f, graph, own);
        }
    });
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Observation {
    pub channel: String,
    pub operation: String,
    pub snapshot: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding: Option<String>,
}

fn observed_operation<'a>(
    tables: &Tables<'a>,
    roles: &CommunicationRoles,
    reference: &Ref,
) -> Option<(&'a str, &'static str)> {
    let op = tables.builtin_operation(reference)?;
    if op == roles.length {
        Some((op, "current_buffered_count"))
    } else if op == roles.capacity {
        Some((op, "fixed_capacity"))
    } else {
        None
    }
}

fn observations(frame: &Frame<'_, '_>, n: &Node) -> Option<Observation> {
    let r = frame.body.reference(&n.id)?;
    let (operation, snapshot) = observed_operation(frame.tables, frame.roles, r)?;
    let [_, channel] = n.children.as_slice() else {
        return None;
    };
    let ty = frame
        .tables
        .ty(frame.body.node(channel).ok()?.ty.as_deref()?)
        .ok()?;
    channel_type(frame.tables, frame.roles, ty)?;
    Some(Observation {
        channel: channel.clone(),
        operation: operation.into(),
        snapshot: snapshot.into(),
        binding: frame.reads.get(channel.as_str()).map(|s| (*s).to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::{Communication, Derived, Tables, attach};
    use crate::cpg::flow::{attach_evaluation_order, attach_select_cases};
    use crate::cpg::model::{Document, Unit};
    use crate::cpg::test_captures::{FLOW, contract};
    use crate::runtime_bounds::contracts::Contracts;

    fn with_rules(rules: &[&str]) -> Contracts {
        let mut profile = contract();
        profile.insert("namespace".into(), "pipe".into());
        let roles = &mut profile.get_mut("flow").unwrap()["communication"];
        if rules.is_empty() {
            roles.as_table_mut().unwrap().remove("rules").unwrap();
        } else {
            roles["rules"] = toml::Value::Array(rules.iter().map(|s| (*s).into()).collect());
        }
        Contracts::parse_all(&[&toml::to_string(&profile).unwrap()]).unwrap()
    }

    #[test]
    fn delivery_requires_separate_close_and_queue_guarantees() {
        let doc: Document = serde_json::from_slice(&zstd::decode_all(FLOW).unwrap()).unwrap();
        let mut unit = doc.unit.unwrap();
        unit.language.name = "pipe".into();
        let rules = [
            "blocking_channels",
            "closed_send_panics",
            "closed_receive_drains_then_zero",
            "fifo_delivery",
        ];
        assert!(buffered(&unit, &with_rules(&[])).is_empty());
        let sends = buffered(&unit, &with_rules(&rules[..2]));
        assert_eq!(sends.len(), 2);
        assert!(sends.iter().all(|e| e.sent_value.is_some()));

        let unordered = buffered(&unit, &with_rules(&rules[..3]));
        assert_eq!(unordered.len(), 4);
        assert!(unordered.iter().all(|e| e.queued_value_source.is_none()));
        let fifo = buffered(&unit, &with_rules(&rules));
        assert_eq!(fifo.len(), 4);
        assert!(fifo[0].sent_value.is_some());
        assert_eq!(fifo[2].queued_value_source, fifo[0].sent_value);
    }

    #[test]
    fn selection_and_operand_order_are_independent_of_channel_spelling() {
        let doc: Document = serde_json::from_slice(&zstd::decode_all(FLOW).unwrap()).unwrap();
        let mut unit = doc.unit.unwrap();
        unit.language.name = "pipe".into();
        let functions = unit.functions.as_ref().unwrap();
        let read = functions.iter().find(|f| f.name == "read").unwrap();
        let choice = functions.iter().find(|f| f.name == "two").unwrap();
        for rule in ["blocking_selection", "lexical_effects"] {
            let contracts = with_rules(&[rule]);
            let tables = Tables::with_contracts(&unit, &contracts).unwrap();
            let mut flow = Derived::default();
            attach_select_cases(&tables, choice, &mut flow);
            attach_evaluation_order(&tables, read, &mut flow);
            assert_eq!(!flow.select_cases.is_empty(), rule == "blocking_selection");
            assert_eq!(
                !flow.evaluation_orders.is_empty(),
                rule == "lexical_effects"
            );
        }
    }

    fn buffered(unit: &Unit, contracts: &Contracts) -> Vec<Communication> {
        let tables = Tables::with_contracts(unit, contracts).unwrap();
        let function = unit
            .functions
            .as_ref()
            .unwrap()
            .iter()
            .find(|f| f.name == "buffered")
            .unwrap();
        let mut flow = Derived::default();
        attach(&tables, function, &mut flow);
        function
            .nodes
            .iter()
            .filter_map(|n| flow.communications.remove(&n.id))
            .collect()
    }

    #[test]
    fn delivery_depends_on_the_registered_namespace_and_its_operator_roles() {
        let doc: Document = serde_json::from_slice(&zstd::decode_all(FLOW).unwrap()).unwrap();
        let mut unit = doc.unit.unwrap();
        let mut profile = contract();
        unit.language.name = "pipe".into();
        profile.insert("namespace".into(), unit.language.name.clone().into());
        let roles = profile
            .get_mut("flow")
            .unwrap()
            .get_mut("communication")
            .unwrap()
            .as_table_mut()
            .unwrap();
        let replacements = [("send", "pipe:put"), ("receive", "pipe:take")].map(|(role, token)| {
            let old = roles.insert(role.into(), token.into()).unwrap();
            (old.as_str().unwrap().to_owned(), token)
        });
        let contracts = Contracts::parse_all(&[&toml::to_string(&profile).unwrap()]).unwrap();
        assert!(buffered(&unit, &contracts).is_empty());

        // Change only the operation spelling. Node identities, accesses and flow are unchanged.
        let function = unit
            .functions
            .as_mut()
            .unwrap()
            .iter_mut()
            .find(|f| f.name == "buffered")
            .unwrap();
        for op in function
            .nodes
            .iter_mut()
            .filter_map(|n| n.operator.as_mut())
        {
            let (_, token) = replacements
                .iter()
                .find(|(old, _)| old == op.as_str())
                .expect("buffered fixture contains only send and receive operators");
            *op = (*token).into();
        }
        let ordered = buffered(&unit, &contracts);
        assert_eq!(ordered.len(), 4);
        for i in 0..2 {
            assert!(ordered[i].sent_value.is_some());
            assert_eq!(ordered[i + 2].queued_value_source, ordered[i].sent_value);
        }
        unit.language.name = "unregistered".into();
        assert!(buffered(&unit, &contracts).is_empty());
    }
}
