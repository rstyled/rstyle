//! Region scopes for functions with a directly referenced workspace destructor.
//! A scope is a lexical lifetime boundary, not evidence that a drop ran.

use super::{Builder, compiler};
use rustc_hir::{ExprKind, HirId, Node, StmtKind};
use rustc_middle::middle::region::{Scope, ScopeData, ScopeTree};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Indices = BTreeMap<Scope, usize>;

struct ScopeIndex<'a> {
    tree: &'a ScopeTree,
    ids: Indices,
    nodes: BTreeSet<&'a str>,
}

fn indices(tree: &ScopeTree) -> Indices {
    tree.parent_map
        .iter()
        .flat_map(|(&child, &parent)| [child, parent])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .enumerate()
        .map(|(i, scope)| (scope, i))
        .collect()
}

fn role(data: ScopeData) -> (&'static str, Option<u32>) {
    match data {
        ScopeData::Node => ("node", None),
        ScopeData::CallSite => ("call_site", None),
        ScopeData::Arguments => ("arguments", None),
        ScopeData::Destruction => ("destruction", None),
        ScopeData::IfThen => ("if_then", None),
        ScopeData::IfThenRescope => ("if_then_rescope", None),
        ScopeData::MatchGuard => ("match_guard", None),
        ScopeData::Remainder(i) => ("remainder", Some(i.as_u32())),
    }
}

fn syntax(node: Node<'_>) -> &'static str {
    match node {
        Node::Expr(_) => "expr",
        Node::Block(_) => "block",
        Node::Arm(_) => "arm",
        Node::Stmt(_) => "stmt",
        _ => "other",
    }
}

impl Builder<'_, '_> {
    /// A let declaration uses the local's ID. An ordinary block expression
    /// and its block share one graph node but have distinct compiler scopes.
    fn scope_anchor(&self, id: HirId, parent: HirId, nodes: &BTreeSet<&str>) -> Option<String> {
        let candidate = match self.tcx.hir_node(id) {
            Node::Stmt(stmt) => match stmt.kind {
                StmtKind::Let(local) => local.hir_id,
                _ => id,
            },
            Node::Block(_) if !nodes.contains(self.id(id).as_str()) => {
                let Node::Expr(expr) = self.tcx.hir_node(parent) else {
                    return None;
                };
                match expr.kind {
                    ExprKind::Block(block, _) if block.hir_id == id => parent,
                    _ => return None,
                }
            }
            _ => id,
        };
        let anchor = self.id(candidate);
        nodes.contains(anchor.as_str()).then_some(anchor)
    }

    fn scope_record(&self, scope: Scope, index: &ScopeIndex<'_>) -> Option<Value> {
        let hir = scope.hir_id(index.tree)?;
        let parent = self.tcx.parent_hir_id(hir);
        let (role, first) = role(scope.data);
        let enclosing = index
            .tree
            .parent_map
            .get(&scope)
            .and_then(|p| index.ids.get(p));
        Some(json!({
            "hir": hir.local_id.as_u32(),
            "syntax": syntax(self.tcx.hir_node(hir)),
            "kind": compiler::original_kind(self.tcx, hir),
            "parent_hir": (parent.owner == hir.owner).then(|| parent.local_id.as_u32()),
            "node": self.scope_anchor(hir, parent, &index.nodes),
            "parent": enclosing,
            "role": role,
            "first_statement": first,
        }))
    }

    fn scope_bindings(&self, tree: &ScopeTree, ids: &Indices) -> BTreeMap<String, Option<usize>> {
        self.bound
            .iter()
            .map(|&id| {
                let scope = tree
                    .root_body
                    .filter(|root| root.owner == id.owner)
                    .and_then(|_| tree.var_scope(id.local_id))
                    .and_then(|s| ids.get(&s).copied());
                (self.symbol_id(id), scope)
            })
            .collect()
    }

    fn refers_to_destructor(&self) -> bool {
        self.nodes
            .iter()
            .chain(&self.symbols)
            .filter_map(|item| item["type"].as_str())
            .any(|ty| self.unit.has_workspace_destructor(ty))
    }

    fn drop_scopes(&self) -> Option<Value> {
        let tree = self.tcx.region_scope_tree(self.owner);
        let root = tree.root_body?;
        // The graph may have folded an inline constant's body into its
        // expression since node emission. Only final IDs are valid anchors.
        let nodes = self.nodes.iter().filter_map(|n| n["id"].as_str()).collect();
        let index = ScopeIndex {
            tree,
            ids: indices(tree),
            nodes,
        };
        let scopes = index
            .ids
            .keys()
            .map(|&scope| self.scope_record(scope, &index))
            .collect::<Option<Vec<_>>>()?;
        let bindings = self.scope_bindings(tree, &index.ids);
        Some(json!({"root": root.local_id.as_u32(), "scopes": scopes, "bindings": bindings}))
    }

    pub(in crate::cpg) fn record_drop_scopes(&mut self, root: &str) {
        if self.refers_to_destructor()
            && let Some(scopes) = self.drop_scopes()
        {
            self.observe(root.to_owned(), "drop_scopes", scopes);
        }
    }
}
