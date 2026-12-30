//! How the graph names a value that the program does not name. Its symbol has the
//! node of the expression that makes the value, and the scope of the node whose end
//! releases it. No reference spells such a symbol, so its use is recorded beside
//! them.

use super::{Builder, Root, Temporary};
use serde_json::{Value as Json, json};
use std::collections::HashMap;

/// The symbols of the unnamed values, and the values as roots for the releases.
pub(super) fn resolve<'tcx>(
    builder: &Builder<'_, 'tcx>,
    temporaries: &[Temporary],
) -> Option<(Vec<Json>, Vec<Root<'tcx>>)> {
    let nodes: HashMap<_, _> = builder
        .nodes
        .iter()
        .filter_map(|node| Some((node["id"].as_str()?, node)))
        .collect();
    temporaries
        .iter()
        .map(|kept| {
            let node = builder.id(kept.id);
            let name = nodes.get(node.as_str())?.get("type")?;
            let ty = builder.typeck.node_type_opt(kept.id)?;
            builder.known(ty, name).then_some(())?;
            let symbol = builder.symbol_id(kept.id);
            let record = json!({
                "id":symbol, "name":"_", "kind":"local", "scope":builder.id(kept.end),
                "mutable":false, "node":node, "type":name
            });
            let id = kept.id;
            Some((record, Root { id, symbol, ty }))
        })
        .collect()
}

/// A value that is only thrown away has no use.
pub(super) fn record(builder: &mut Builder<'_, '_>, temporaries: &[Temporary], symbols: Vec<Json>) {
    let uses = temporaries.iter().filter_map(|kept| {
        let user = builder.id(kept.user?);
        Some((user, builder.symbol_id(kept.id)))
    });
    let uses: Vec<_> = uses.collect();
    builder.reads.extend(uses);
    builder.symbols.extend(symbols);
}
