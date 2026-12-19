//! Candidate field stores are restricted to paths leading to a load. The
//! Datalog join checks that both bases can denote the same object.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rstyle_core::cpg::model::{AccessMode, Function, Node, NodeKind, PlaceMode, Step, TypeKind};
use rstyle_core::cpg::tree::Tables;

use crate::emit::{Arg, Emitter, Rel};
use crate::emit_cfg::graphs;

#[derive(Default)]
pub(super) struct Fields<'a> {
    projections: BTreeMap<&'a str, (&'a str, Cow<'a, str>)>,
    stores: HashMap<&'a str, &'a str>,
}

impl<'a> Fields<'a> {
    pub(super) fn emit(
        emitter: &mut Emitter,
        owner: Arg<'_>,
        function: &'a Function,
        tables: &Tables<'_>,
    ) {
        let mut fields = Self::default();
        for node in &function.nodes {
            fields.observe(emitter, owner, node);
        }
        fields.emit_loads(emitter, owner, (function, tables));
    }

    fn observe(&mut self, emitter: &mut Emitter, owner: Arg<'_>, node: &'a Node) {
        match (node.kind, node.children.first()) {
            (NodeKind::FieldAccess, Some(base)) => {
                let name = member(node);
                emitter.row(
                    Rel::ValueField,
                    &[owner, Arg::Str(&node.id), Arg::Str(base), Arg::Str(&name)],
                );
                self.projections.insert(&node.id, (base, name));
            }
            (NodeKind::Assignment | NodeKind::CompoundAssignment, Some(target)) => {
                self.stores.insert(&node.id, target);
            }
            (NodeKind::RecordConstruction, _) => emit_members(emitter, owner, node),
            _ => {}
        }
    }

    fn emit_loads(
        mut self,
        emitter: &mut Emitter,
        owner: Arg<'_>,
        (function, tables): (&'a Function, &Tables<'_>),
    ) {
        if self.projections.is_empty() {
            return;
        }
        self.stores
            .retain(|_, field| self.projections.contains_key(field));
        let targets: HashSet<_> = self.stores.values().copied().collect();
        let names: HashSet<_> = targets
            .iter()
            .map(|t| self.projections[t].1.as_ref())
            .collect();
        let paths = if targets.is_empty() {
            Paths::default()
        } else {
            Paths::new(function, tables)
        };

        for (&read, (base, name)) in &self.projections {
            if targets.contains(read) || name.is_empty() {
                continue;
            }
            let sources = if names.contains(name.as_ref()) {
                paths.sources(&self, (read, base, name))
            } else {
                BTreeSet::from([None])
            };
            for source in sources {
                if let Some(write) = source {
                    emitter.row(
                        Rel::ValueFieldFlow,
                        &[owner, Arg::Str(write), Arg::Str(read)],
                    );
                } else {
                    emitter.row(Rel::ValueInitial, &[owner, Arg::Str(read)]);
                }
            }
        }
    }
}

fn member(node: &Node) -> Cow<'_, str> {
    if let Some(name) = &node.member {
        return Cow::Borrowed(name);
    }
    node.member_index
        .map(|idx| Cow::Owned(idx.to_string()))
        .unwrap_or_default()
}

fn emit_members(emitter: &mut Emitter, owner: Arg<'_>, node: &Node) {
    let Some(names) = &node.members else {
        return;
    };
    // Struct updates append a base expression after the explicit initializers.
    let fields = names.iter().zip(&node.children);
    for (name, value) in fields.filter(|(name, _)| !name.is_empty()) {
        emitter.row(
            Rel::ValueMember,
            &[owner, Arg::Str(&node.id), Arg::Str(name), Arg::Str(value)],
        );
    }
}

#[derive(Default)]
struct Paths<'a> {
    predecessors: HashMap<&'a str, Vec<&'a str>>,
    symbols: HashMap<&'a str, &'a str>,
    rebindings: HashSet<&'a str>,
    local_stores: HashSet<&'a str>,
    records: HashSet<&'a str>,
}

impl<'a> Paths<'a> {
    fn new(function: &'a Function, tables: &Tables<'_>) -> Self {
        let mut predecessors: HashMap<&str, Vec<&str>> = HashMap::new();
        for edge in graphs(&function.cfg).flat_map(|graph| graph.edges) {
            predecessors
                .entry(&edge.target)
                .or_default()
                .push(&edge.source);
        }
        let symbols = function
            .accesses
            .iter()
            .map(|a| (a.node.as_str(), a.symbol.as_str()))
            .collect();
        let rebindings = function
            .accesses
            .iter()
            .filter(|a| a.mode == AccessMode::Write)
            .map(|a| a.node.as_str())
            .collect();
        let local_stores = function
            .places
            .iter()
            .filter(|p| p.mode == PlaceMode::Value && p.escapes == Some(false))
            .filter(|p| matches!(p.path.as_slice(), [Step::Field(_)]))
            .map(|p| p.node.as_str())
            .collect();
        let records = function
            .nodes
            .iter()
            .filter(|n| {
                let ty = n.ty.as_deref().and_then(|id| tables.ty(id).ok());
                ty.is_some_and(|t| t.kind == TypeKind::Record)
            })
            .map(|n| n.id.as_str())
            .collect();
        Self {
            predecessors,
            symbols,
            rebindings,
            local_stores,
            records,
        }
    }

    // A non-escaping field write directly into a local copy cannot update
    // another binding. A dereference or a later copy can carry the write.
    fn separate(&self, write: &str, read: &str) -> bool {
        self.local_stores.contains(write)
            && self.records.contains(read)
            && self.records.contains(write)
            && self.symbols.contains_key(read)
            && self.symbols.get(write) != self.symbols.get(read)
    }

    // A definite store through the same binding stops the backward walk.
    // Other bases may alias, so their writes cannot kill the previous value.
    fn sources(
        &self,
        fields: &Fields<'a>,
        (read, base, name): (&'a str, &str, &str),
    ) -> BTreeSet<Option<&'a str>> {
        let mut sources = BTreeSet::new();
        let mut pending = vec![(read, true)];
        let mut visited = HashSet::new();
        while let Some((node, unchanged)) = pending.pop() {
            if !visited.insert((node, unchanged)) {
                continue;
            }
            if let Some(&write) = fields.stores.get(node) {
                let (other, field) = &fields.projections[write];
                if field == name && !(unchanged && self.separate(other, base)) {
                    sources.insert(Some(write));
                    if unchanged
                        && self.symbols.contains_key(base)
                        && self.symbols.get(base) == self.symbols.get(other)
                    {
                        continue;
                    }
                }
            }
            let reassigned =
                self.rebindings.contains(node) && self.symbols.get(node) == self.symbols.get(base);
            if let Some(previous) = self.predecessors.get(node) {
                pending.extend(
                    previous
                        .iter()
                        .map(|&prev| (prev, unchanged && !reassigned)),
                );
            } else {
                sources.insert(None);
            }
        }
        sources
    }
}
