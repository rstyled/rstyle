//! Scope cleanup is a synthetic call with a real static target. Reuse the
//! ordinary call evaluation and access walkers after inserting the subtrees.

use super::{Builder, Method, Release};
use serde_json::{Value, json};
use std::collections::HashMap;

struct Types {
    owner: String,
    receiver: String,
    callee: String,
    result: String,
    definition: String,
}

struct Site {
    anchor: String,
    span: Value,
    symbol: String,
    returning: bool,
}

/// Resolve every site before altering the graph. The ID stem is derived from
/// the unique binding in this function, independent of its cleanup order.
fn sites(builder: &Builder<'_, '_>, releases: Vec<Release>) -> Option<Vec<Site>> {
    let nodes: HashMap<_, _> = builder
        .nodes
        .iter()
        .filter_map(|node| Some((node["id"].as_str()?, node)))
        .collect();
    if nodes.len() != builder.nodes.len() {
        return None;
    }
    let mut sites = Vec::new();
    for release in releases {
        let anchor = builder.id(release.site);
        let node = nodes.get(anchor.as_str())?;
        let kind = if release.returning { "return" } else { "block" };
        if node["kind"] != kind || release.returning && !node["children"].as_array()?.is_empty() {
            return None;
        }
        sites.push(Site {
            anchor,
            span: node.get("span")?.clone(),
            symbol: builder.symbol_id(release.binding),
            returning: release.returning,
        });
    }
    Some(sites)
}

impl Site {
    fn node(&self, id: &str, shape: (&str, &str), children: &[&str]) -> Value {
        let (kind, original) = shape;
        json!({
            "id":id, "kind":kind, "original_kind":original, "children":children,
            "synthetic":true,
            "provenance":{"origin":"desugaring", "construct":"scope", "call_site":self.span}
        })
    }

    fn identifier(&self, id: &str, original: &str, ty: &str) -> Value {
        let mut node = self.node(id, ("identifier", original), &[]);
        node["type"] = json!(ty);
        node
    }

    fn subtree(&self, types: &Types) -> Call {
        let call = format!("{}.cleanup.{}", self.anchor, self.symbol);
        let callee = format!("{call}.callee");
        let value = format!("{call}.value");
        let method = self.identifier(&callee, "scope_callee", &types.callee);
        let mut read = self.identifier(&value, "scope_owner", &types.owner);
        // The language borrows the value at scope exit. An explicit mutable
        // reference to the immutable source binding would be a different operation.
        read["adjustments"] = json!([{
            "kind":"auto_ref", "mode":"exclusive", "target":types.receiver
        }]);
        let mut invoke = self.node(&call, ("call", "scope_call"), &[&callee, &value]);
        invoke["type"] = json!(types.result);
        let mut nodes = vec![method, read, invoke];
        let child = if self.returning {
            call.clone()
        } else {
            let stmt = format!("{call}.statement");
            let statement = ("expression_statement", "scope_statement");
            nodes.push(self.node(&stmt, statement, &[&call]));
            stmt
        };
        let target = json!({"kind":"definition", "id":types.definition});
        let refs = [
            json!({"node":callee, "status":"resolved", "target":target}),
            json!({"node":value, "status":"resolved", "target":{"kind":"symbol", "id":self.symbol}}),
            json!({"node":call, "status":"resolved", "target":target, "dispatch":"static"}),
        ];
        Call { child, nodes, refs }
    }
}

struct Call {
    child: String,
    nodes: Vec<Value>,
    refs: [Value; 3],
}

#[derive(Default)]
struct Additions {
    children: HashMap<String, Vec<Value>>,
    nodes: Vec<Value>,
    refs: Vec<Value>,
}

fn subtrees(sites: Vec<Site>, types: &Types) -> Additions {
    let mut extra = Additions::default();
    for site in sites {
        let call = site.subtree(types);
        extra
            .children
            .entry(site.anchor)
            .or_default()
            .push(call.child.into());
        extra.nodes.extend(call.nodes);
        extra.refs.extend(call.refs);
    }
    extra
}

impl Additions {
    fn attach(self, builder: &mut Builder<'_, '_>) {
        for node in &mut builder.nodes {
            let Some(id) = node["id"].as_str() else {
                continue;
            };
            let Some(extra) = self.children.get(id) else {
                continue;
            };
            if let Some(list) = node["children"].as_array_mut() {
                list.extend_from_slice(extra);
            }
        }
        builder.nodes.extend(self.nodes);
        builder.refs.extend(self.refs);
    }
}

pub(super) fn append<'tcx>(
    builder: &mut Builder<'_, 'tcx>,
    method: Method<'tcx>,
    releases: Vec<Release>,
) {
    let Some(sites) = sites(builder, releases) else {
        return;
    };
    let ids = [
        method.owner,
        method.receiver,
        method.callable,
        builder.tcx.types.unit,
    ];
    let [owner, receiver, callee, result] = ids.map(|ty| builder.unit.ty(ty));
    let types = Types {
        owner,
        receiver,
        callee,
        result,
        definition: builder.unit.definition(method.target),
    };
    subtrees(sites, &types).attach(builder);
}
