//! Closed structural evidence for the concrete application and generic declaration.

use super::{Interval, Layout, Type, TypeKind};
use crate::cpg::model::{Definition, DefinitionKind, Scope};
use crate::runtime_bounds::contracts::intervals::{Implementation, Role};

fn independent(ty: &Type) -> bool {
    ty.normalized.is_none()
        && ty.pointer_sized.is_none()
        && ty.element.is_none()
        && ty.length.is_none()
        && ty.fixed.is_none()
        && ty.key_type.is_none()
        && ty.value_type.is_none()
        && ty.region.is_none()
        && ty.items.is_none()
        && ty.variants.is_none()
        && ty.environment.is_none()
        && ty.bounds.is_none()
}

/// Reject contradictory representations, even with a recognized key.
pub(super) fn shape(ty: &Type, kind: TypeKind) -> bool {
    ty.kind == kind
        && independent(ty)
        && (kind == TypeKind::Integer || (ty.bits.is_none() && ty.signed.is_none()))
        && (kind == TypeKind::Reference || (ty.target.is_none() && ty.mode.is_none()))
        && (kind == TypeKind::Function || (ty.parameters.is_none() && ty.result.is_none()))
        && (kind == TypeKind::Parameter || ty.index.is_none())
        && (matches!(kind, TypeKind::Record | TypeKind::Function) || ty.definition.is_none())
        && (matches!(kind, TypeKind::Record | TypeKind::Integer | TypeKind::Bool)
            || ty.key.is_none())
        && (kind == TypeKind::Record
            || (ty.modifiers.is_empty() && ty.arguments.is_none() && ty.fields.is_none()))
}

pub(super) fn library(def: &Definition, kind: DefinitionKind) -> bool {
    def.kind == kind
        && !def.stable_identity.is_empty()
        && def.standard
        && def.scope == Scope::Library
        && def.compilation.as_ref().is_some_and(|id| !id.is_empty())
        && def.modifiers.is_empty()
        && !def.destructor
        && !def.iteration
        && def.implements.is_none()
}

impl<'a> Interval<'_, 'a> {
    pub(super) fn types(&self) -> Option<()> {
        let domain = self.roles.domains.get(self.element.key.as_ref()?)?;
        if !shape(self.element, TypeKind::Integer)
            || self.element.bits != Some(domain.bits)
            || self.element.signed != Some(domain.signed)
            || !shape(self.result, TypeKind::Bool)
            || self.result.key.as_ref()? != &self.roles.result
            || !library(self.owner, DefinitionKind::Type)
            || self.owner.stable_identity != self.form.identity
            || self.owner.owner.is_some()
            || self.owner.operation.is_some()
            || self.owner.callable.is_some()
            || self.record.modifiers != self.form.modifiers
            || !shape(self.record, TypeKind::Record)
            || !self.applied(self.record.arguments.as_deref()?, &self.form.arguments)
        {
            return None;
        }
        self.members(self.record)
    }

    /// The type arguments are exactly the ones the profile names, in its order.
    pub(super) fn applied(&self, actual: &[String], roles: &[Role]) -> bool {
        actual.len() == roles.len()
            && actual.iter().zip(roles).all(|(id, role)| match role {
                Role::Record => id == &self.record.id,
                Role::Element => id == &self.element.id,
            })
    }

    /// The declared fields of the ends, each of the record's one type argument.
    /// The other layouts have no fields that a construction could name.
    fn members(&self, ty: &Type) -> Option<()> {
        if self.form.layout != Layout::Fields {
            return ty.fields.is_none().then_some(());
        }
        let element = ty.arguments.as_deref()?.first()?;
        let fields = ty.fields.as_deref()?;
        if fields.len() != self.form.endpoints().count() {
            return None;
        }
        for end in self.form.endpoints() {
            let name = end.member.as_ref()?;
            let field = fields.iter().find(|f| &f.name == name)?;
            if field.embedded || field.ty != *element {
                return None;
            }
        }
        Some(())
    }

    pub(super) fn parameter(&self, id: &str, index: u32) -> Option<&'a Type> {
        let ty = self.facts.type_of(id)?;
        (shape(ty, TypeKind::Parameter) && ty.index == Some(index)).then_some(ty)
    }

    /// The record as its implementation declares it. Returns its type arguments.
    pub(super) fn declared(&self, id: &str, owner: &Implementation) -> Option<&'a [String]> {
        let ty = self.facts.type_of(id)?;
        let arguments = ty.arguments.as_deref()?;
        if !shape(ty, TypeKind::Record)
            || ty.definition != self.record.definition
            || ty.key != self.record.key
            || ty.modifiers != owner.modifiers
            || arguments.len() != owner.parameters.len()
        {
            return None;
        }
        for (argument, index) in arguments.iter().zip(&owner.parameters) {
            self.parameter(argument, *index)?;
        }
        self.members(ty)?;
        Some(arguments)
    }

    pub(super) fn shared(&self, id: &str) -> Option<&'a str> {
        let ty = self.facts.type_of(id)?;
        (shape(ty, TypeKind::Reference) && ty.mode.as_deref()? == "shared")
            .then_some(ty.target.as_deref()?)
    }
}
