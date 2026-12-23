//! Scope cleanup is a synthetic call with a real static target. Reuse the
//! ordinary call evaluation and access walkers after inserting the subtrees.

use super::{Builder, Exit, Method, Release};
use rustc_abi::FieldIdx;
use serde_json::{Value, json};
use std::collections::HashMap;

struct Types {
    owner: String,
    receiver: String,
    callee: String,
    result: String,
    definition: String,
}

/// The field that an assignment writes, as its target names it.
struct Part {
    whole: String,
    member: Value,
    index: Value,
}

struct Site {
    anchor: String,
    span: Value,
    symbol: String,
    part: Option<Part>,
    exit: Exit,
}

impl Exit {
    /// The kind of the node that a call is attached to, and its written children.
    fn anchor(self) -> (&'static str, Option<usize>) {
        match self {
            Exit::Block => ("block", None),
            Exit::Return => ("return", Some(0)),
            Exit::Assignment => ("assignment", Some(2)),
        }
    }
}

/// A field is only released where its written target is at hand to copy.
fn part(nodes: &HashMap<&str, &Value>, anchor: &Value, field: FieldIdx) -> Option<Part> {
    let target = nodes.get(anchor["children"][0].as_str()?)?;
    let base = nodes.get(target["children"][0].as_str()?)?;
    let index = target.get("member_index")?;
    (target["kind"] == "field_access" && *index == field.as_u32()).then_some(())?;
    Some(Part {
        whole: base["type"].as_str()?.to_owned(),
        member: target.get("member")?.clone(),
        index: index.clone(),
    })
}

/// Resolve every site before altering the graph. The ID stem is derived from
/// the unique binding in this function, independent of its cleanup order. Each
/// block, return and assignment releases a binding at most once.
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
        let (kind, written) = release.exit.anchor();
        let children = node["children"].as_array()?.len();
        if node["kind"] != kind || written.is_some_and(|count| count != children) {
            return None;
        }
        let part = match release.holder.field {
            Some(field) => Some(part(&nodes, node, field)?),
            None => None,
        };
        sites.push(Site {
            anchor,
            span: node.get("span")?.clone(),
            symbol: builder.symbol_id(release.holder.binding),
            part,
            exit: release.exit,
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

    /// The released place, with the node that names its binding.
    fn receiver(&self, id: &str, types: &Types) -> (String, Vec<Value>) {
        let (name, mut nodes) = match &self.part {
            None => (
                id.to_owned(),
                vec![self.identifier(id, "scope_owner", &types.owner)],
            ),
            Some(part) => {
                let base = format!("{id}.base");
                let whole = self.identifier(&base, "scope_base", &part.whole);
                let mut field = self.node(id, ("field_access", "scope_owner"), &[&base]);
                field["type"] = json!(types.owner);
                field["member"] = part.member.clone();
                field["member_index"] = part.index.clone();
                (base, vec![whole, field])
            }
        };
        // The language borrows the value to drop it. An explicit mutable
        // reference to the immutable source binding would be a different operation.
        if let Some(owner) = nodes.last_mut() {
            owner["adjustments"] = json!([{
                "kind":"auto_ref", "mode":"exclusive", "target":types.receiver
            }]);
        }
        (name, nodes)
    }

    fn subtree(&self, types: &Types) -> Call {
        let call = format!("{}.cleanup.{}", self.anchor, self.symbol);
        let callee = format!("{call}.callee");
        let value = format!("{call}.value");
        let mut nodes = vec![self.identifier(&callee, "scope_callee", &types.callee)];
        let (name, receiver) = self.receiver(&value, types);
        nodes.extend(receiver);
        let mut invoke = self.node(&call, ("call", "scope_call"), &[&callee, &value]);
        invoke["type"] = json!(types.result);
        nodes.push(invoke);
        let child = if self.exit == Exit::Block {
            let stmt = format!("{call}.statement");
            let statement = ("expression_statement", "scope_statement");
            nodes.push(self.node(&stmt, statement, &[&call]));
            stmt
        } else {
            call.clone()
        };
        let target = json!({"kind":"definition", "id":types.definition});
        let refs = [
            json!({"node":callee, "status":"resolved", "target":target}),
            json!({"node":name, "status":"resolved", "target":{"kind":"symbol", "id":self.symbol}}),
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
    /// Generated calls follow the children a program writes: those of a scope its last
    /// statement, that of an assignment the value. The control flow says when each runs.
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
