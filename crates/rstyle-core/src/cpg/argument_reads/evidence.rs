//! Cross-check the producer profile, declared operation and source order.

use super::Contract;
use crate::cpg::model::{
    Definition, DefinitionKind, Function, Node, NodeKind, Origin, Scope, Type, TypeKind,
};
use crate::cpg::tree::{Body, Tables};
use std::collections::BTreeSet;

pub(super) fn primitive(t: &Type) -> bool {
    t.definition.is_none()
        && t.normalized.is_none()
        && t.modifiers.is_empty()
        && t.target.is_none()
        && t.arguments.is_none()
        && t.mode.is_none()
        && t.items.is_none()
        && independent(t)
}

/// Shared negative evidence for primitive domains and closed pointer parts.
pub(super) fn independent(t: &Type) -> bool {
    no_components(t) && t.parameters.is_none() && t.result.is_none()
}

pub(super) fn no_components(t: &Type) -> bool {
    t.region.is_none()
        && t.fields.is_none()
        && t.variants.is_none()
        && t.index.is_none()
        && t.element.is_none()
        && t.key_type.is_none()
        && t.value_type.is_none()
        && t.environment.is_none()
        && t.length.is_none()
        && t.fixed.is_none()
        && t.bounds.is_none()
}

impl Contract {
    fn stream<'a>(&self, tables: &Tables<'a>, ty: &Type) -> Option<&'a Definition> {
        let def = tables.named_definition(ty.definition.as_deref())?;
        (ty.kind == TypeKind::Record
            && ty.key.as_ref()? == &self.stream
            && ty.normalized.is_none()
            && ty.modifiers == self.stream_modifiers
            && ty.arguments.as_ref()?.is_empty()
            && def.standard
            && def.scope == Scope::Library
            && def.kind == DefinitionKind::Type
            && !def.compilation.as_ref()?.is_empty())
        .then_some(def)
    }

    /// The declared and instantiated receivers may erase different regions.
    /// Compare their record definitions and keys, never printed type names.
    /// Keep the defining library for subsequent argument checks.
    pub(super) fn declaration<'a>(
        &self,
        tables: &Tables<'_>,
        method: &'a Definition,
        receiver: &str,
    ) -> Option<&'a str> {
        let library = method.compilation.as_deref()?;
        let stream = self.stream(tables, tables.ty(receiver).ok()?)?;
        let owner = tables.named_definition(method.owner.as_deref())?;
        let shape = method.callable.as_ref()?;
        let declared = self.stream(tables, tables.ty(shape.owner_type.as_deref()?).ok()?)?;
        let loan = tables.ty(shape.receiver.as_deref()?).ok()?;
        let borrowed = self.stream(tables, tables.ty(loan.target.as_deref()?).ok()?)?;
        let result = tables.ty(&shape.result).ok()?;
        (owner.standard
            && owner.kind == DefinitionKind::Other
            && method.modifiers == self.method_declaration
            && owner.scope == Scope::Library
            && owner.compilation == stream.compilation
            && stream.compilation.as_deref() == Some(library)
            && method.implements.is_none()
            && shape.modifiers == self.method
            && !method.iteration
            && declared.id == stream.id
            && borrowed.id == stream.id
            && loan.kind == TypeKind::Reference
            && loan.mode.as_deref()? == "exclusive"
            && loan.normalized.is_none()
            && shape.parameters.is_empty()
            && shape.generics == 1
            && result.kind == TypeKind::Parameter
            && result.index == Some(self.result_index)
            && result.normalized.is_none())
        .then_some(library)
    }
}

fn unique_ids(f: &Function) -> bool {
    let mut places = BTreeSet::new();
    let mut edges = BTreeSet::new();
    f.places
        .iter()
        .all(|p| !p.id.is_empty() && places.insert(&p.id))
        && f.cfg
            .edges
            .iter()
            .all(|e| !e.id.is_empty() && edges.insert(&e.id))
}

/// In this restricted grammar the direct children are in lexical order.
/// Do not accept an AST/CFG pair that agrees only by swapping arguments or reads.
pub(super) fn source_order(body: &Body<'_>) -> Option<()> {
    let f = body.function;
    if !unique_ids(f) {
        return None;
    }
    for node in &f.nodes {
        let span = node.span.as_ref()?;
        if node.id.is_empty()
            || span.file != f.span.file
            || span.start < f.span.start
            || span.start >= span.end
            || span.end > f.span.end
        {
            return None;
        }
        let mut start = span.start;
        for id in &node.children {
            let child = body.node(id).ok()?.span.as_ref()?;
            if child.start < start || child.end > span.end {
                return None;
            }
            start = child.end;
        }
    }
    Some(())
}

pub(super) fn source_node(n: &Node, contract: &Contract, f: &Function) -> bool {
    let block = n.kind == NodeKind::Block && n.id != f.root;
    let qualifiers = if block { &contract.blocks[..] } else { &[] };
    !n.synthetic
        && n.provenance.origin == Origin::Source
        && n.captures.is_none()
        && n.provenance.macro_name.is_none()
        && n.provenance.construct.is_none()
        && n.provenance.call_site.is_none()
        && n.provenance.template_nodes.is_none()
        && n.provenance.macro_definition.is_none()
        && n.definition.is_none()
        && n.binding_mode.is_none()
        && n.reason.is_none()
        && n.label.is_none()
        && n.extension.is_none()
        && n.member_index.is_none()
        && n.member.is_none()
        && n.members.is_none()
        && n.modifiers == qualifiers
        && (n.kind == NodeKind::Operator) == n.operator.is_some()
        && (n.kind == NodeKind::Literal) == n.value.is_some()
        && (n.kind == NodeKind::Literal || n.literal.is_none())
}
