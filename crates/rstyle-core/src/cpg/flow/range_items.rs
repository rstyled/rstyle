//! Bounded value transport from a fresh range operand to its iteration
//! positions. The items describe what a continuing loop can consume, independently
//! of an early break. Mutable or unknown backing storage has no concrete listing.

use super::{Derived, Flow, Vertex};
use crate::cpg::model::{Function, Literal, Node, NodeKind, Type, TypeKind};
use crate::cpg::tree::{Body, Tables};
use crate::runtime_bounds::contracts::{FlowProfile, IterationRoles};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const ITEM_LIMIT: usize = 256;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RangeItems {
    pub order: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub map_updates: BTreeMap<String, super::map_updates::Update>,
    /// Whether array/slice iteration needs to read the stored element.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_element: Option<bool>,
    pub components: Vec<String>,
    /// None means that the component types are known but the items are not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<Vec<String>>>,
}

/// A range statement in this graph, with both operands resolved in the checked body.
pub(super) struct RangeSite<'a> {
    pub(super) header: Vertex,
    pub(super) source: &'a Node,
    binding: &'a Node,
}

impl<'a> RangeSite<'a> {
    fn at(graph: &Flow<'_>, body: &Body<'a>, head: &Node) -> Option<Self> {
        Some(Self {
            header: graph.vertex(&head.id)?,
            binding: body.child(head, 0).ok()?,
            source: body.child(head, 1).ok()?,
        })
    }
}

pub(super) fn heads<'a>(function: &'a Function, roles: &IterationRoles) -> Vec<&'a Node> {
    function
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::For && n.original_kind == roles.range_statement)
        .collect()
}

pub(super) struct RangeContext<'a> {
    pub(super) tables: &'a Tables<'a>,
    pub(super) body: &'a Body<'a>,
    pub(super) profile: &'a FlowProfile,
    values: BTreeMap<&'a str, &'a Literal>,
}

impl<'a> RangeContext<'a> {
    fn new(tables: &'a Tables<'a>, body: &'a Body<'a>, profile: &'a FlowProfile) -> Self {
        let function = body.function;
        let mut values: BTreeMap<_, _> = function
            .nodes
            .iter()
            .filter_map(|n| Some((n.id.as_str(), n.value.as_ref()?)))
            .collect();
        values.extend(
            function
                .values
                .iter()
                .filter_map(|v| Some((v.node.as_deref()?, &v.value))),
        );
        Self {
            tables,
            body,
            profile,
            values,
        }
    }

    fn literal(&self, n: &Node) -> Option<&Literal> {
        self.values.get(n.id.as_str()).copied()
    }

    fn is_null(&self, n: &Node) -> bool {
        let operand = if n.kind == NodeKind::Cast && n.children.len() == 1 {
            self.body.node(&n.children[0]).ok()
        } else {
            None
        };
        let operand = operand.unwrap_or(n);
        let target = self
            .body
            .reference(&operand.id)
            .and_then(|r| r.target.as_ref())
            .and_then(|t| t.id.as_deref());
        let operation = self.profile.iteration.null_operation.as_str();
        self.tables
            .named_definition(target)
            .is_some_and(|d| d.standard && d.operation.as_deref() == Some(operation))
    }

    fn integer(&self, n: &Node) -> Option<Vec<Vec<String>>> {
        let value = self
            .literal(n)?
            .value
            .as_deref()?
            .parse::<i128>()
            .ok()?
            .max(0);
        let count = usize::try_from(value).ok().filter(|&n| n <= ITEM_LIMIT)?;
        Some((0..count).map(|i| vec![i.to_string()]).collect())
    }

    fn bytes(&self, n: &Node) -> Option<Vec<u8>> {
        let literal = self.literal(n)?;
        if literal.kind != "string" {
            return None;
        }
        if let Some(s) = &literal.value {
            return (s.len() <= 4 * ITEM_LIMIT).then(|| s.as_bytes().to_vec());
        }
        let hex = self
            .tables
            .extension(&self.profile.iteration.byte_constants)?
            .get(&n.id)?
            .get("bytes")?
            .as_str()?;
        if hex.len() > 8 * ITEM_LIMIT || hex.len() % 2 != 0 || !hex.is_ascii() {
            return None;
        }
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
            .collect()
    }

    fn strings(&self, n: &Node) -> Option<Vec<Vec<String>>> {
        let data = self.bytes(n)?;
        let mut at = 0;
        let mut out = Vec::new();
        while at < data.len() && out.len() < ITEM_LIMIT {
            let (ch, width) = decode_utf8(&data[at..]);
            out.push(vec![at.to_string(), u32::from(ch).to_string()]);
            at += width;
        }
        (at == data.len()).then_some(out)
    }

    fn positions(&self, n: &Node, ty: &Type) -> Option<Vec<Vec<String>>> {
        if ty.fixed == Some(false) && self.is_null(n) {
            return Some(Vec::new());
        }
        let owner = if n.kind == NodeKind::Reference {
            self.body.node(n.children.first()?).ok()?
        } else {
            n
        };
        if owner.kind != NodeKind::Array {
            return None;
        }
        // Keyed or partially populated literals need index and zero-fill handling.
        let len = ty
            .length
            .map_or(Some(owner.children.len()), |n| usize::try_from(n).ok())?;
        if len != owner.children.len() || len > ITEM_LIMIT {
            return None;
        }
        owner
            .children
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let elem = self.body.node(id).ok()?;
                Some(vec![i.to_string(), self.literal(elem)?.value.clone()?])
            })
            .collect()
    }

    fn entries(&self, n: &Node) -> Option<Vec<Vec<String>>> {
        if self.is_null(n) {
            return Some(Vec::new());
        }
        if n.kind != NodeKind::Array || n.children.len() > ITEM_LIMIT {
            return None;
        }
        let mut keys = BTreeSet::new();
        let mut rows = Vec::new();
        for child in &n.children {
            let pair = self.body.node(child).ok()?;
            if pair.kind != NodeKind::Tuple || pair.children.len() != 2 {
                return None;
            }
            let key = self
                .literal(self.body.node(&pair.children[0]).ok()?)?
                .value
                .clone()?;
            if !keys.insert(key.clone()) {
                return None;
            }
            let value = self
                .literal(self.body.node(&pair.children[1]).ok()?)?
                .value
                .clone()?;
            rows.push(vec![key, value]);
        }
        rows.sort();
        Some(rows)
    }

    fn type_name(&self, id: Option<&str>) -> Option<String> {
        self.tables.ty(id?).ok().map(|ty| ty.spelling.clone())
    }

    fn loads_element(&self, binding: &Node) -> bool {
        let second = binding
            .children
            .get(1)
            .and_then(|id| self.body.node(id).ok());
        matches!(binding.kind, NodeKind::Tuple | NodeKind::PatternTuple)
            && second.is_some_and(|n| n.kind != NodeKind::PatternWildcard)
    }

    fn received_type(&self, ty: &Type) -> Option<String> {
        let roles = &self.profile.communication;
        let ch = self.tables.extension(&roles.channel_types)?.get(&ty.id)?;
        let direction = ch["direction"].as_str()?;
        if direction != roles.receive_only && direction != roles.bidirectional {
            return None;
        }
        self.type_name(ch["element"].as_str())
    }

    fn result(&self, site: &RangeSite<'_>) -> Option<RangeItems> {
        let n = site.source;
        let mut ty = self.tables.ty(n.ty.as_deref()?).ok()?;
        if ty.kind == TypeKind::Reference {
            ty = self.tables.ty(ty.target.as_deref()?).ok()?;
            if ty.kind != TypeKind::Sequence || ty.fixed != Some(true) {
                return None;
            }
        }
        let roles = &self.profile.iteration;
        let (order, components, items) = match ty.kind {
            TypeKind::Integer => ("ascending", vec![ty.spelling.clone()], self.integer(n)),
            TypeKind::String => (
                "byte_offset",
                vec![roles.index_type.clone(), roles.code_point_type.clone()],
                self.strings(n),
            ),
            TypeKind::Sequence => (
                "ascending",
                vec![
                    roles.index_type.clone(),
                    self.type_name(ty.element.as_deref())?,
                ],
                self.positions(n, ty),
            ),
            TypeKind::Map => (
                "unspecified",
                vec![
                    self.type_name(ty.key_type.as_deref())?,
                    self.type_name(ty.value_type.as_deref())?,
                ],
                self.entries(n),
            ),
            _ => {
                let element = self.received_type(ty)?;
                ("receive", vec![element], None)
            }
        };
        Some(RangeItems {
            map_updates: BTreeMap::new(),
            load_element: (ty.kind == TypeKind::Sequence).then(|| self.loads_element(site.binding)),
            order: order.into(),
            components,
            items,
        })
    }
}

fn decode_utf8(data: &[u8]) -> (char, usize) {
    let width = match data[0] {
        0..=127 => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => 0,
    };
    data.get(..width)
        .and_then(|s| std::str::from_utf8(s).ok())
        .and_then(|s| s.chars().next())
        .map_or(('\u{fffd}', 1), |ch| (ch, width))
}

pub(crate) fn attach(tables: &Tables<'_>, function: &Function, derived: &mut Derived) {
    let Some(profile) = tables.flow_profile() else {
        return;
    };
    let heads = heads(function, &profile.iteration);
    if heads.is_empty() {
        return;
    }
    let Ok(body) = Body::new(function) else {
        return;
    };
    let ranges = RangeContext::new(tables, &body, profile);
    super::each_reached(function, derived, |graph, reached, own| {
        for head in &heads {
            if !reached.contains(head.id.as_str()) {
                continue;
            }
            let Some(site) = RangeSite::at(graph, &body, head) else {
                continue;
            };
            if let Some(mut result) = ranges.result(&site) {
                if result.order == "unspecified" {
                    result.map_updates = super::map_updates::derive(&ranges, graph, &site);
                }
                own.range_items.insert(head.id.clone(), result);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpg::model::Document;

    #[test]
    fn a_map_range_requires_both_operands_and_a_vertex_in_the_current_graph() {
        let capture = crate::cpg::test_captures::FLOW;
        let doc: Document = serde_json::from_slice(&zstd::decode_all(capture).unwrap()).unwrap();
        let unit = doc.unit.as_ref().unwrap();
        let functions = unit.functions.as_ref().unwrap();
        let function = functions.iter().find(|f| f.name == "updates").unwrap();
        let graph = Flow::of(function).unwrap();
        let body = Body::new(function).unwrap();
        let head = function
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::For)
            .unwrap();
        let site = RangeSite::at(&graph, &body, head).unwrap();
        let tables = Tables::new(unit).unwrap();
        let ranges = RangeContext::new(&tables, &body, tables.flow_profile().unwrap());
        assert_eq!(
            super::super::map_updates::derive(&ranges, &graph, &site).len(),
            2
        );
        let other = functions.iter().find(|f| f.name == "ranges").unwrap();
        assert!(RangeSite::at(&Flow::of(other).unwrap(), &body, head).is_none());

        let mut truncated = function.clone();
        for count in [1, 0] {
            let partial = truncated
                .nodes
                .iter_mut()
                .find(|n| n.id == head.id)
                .unwrap();
            partial.children.truncate(count);
            let mut flow = Derived::default();
            attach(&tables, &truncated, &mut flow);
            assert!(flow.range_items.is_empty());
        }

        // A graph may still contain a complete range after its incoming edge is lost.
        let mut disconnected = function.clone();
        disconnected.cfg.edges.retain(|e| e.target != head.id);
        let detached = Flow::of(&disconnected).unwrap();
        assert!(detached.vertex(&head.id).is_some());
        let mut flow = Derived::default();
        attach(&tables, &disconnected, &mut flow);
        assert!(flow.range_items.is_empty());
    }
}
