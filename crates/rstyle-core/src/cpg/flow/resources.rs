//! The last declared write to each independent resource on a straight normal path.
//! This says nothing about other effects or the values left in these resources.

use super::{Derived, Standing};
use crate::cpg::model::{Function, NodeKind, Origin};
use crate::cpg::tree::{Body, Tables};
use crate::runtime_bounds::contracts::ResourceProfile;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResourceExit {
    pub exit: String,
    /// All participating sites in execution order, including empty write sets.
    pub sites: Vec<String>,
    pub last_writes: BTreeMap<String, Writer>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Writer {
    pub node: String,
    pub implicit: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Writes<'a> {
    #[serde(borrow)]
    implicit: Vec<&'a str>,
    #[serde(borrow)]
    explicit: Vec<&'a str>,
}

impl ResourceExit {
    fn apply(&mut self, id: &str, row: &Value) -> Option<()> {
        let writes = Writes::deserialize(row).ok()?;
        let mut distinct = BTreeSet::new();
        for (implicit, names) in [(true, writes.implicit), (false, writes.explicit)] {
            for name in names {
                if name.is_empty() || !distinct.insert(name) {
                    return None;
                }
                let writer = Writer {
                    node: id.to_owned(),
                    implicit,
                };
                self.last_writes.insert(name.to_owned(), writer);
            }
        }
        self.sites.push(id.to_owned());
        Some(())
    }
}

// Accept just a complete linear chain. A missing fact at any opaque operation
// invalidates the entire summary, including writes observed before the gap.
fn path<'a>(function: &'a Function, derived: &'a Derived) -> Option<(&'a str, Vec<&'a str>)> {
    let cfg = &function.cfg;
    let [exit] = cfg.exits.as_slice() else {
        return None;
    };
    if derived.standing != Standing::Known
        || exit.kind != "normal"
        || !cfg.closures.is_empty()
        || cfg.edges.len() != function.nodes.len() + 1
        || cfg
            .edges
            .iter()
            .any(|edge| edge.kind != "normal" || edge.loop_role.is_some())
    {
        return None;
    }
    let mut cursor = &cfg.entry;
    let mut chain = Vec::with_capacity(function.nodes.len());
    for _ in &cfg.edges {
        let next = derived.post_dominators.get(cursor)?;
        // The dominator tree omits the entry as an immediate parent.
        let parent = (cursor != &cfg.entry).then_some(cursor);
        if derived.dominators.get(next) != parent {
            return None;
        }
        if next == &exit.id {
            return (chain.len() == function.nodes.len()).then_some((&exit.id, chain));
        }
        chain.push(next.as_str());
        cursor = next;
    }
    None
}

fn summarize(
    profile: &ResourceProfile,
    function: &Function,
    derived: &Derived,
) -> Option<ResourceExit> {
    let rows = function
        .extensions
        .as_ref()?
        .get(&profile.extension)?
        .as_object()?;
    if !rows.values().any(|v| v.get(&profile.writes).is_some()) {
        return None;
    }
    let (exit, chain) = path(function, derived)?;
    let body = Body::new(function).ok()?;
    let mut summary = ResourceExit {
        exit: exit.to_owned(),
        sites: Vec::new(),
        last_writes: BTreeMap::new(),
    };
    for id in chain {
        let node = body.node(id).ok()?;
        if node.synthetic || node.provenance.origin != Origin::Source {
            return None;
        }
        match node.kind {
            NodeKind::Block | NodeKind::ExpressionStatement => {}
            NodeKind::Unsupported if node.children.is_empty() => {
                let row = rows.get(id)?.as_object()?;
                if row.len() != 1 {
                    return None;
                }
                summary.apply(id, row.get(&profile.writes)?)?;
            }
            _ => return None,
        }
    }
    (summary.sites.len() == rows.len()).then_some(summary)
}

pub(crate) fn attach(tables: &Tables<'_>, function: &Function, derived: &mut Derived) {
    if let Some(profile) = tables.resource_profile() {
        derived.resource_exit = summarize(profile, function, derived);
    }
}
