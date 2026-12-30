//! Conditional initialization states for direct scalar reads in closed, acyclic flows.
//! The declaration write is always retained in ordinary reaching definitions.
//! Whether it stored a value depends on a producer contract and declaration shape.

mod bindings;
mod evidence;
mod shape;
#[cfg(test)]
mod tests;

use super::{Derived, Flow, Standing, Vertex, declared, entries, usable};
use crate::advisory::runtime_bounds::MAX_NODES;
use crate::cpg::model::{Coverage, Function, Status};
use crate::cpg::tree::Tables;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Only writes of a value count. A path can be empty even alongside real writers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub may_be_uninitialized: bool,
    pub writes: BTreeSet<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Read {
    pub symbol: String,
    pub declaration: String,
    pub binding: String,
    pub initializer: Option<String>,
    pub entry: State,
    pub after_binding: State,
    pub before_read: State,
}

struct Local<'a> {
    declaration: &'a str,
    binding: &'a str,
    initializer: Option<&'a str>,
    stores: BTreeSet<&'a str>,
}

#[derive(Default)]
struct Events<'a> {
    locals: BTreeMap<&'a str, Local<'a>>,
    reads: BTreeMap<&'a str, &'a str>,
}

impl Local<'_> {
    /// Walk backwards from the observation until each incoming path encounters
    /// its most recent whole overwrite, declaration, or the frame boundary.
    fn sources<'a>(&self, flow: &Flow<'a>, start: Vertex) -> BTreeSet<&'a str> {
        let mut seen = BTreeSet::new();
        let mut pending = vec![start];
        let mut found = BTreeSet::new();
        while let Some(vertex) = pending.pop() {
            if seen.insert(vertex) {
                let id = flow.id(vertex);
                if vertex == flow.entry() || id == self.binding || self.stores.contains(id) {
                    found.insert(id);
                } else {
                    pending.extend(flow.forward.predecessors[vertex].iter().copied());
                }
            }
        }
        found
    }

    fn state(&self, sources: BTreeSet<&str>) -> Option<State> {
        if sources.is_empty() {
            return None;
        }
        let initializes = |id: &&str| {
            self.stores.contains(*id) || (*id == self.binding && self.initializer.is_some())
        };
        let writes: BTreeSet<String> = sources
            .iter()
            .copied()
            .filter(initializes)
            .map(str::to_owned)
            .collect();
        Some(State {
            may_be_uninitialized: writes.len() < sources.len(),
            writes,
        })
    }

    fn read(&self, flow: &Flow<'_>, id: &str, symbol: &str) -> Option<Read> {
        let binding = flow.vertex(self.binding)?;
        Some(Read {
            symbol: symbol.to_owned(),
            declaration: self.declaration.to_owned(),
            binding: self.binding.to_owned(),
            initializer: self.initializer.map(str::to_owned),
            entry: self.state(self.sources(flow, flow.entry()))?,
            after_binding: self.state(self.sources(flow, binding))?,
            before_read: self.state(self.sources(flow, flow.vertex(id)?))?,
        })
    }
}

fn complete(coverage: &Coverage, f: &Function) -> bool {
    let (layers, caps) = entries(coverage, f);
    declared(layers, "ast") == Some(Status::Supported)
        && declared(layers, "symbol") == Some(Status::Supported)
        && declared(caps, "evaluation-order") == Some(Status::Supported)
        && ["cfg", "place", "ref", "type"]
            .iter()
            .all(|k| usable(declared(layers, k)))
        && ["aliasing", "mutability", "resolution", "types"]
            .iter()
            .all(|k| usable(declared(caps, k)))
}

pub(super) fn inspect(
    (coverage, f): (&Coverage, &Function),
    tables: &Tables<'_>,
    flow: &Flow<'_>,
    derived: &Derived,
) -> Option<BTreeMap<String, Read>> {
    let roles = tables.pure_expressions()?;
    roles.local_initialization.as_ref()?;
    if !roles.local_bindings
        || derived.standing != Standing::Known
        || !complete(coverage, f)
        || f.nodes.len() > MAX_NODES
        || !f.cfg.closures.is_empty()
    {
        return None;
    }
    let events = shape::check(f, tables, roles)?;
    let mut reads = BTreeMap::new();
    for (id, symbol) in events.reads {
        let local = events.locals.get(symbol)?;
        let result = local.read(flow, id, symbol)?;
        reads.insert(id.to_owned(), result);
    }
    agrees(&reads, derived).then_some(reads)
}

/// A path with no initializer still carries the structural binding write in
/// the ordinary data graph. Cross-check that graph without ever editing it.
fn agrees(reads: &BTreeMap<String, Read>, derived: &Derived) -> bool {
    let Some(data) = derived.data.as_deref() else {
        return false;
    };
    let mut raw = BTreeSet::new();
    for edge in data.iter().filter(|edge| reads.contains_key(&edge.target)) {
        if edge.approximate || !raw.insert((&edge.target, &edge.symbol, &edge.source)) {
            return false;
        }
    }
    let mut expected = BTreeSet::new();
    for (target, read) in reads {
        for writer in &read.before_read.writes {
            expected.insert((target, &read.symbol, writer));
        }
        if read.before_read.may_be_uninitialized {
            expected.insert((target, &read.symbol, &read.binding));
        }
    }
    raw == expected
}
