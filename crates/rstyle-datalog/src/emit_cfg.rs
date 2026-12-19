//! A closure is created in its enclosing graph. Only its own graph executes its body.

use std::collections::HashSet;

use rstyle_core::cpg::model::{Cfg, CfgEdge, Exit};

use crate::emit::{Arg, EmitLayers, Emitter, Rel};

pub(crate) struct Graph<'a> {
    entry: &'a str,
    exits: &'a [Exit],
    pub(crate) edges: &'a [CfgEdge],
}

/// The CPG lists all closure graphs on the function, including nested closures.
pub(crate) fn graphs(cfg: &Cfg) -> impl Iterator<Item = Graph<'_>> {
    let outer = Graph {
        entry: &cfg.entry,
        exits: &cfg.exits,
        edges: &cfg.edges,
    };
    let bodies = cfg.closures.iter().map(|body| Graph {
        entry: &body.entry,
        exits: &body.exits,
        edges: &body.edges,
    });
    std::iter::once(outer).chain(bodies)
}

pub(crate) fn emit_graphs(emitter: &mut Emitter, fn_id: &str, cfg: &Cfg, layers: EmitLayers) {
    for graph in graphs(cfg) {
        if layers.has(EmitLayers::CFG) {
            emit_edges_and_exits(emitter, fn_id, &graph);
        }
        if layers.has(EmitLayers::FLOW_MEMBERS) {
            emit_members(emitter, fn_id, &graph);
        }
    }
}

fn emit_members(emitter: &mut Emitter, fn_id: &str, graph: &Graph<'_>) {
    let owner = Arg::Str(fn_id);
    let entry = Arg::Str(graph.entry);
    let exits = graph.exits.iter().map(|exit| exit.id.as_str());
    let endpoints = graph
        .edges
        .iter()
        .flat_map(|edge| [edge.source.as_str(), edge.target.as_str()]);
    let vertices = std::iter::once(graph.entry).chain(exits).chain(endpoints);
    let mut seen = HashSet::new();
    for node in vertices.filter(|node| seen.insert(*node)) {
        emitter.row(Rel::FlowMember, &[owner, entry, Arg::Str(node)]);
    }
}

fn emit_edges_and_exits(emitter: &mut Emitter, fn_id: &str, graph: &Graph<'_>) {
    for edge in graph.edges {
        emitter.row(
            Rel::CfgEdge,
            &[
                Arg::Str(fn_id),
                Arg::Str(&edge.source),
                Arg::Str(&edge.target),
                Arg::Str(&edge.kind),
                Arg::Str(edge.loop_role.as_deref().unwrap_or("")),
            ],
        );
    }

    for exit in graph.exits {
        emitter.row(
            Rel::CfgExit,
            &[Arg::Str(fn_id), Arg::Str(&exit.id), Arg::Str(&exit.kind)],
        );
    }
}
