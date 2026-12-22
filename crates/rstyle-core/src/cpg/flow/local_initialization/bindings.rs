//! Direct scalar storage only. An alias, capture, projection or read/write
//! access makes even an apparently complete set of reaching writers unusable.

use super::{Events, Local, evidence};
use crate::cpg::model::{
    Access, AccessMode, Function, Node, NodeKind, Place, PlaceMode, RefStatus, Symbol, TargetKind,
};
use crate::cpg::tree::Body;
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Bindings<'f> {
    accesses: BTreeMap<&'f str, &'f Access>,
    places: BTreeMap<&'f str, &'f Place>,
    guards: BTreeSet<&'f str>,
    events: Events<'f>,
}

impl<'f> Bindings<'f> {
    pub(super) fn new(f: &'f Function) -> Option<Self> {
        let mut accesses = BTreeMap::new();
        for a in &f.accesses {
            if a.mode == AccessMode::ReadWrite || accesses.insert(a.node.as_str(), a).is_some() {
                return None;
            }
        }
        let mut places = BTreeMap::new();
        let mut ids = BTreeSet::new();
        for p in &f.places {
            if !ids.insert(&p.id) || places.insert(p.node.as_str(), p).is_some() {
                return None;
            }
        }
        Some(Self {
            accesses,
            places,
            guards: BTreeSet::new(),
            events: Events::default(),
        })
    }

    fn access(&mut self, body: &Body<'f>, n: &Node, mode: AccessMode) -> Option<&'f Symbol> {
        let a = self.accesses.remove(n.id.as_str())?;
        let symbol = body.symbol(&a.symbol).ok()?;
        (a.mode == mode && n.children.is_empty() && n.ty == symbol.ty).then_some(symbol)
    }

    fn name(&mut self, body: &Body<'f>, n: &Node, mode: AccessMode) -> Option<&'f Symbol> {
        let symbol = self.access(body, n, mode)?;
        let r = body.reference(&n.id)?;
        let target = r.target.as_ref()?;
        (n.kind == NodeKind::Identifier
            && r.status == RefStatus::Resolved
            && target.kind == TargetKind::Symbol
            && target.id.as_ref()? == &symbol.id
            && evidence::leaf_reference(r)
            && target.operation.is_none()
            && r.dispatch.is_none()
            && r.selected.is_none()
            && r.calls_back.is_none()
            && r.via.is_none()
            && r.closure.is_none()
            && r.signature.is_none()
            && r.arguments.is_none()
            && r.drives.is_none())
        .then_some(symbol)
    }

    pub(super) fn declare(
        &mut self,
        body: &Body<'f>,
        (declaration, binding): (&'f Node, &'f Node),
        initializer: Option<&'f Node>,
    ) -> Option<()> {
        let s = self.access(body, binding, AccessMode::Write)?;
        if s.kind != "local"
            || s.node.as_ref()? != &binding.id
            || binding.kind != NodeKind::PatternBinding
            || binding.binding_mode.as_deref()? != "value"
            || declaration.ty != binding.ty
            || self.events.locals.contains_key(s.id.as_str())
        {
            return None;
        }
        let local = Local {
            declaration: &declaration.id,
            binding: &binding.id,
            initializer: initializer.map(|n| n.id.as_str()),
            stores: BTreeSet::new(),
        };
        self.events.locals.insert(&s.id, local);
        Some(())
    }

    pub(super) fn guard(&mut self, body: &Body<'f>, n: &Node) -> Option<()> {
        let s = self.name(body, n, AccessMode::Read)?;
        // No repeated test of a correlated condition. Both arms remain possible.
        (s.kind == "parameter"
            && !s.mutable
            && s.node.is_none()
            && self.guards.insert(s.id.as_str()))
        .then_some(())
    }

    pub(super) fn store(&mut self, body: &Body<'f>, target: &'f Node) -> Option<()> {
        let s = self.name(body, target, AccessMode::Write)?;
        let p = self.places.remove(target.id.as_str())?;
        if !direct_store(p, s) {
            return None;
        }
        let local = self.events.locals.get_mut(s.id.as_str())?;
        local.stores.insert(&target.id).then_some(())
    }

    pub(super) fn read(&mut self, body: &Body<'f>, n: &'f Node) -> Option<()> {
        let s = self.name(body, n, AccessMode::Read)?;
        self.events.locals.get(s.id.as_str())?;
        self.events.reads.insert(&n.id, &s.id);
        Some(())
    }

    pub(super) fn finish(self, f: &Function) -> Option<Events<'f>> {
        let params = &f.signature.parameters;
        let identifiers = f.nodes.iter().filter(|n| n.kind == NodeKind::Identifier);
        (self.accesses.is_empty()
            && self.places.is_empty()
            && !self.events.reads.is_empty()
            && self.events.locals.len() + params.len() == f.symbols.len()
            && identifiers.count() == f.refs.len())
        .then_some(self.events)
    }
}

fn direct_store(p: &Place, s: &Symbol) -> bool {
    p.access == AccessMode::Write
        && p.mode == PlaceMode::Value
        && p.path.is_empty()
        && p.root.symbol.as_ref() == Some(&s.id)
        && p.root.definition.is_none()
        && p.region.is_none()
        && p.ty == s.ty
        && p.adjustments.is_none()
        && p.escapes == Some(false)
}
