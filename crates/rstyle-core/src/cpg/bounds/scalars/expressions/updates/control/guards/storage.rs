//! The mutable storage, if any, remains a single direct local. Every other
//! slot is an immutable, by-value pattern binding with one declaration site.

use super::super::super::direct_writes;
use super::{Evaluator, Node, NodeKind};
use crate::cpg::model::{AccessMode, Function, Symbol, TargetKind};
use crate::cpg::tree::parents;
use std::collections::{BTreeMap, BTreeSet};

type Declarations<'a> = BTreeMap<&'a str, &'a Symbol>;
type Writes<'a> = BTreeSet<&'a str>;

impl<'a> Evaluator<'_, '_, 'a> {
    pub(in super::super) fn guard_storage(&self, function: &'a Function) -> Option<()> {
        let (mut declarations, mut writes) = self.guard_slots(function)?;
        let parents = parents(function);
        let mut accesses = BTreeMap::new();
        for access in &function.accesses {
            let facts = (access.symbol.as_str(), access.mode);
            if accesses.insert(access.node.as_str(), facts).is_some() {
                return None;
            }
        }
        for node in &function.nodes {
            let site = node.id.as_str();
            let expected = match node.kind {
                NodeKind::PatternBinding => {
                    let symbol = declarations.remove(site)?;
                    declaration_access(node, parents.get(site)?, symbol)?
                }
                NodeKind::Identifier => {
                    let reference = self.facts.reference(node)?;
                    if reference.target.as_ref()?.kind == TargetKind::Constructor {
                        continue;
                    }
                    let local = self.facts.local(node)?;
                    let symbol = self.facts.body.symbol(local).ok()?;
                    let mode = self.identifier_access(node, parents.get(site)?, symbol)?;
                    if mode != AccessMode::Read && (!symbol.mutable || !writes.remove(site)) {
                        return None;
                    }
                    (local, mode)
                }
                _ => continue,
            };
            if accesses.remove(site)? != expected {
                return None;
            }
        }
        for reference in &function.refs {
            self.facts.body.node(&reference.node).ok()?;
        }
        (accesses.is_empty() && declarations.is_empty() && writes.is_empty()).then_some(())
    }

    fn guard_slots(&self, function: &'a Function) -> Option<(Declarations<'a>, Writes<'a>)> {
        if !(1..=8).contains(&function.symbols.len()) {
            return None;
        }
        let mut declarations = BTreeMap::new();
        let mut writes = None;
        for symbol in &function.symbols {
            let site = symbol.node.as_deref()?;
            if symbol.kind != "local" || declarations.insert(site, symbol).is_some() {
                return None;
            }
            if symbol.mutable {
                if writes.is_some() || !self.profile.mutable_locals {
                    return None;
                }
                writes = Some(direct_writes(function, symbol)?);
            }
        }
        if writes.is_none() && !function.places.is_empty() {
            return None;
        }
        Some((declarations, writes.unwrap_or_default()))
    }
}

fn declaration_access<'a>(
    pattern: &Node,
    parent: &Node,
    symbol: &'a Symbol,
) -> Option<(&'a str, AccessMode)> {
    if pattern.ty != symbol.ty
        || !pattern.children.is_empty()
        || pattern.binding_mode.as_deref()? != "value"
        || parent.children.first()? != &pattern.id
    {
        return None;
    }
    let allowed = if symbol.mutable {
        parent.kind == NodeKind::LocalDeclaration
    } else {
        matches!(
            parent.kind,
            NodeKind::PatternConstructor | NodeKind::MatchArm
        )
    };
    allowed.then_some((symbol.id.as_str(), AccessMode::Write))
}
