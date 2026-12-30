//! Conditions under which a binding actually belongs to this scalar frame.

use crate::cpg::model::{DefinitionKind, Function, Node, NodeKind, Ref, Scope, Type, TypeKind};
use crate::cpg::tree::Tables;
use crate::runtime_bounds::contracts::PureExpressions;
use std::collections::BTreeSet;

pub(super) fn signature(f: &Function, tables: &Tables<'_>, roles: &PureExpressions) -> Option<()> {
    let decl = tables.definition(&f.definition).ok()?;
    let shape = decl.callable.as_ref()?;
    let sig = &f.signature;
    let scope = &f.symbols.first()?.scope;
    if scope.is_empty() || f.symbols.iter().any(|s| s.scope != *scope) {
        return None;
    }
    let parameters = sig.parameters.iter().map(|p| &p.ty);
    let permits = |m: &String| {
        roles
            .structured_control
            .as_ref()
            .is_some_and(|c| c.modifiers.contains(m))
    };
    let mut modifiers = BTreeSet::new();
    let result = tables.ty(&sig.result).ok()?;
    (decl.kind == DefinitionKind::Function
        && decl.scope == Scope::Unit
        && !decl.standard
        && decl.implements.is_none()
        && f.implements.is_none()
        && decl.modifiers.iter().all(permits)
        && sig.provenance.is_none()
        && sig.owner_type.is_none()
        && shape.owner_type.is_none()
        && shape.receiver.is_none()
        && sig.receiver.is_none()
        && shape.generics == 0
        && sig.generics.is_empty()
        && sig.lifetimes.is_empty()
        && sig.constants.is_empty()
        && sig.outlives.is_empty()
        && parameters.eq(&shape.parameters)
        && shape.result == sig.result
        && shape.modifiers == sig.modifiers
        && sig
            .modifiers
            .iter()
            .all(|m| permits(m) && modifiers.insert(m))
        && plain(result)
        && (result.kind == TypeKind::Unit || roles.local_initialization.as_ref()?.accepts(result)))
    .then_some(())
}

pub(super) fn plain(ty: &Type) -> bool {
    ty.modifiers.is_empty()
        && ty.definition.is_none()
        && ty.normalized.is_none()
        && ty.target.is_none()
        && ty.mode.is_none()
        && ty.region.is_none()
        && ty.arguments.is_none()
        && ty.element.is_none()
        && ty.items.is_none()
        && ty.fields.is_none()
        && ty.variants.is_none()
        && ty.parameters.is_none()
        && ty.result.is_none()
        && ty.key_type.is_none()
        && ty.value_type.is_none()
        && ty.index.is_none()
        && ty.bounds.is_none()
        && ty.environment.is_none()
        && ty.fixed.is_none()
        && ty.length.is_none()
}

pub(super) fn scalar(roles: &PureExpressions, tables: &Tables<'_>, n: &Node) -> Option<TypeKind> {
    let ty = tables.ty(n.ty.as_deref()?).ok()?;
    (plain(ty) && roles.local_initialization.as_ref()?.accepts(ty)).then_some(ty.kind)
}

pub(super) fn leaf_reference(r: &Ref) -> bool {
    r.selected_arguments.is_none()
        && r.instance_arguments.is_none()
        && r.bounds.is_none()
        && r.instance.is_none()
        && r.item.is_none()
        && r.reason.is_none()
}

pub(super) fn syntax(n: &Node) -> bool {
    n.definition.is_none()
        && n.label.is_none()
        && n.reason.is_none()
        && n.operator.is_none()
        && n.members.is_none()
        && n.member_index.is_none()
        && n.member.is_none()
        && (n.kind == NodeKind::Literal || (n.value.is_none() && n.literal.is_none()))
        && (n.kind == NodeKind::PatternBinding || n.binding_mode.is_none())
}
