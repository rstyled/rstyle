//! Sequential operations on private bounded channels. A blocked operation, a concurrent task,
//! or an escape outside the modeled function ends the walk.
use super::{Node, NodeKind, Scalar, TypeKind, Walk};
use crate::cpg::model::Type;
use std::collections::VecDeque;

pub(super) struct Channel {
    capacity: usize,
    closed: bool,
    queue: VecDeque<Scalar>,
}

impl<'a> Walk<'_, '_, 'a> {
    pub(super) fn channel_element(&self, ty: &Type) -> Option<&'a Type> {
        if ty.kind != TypeKind::Opaque {
            return None;
        }
        self.profile
            .require(super::ScalarRule::ClosableFifoChannels)?;
        let fact = self
            .facts
            .tables
            .extension(&self.profile.channel_types)?
            .get(&ty.id)?;
        let direction = fact.get("direction")?.as_str()?;
        if !self
            .profile
            .channel_directions
            .iter()
            .any(|d| d == direction)
        {
            return None;
        }
        self.facts.type_of(fact.get("element")?.as_str()?)
    }

    pub(super) fn channel_builtin(
        &mut self,
        node: &'a Node,
        op: &str,
        depth: usize,
    ) -> Option<Scalar> {
        let arg = self.child(node, 1)?;
        if op == self.profile.make
            && arg.kind == NodeKind::TypeAnnotation
            && (2..=3).contains(&node.children.len())
        {
            return self.make_channel(node, depth);
        }
        if node.children.len() != 2 {
            return None;
        }
        let Scalar::Channel(slot) = self.value(arg, depth)? else {
            return None;
        };
        if op == self.profile.byte_length || op == self.profile.capacity {
            let len = match slot {
                None => 0,
                Some(s) if op == self.profile.capacity => self.channels.get(s)?.capacity,
                Some(s) => self.channels.get(s)?.queue.len(),
            };
            return Some(Scalar::Int(len as i128));
        }
        if op != self.profile.close || self.write_at != Some(node.id.as_str()) {
            return None;
        }
        let c = self.channels.get_mut(slot?)?;
        if c.closed {
            return None;
        }
        c.closed = true;
        Some(Scalar::Nil)
    }

    fn make_channel(&mut self, node: &'a Node, depth: usize) -> Option<Scalar> {
        let capacity = if node.children.len() == 3 {
            self.index(self.child(node, 2)?, depth)?
        } else {
            0
        };
        if capacity > super::storage::MAX_ITEMS || self.channels.len() >= super::storage::MAX_ITEMS
        {
            return None;
        }
        let slot = self.channels.len();
        self.channels.push(Channel {
            capacity,
            closed: false,
            queue: VecDeque::new(),
        });
        Some(Scalar::Channel(Some(slot)))
    }

    pub(super) fn channel_range(
        &mut self,
        node: &'a Node,
        slot: usize,
        depth: usize,
    ) -> Option<()> {
        let bind = self.child(node, 0)?;
        let body = self.child(node, 2)?;
        if !self.channels.get(slot)?.closed || !self.range_body(body, depth)? {
            return None;
        }
        let symbol = match bind.kind {
            NodeKind::PatternBinding => Some(self.binding(bind)?),
            NodeKind::PatternWildcard => None,
            _ => return None,
        };
        while let Some(item) = self.channels.get_mut(slot)?.queue.pop_front() {
            let binding = match symbol {
                Some(s) => Some((s, self.for_storage(bind, item)?)),
                None => None,
            };
            self.channel_step(binding, body, depth)?;
        }
        Some(())
    }

    fn channel_step(
        &mut self,
        binding: Option<(&'a str, Scalar)>,
        body: &'a Node,
        depth: usize,
    ) -> Option<()> {
        if let Some((symbol, value)) = binding {
            self.store(symbol, value)?;
        }
        self.repeated(|walk| walk.statement(body, depth + 1))
    }

    fn range_body(&mut self, node: &Node, depth: usize) -> Option<bool> {
        self.enter(node, depth)?;
        // Each declared iteration variable has fresh addressable storage.
        // Stop before its address or a closure could retain a prior instance.
        if matches!(node.kind, NodeKind::Reference | NodeKind::Closure)
            || node.extension.as_deref().is_some_and(|key| {
                key == self.profile.method_value || key == self.profile.slice_expression
            })
        {
            return Some(false);
        }
        for id in &node.children {
            if !self.range_body(self.facts.body.node(id).ok()?, depth + 1)? {
                return Some(false);
            }
        }
        Some(true)
    }

    pub(super) fn send(&mut self, node: &'a Node, depth: usize) -> Option<()> {
        let source = self.child(node, 0)?;
        let Scalar::Channel(Some(slot)) = self.value(source, depth)? else {
            return None;
        };
        let value = self.value(self.child(node, 1)?, depth)?;
        let channel = self.channels.get_mut(slot)?;
        if channel.closed || channel.capacity <= channel.queue.len() {
            return None;
        }
        channel.queue.push_back(value);
        Some(())
    }

    pub(super) fn receive(&mut self, node: &'a Node, depth: usize) -> Option<(Scalar, bool)> {
        let ch = self.child(node, 0)?;
        let Scalar::Channel(Some(slot)) = self.value(ch, depth)? else {
            return None;
        };
        let channel = self.channels.get_mut(slot)?;
        if let Some(v) = channel.queue.pop_front() {
            return Some((v, true));
        }
        if !channel.closed {
            return None;
        }
        Some((self.zero(self.channel_element(self.facts.ty(ch)?)?)?, false))
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{node, with_walk};
    use super::{NodeKind, Scalar};

    const SOURCE: &str = crate::cpg::test_captures::SCALARS;

    #[test]
    fn closing_needs_a_single_channel_argument_and_a_sequenced_write() {
        with_walk(SOURCE, "drain", |walk| {
            let close = &walk.profile.close;
            let make_call = node(walk, NodeKind::Call, 0);
            let close_call = node(walk, NodeKind::Call, 1);
            assert_eq!(walk.channel_builtin(make_call, close, 0), None);
            walk.statement(node(walk, NodeKind::LocalDeclaration, 0), 0)
                .unwrap();
            assert_eq!(walk.channel_builtin(close_call, close, 0), None);
            assert!(!walk.channels[0].closed);
            walk.call_statement(close_call, 0).unwrap();
            assert!(walk.channels[0].closed);
        });
        with_walk(SOURCE, "mapAlias", |walk| {
            walk.statement(node(walk, NodeKind::LocalDeclaration, 0), 0)
                .unwrap();
            let call = node(walk, NodeKind::Call, 0);
            let arg = walk.child(call, 1).unwrap();
            assert_eq!(walk.value(arg, 0), Some(Scalar::Int(3)));
            assert_eq!(walk.channel_builtin(call, &walk.profile.close, 0), None);
        });
    }

    #[test]
    fn unfamiliar_channel_directions_require_a_matching_profile() {
        let mut doc: crate::cpg::model::Document = serde_json::from_str(SOURCE).unwrap();
        let key = &crate::cpg::test_captures::scalars().channel_types;
        let types = &mut doc.unit.as_mut().unwrap().extensions.as_mut().unwrap()[key];
        for entry in types.as_object_mut().unwrap().values_mut() {
            entry["direction"] = serde_json::json!("duplex");
        }
        super::super::test_support::with_document(&doc, "drain", |walk| {
            let channel = walk
                .facts
                .ty(node(walk, NodeKind::TypeAnnotation, 0))
                .unwrap();
            assert!(walk.channel_element(channel).is_none());
            let mut profile = walk.profile.clone();
            profile.channel_directions = vec!["duplex".into()];
            let changed = super::Walk::new(walk.facts, &profile, 2048);
            let element = changed.channel_element(channel).unwrap();
            assert_eq!(element.id, walk.facts.body.function.signature.result);
        });
    }
}
