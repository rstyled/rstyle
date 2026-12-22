//! A finite pointer grammar. Fully validate both sides before comparing them.
//! Function types are outside it, including ones whose printed names agree.

use super::{Argument, Contract, NodeKind, Requests, Scalar, Tables, TypeKind, evidence};
use crate::cpg::model::{Scope, Signature, Symbol, Type};

#[derive(Clone, Copy)]
pub(super) enum Domain<'a> {
    Scalar(Scalar),
    Pointer(Pointer<'a>),
}

#[derive(Clone, Copy)]
pub(super) enum Pointer<'a> {
    Direct(Leaf<'a>),
    Indirect(Leaf<'a>),
    // A singleton product containing one reference. Its fields require
    // structural equality, even where their numeric widths are the same.
    Product { mode: &'a str, key: &'a str },
}

#[derive(Clone, Copy)]
pub(super) enum Leaf<'a> {
    Integer(u32),
    Float,
    Opaque(&'a str),
}

impl Leaf<'_> {
    fn compatible(self, other: Self) -> bool {
        match (self, other) {
            (Self::Integer(a), Self::Integer(b)) => a == b,
            (Self::Float, Self::Float)
            | (Self::Opaque(_), Self::Opaque(_))
            | (Self::Opaque(_), Self::Integer(8))
            | (Self::Integer(8), Self::Opaque(_)) => true,
            _ => false,
        }
    }
}

impl Pointer<'_> {
    pub(super) fn compatible(self, other: Pointer<'_>) -> bool {
        match (self, other) {
            (Pointer::Direct(a), Pointer::Direct(b))
            | (Pointer::Indirect(a), Pointer::Indirect(b)) => a.compatible(b),
            (Pointer::Product { mode, key }, Pointer::Product { mode: m, key: k }) => {
                mode == m && key == k
            }
            _ => false,
        }
    }
}

impl Domain<'_> {
    fn belongs_to(self, library: &str) -> bool {
        match self {
            Self::Pointer(
                Pointer::Direct(Leaf::Opaque(origin)) | Pointer::Indirect(Leaf::Opaque(origin)),
            ) => origin == library,
            _ => true,
        }
    }
}

impl Requests<'_> {
    pub(super) fn validate_pointers(
        &self,
        fixed: &[Argument<'_>],
        extras: &[Argument<'_>],
    ) -> Option<()> {
        if fixed
            .iter()
            .chain(extras)
            .all(|arg| matches!(arg.domain, Domain::Scalar(_)))
            && self
                .reads
                .iter()
                .all(|(_, ty)| matches!(ty, Domain::Scalar(_)))
        {
            return Some(());
        }
        let ([prefix], [extra], [(_, requested)]) = (fixed, extras, self.reads.as_slice()) else {
            return None;
        };
        (prefix.node.kind == NodeKind::Literal
            && matches!(prefix.domain, Domain::Scalar(_))
            && extra.domain.belongs_to(self.library)
            && requested.belongs_to(self.library))
        .then_some(())
    }
}

fn structural(t: &Type) -> bool {
    !t.id.is_empty()
        && t.normalized.is_none()
        && t.bits.is_none()
        && t.signed.is_none()
        && t.pointer_sized.is_none()
        && evidence::independent(t)
}

fn anonymous(t: &Type) -> bool {
    structural(t)
        && t.key.is_none()
        && t.definition.is_none()
        && t.arguments.is_none()
        && t.modifiers.is_empty()
}

fn reference<'a>(tables: &Tables<'a>, ty: &'a Type) -> Option<(&'a str, &'a Type)> {
    let mode = ty.mode.as_deref()?;
    if ty.kind != TypeKind::Reference
        || !matches!(mode, "shared" | "exclusive")
        || ty.items.is_some()
        || !anonymous(ty)
    {
        return None;
    }
    Some((mode, tables.ty(ty.target.as_deref()?).ok()?))
}

impl Contract {
    fn raw_target<'a>(&self, tables: &Tables<'a>, id: &str) -> Option<&'a Type> {
        let t = tables.ty(id).ok()?;
        if t.kind != TypeKind::Pointer
            || t.mode.as_ref()? != &self.pointers.as_ref()?.raw
            || t.items.is_some()
            || !anonymous(t)
        {
            return None;
        }
        tables.ty(t.target.as_deref()?).ok()
    }

    fn numeric(&self, ty: &Type) -> Option<Scalar> {
        let key = ty.key.as_ref()?;
        self.scalars
            .get(key)
            .or_else(|| self.pointers.as_ref()?.narrow.get(key))?
            .checked(ty)
    }

    fn numeric_leaf(&self, ty: &Type) -> Option<Leaf<'static>> {
        let scalar = self.numeric(ty)?;
        Some(if scalar.kind == TypeKind::Integer {
            Leaf::Integer(scalar.bits)
        } else {
            Leaf::Float
        })
    }

    fn leaf<'a>(&self, tables: &Tables<'a>, ty: &Type) -> Option<Leaf<'a>> {
        if ty.kind != TypeKind::Sum {
            return self.numeric_leaf(ty);
        }
        let profile = self.pointers.as_ref()?;
        let def = tables.type_without_destructor(ty)?;
        (structural(ty)
            && ty.target.is_none()
            && ty.items.is_none()
            && ty.mode.is_none()
            && ty.key.as_ref()? == &profile.opaque
            && ty.modifiers == profile.modifiers
            && ty.arguments.as_ref()?.is_empty()
            && !def.id.is_empty()
            && def.standard
            && def.scope == Scope::Library
            && def.stable_identity == profile.identity
            && def.owner.is_none()
            && def.modifiers.is_empty()
            && def.callable.is_none()
            && def.implements.is_none()
            && def.operation.is_none()
            && !def.iteration)
            .then_some(Leaf::Opaque(def.compilation.as_deref()?))
    }

    fn product<'a>(&self, tables: &Tables<'a>, t: &Type) -> Option<Pointer<'a>> {
        let [item] = t.items.as_deref()? else {
            return None;
        };
        if !anonymous(t) || t.mode.is_some() || t.target.is_some() {
            return None;
        }
        let (mode, leaf) = reference(tables, tables.ty(item).ok()?)?;
        self.numeric(leaf)?;
        Some(Pointer::Product {
            mode,
            key: leaf.key.as_deref()?,
        })
    }

    pub(super) fn domain<'a>(&self, tables: &Tables<'a>, ty: &str) -> Option<Domain<'a>> {
        if let Some(scalar) = self.scalar(tables, ty) {
            return Some(Domain::Scalar(scalar));
        }
        let t = self.raw_target(tables, ty)?;
        let target = match t.kind {
            TypeKind::Pointer => {
                Pointer::Indirect(self.leaf(tables, self.raw_target(tables, &t.id)?)?)
            }
            TypeKind::Reference => {
                let (_, inner) = reference(tables, t)?;
                Pointer::Indirect(self.numeric_leaf(inner)?)
            }
            TypeKind::Tuple => self.product(tables, t)?,
            _ => Pointer::Direct(self.leaf(tables, t)?),
        };
        Some(Domain::Pointer(target))
    }

    /// A direct immutable use may omit the declared outer region. This
    /// exception requires the same resolved, binder-free target on both sides.
    pub(super) fn parameter_type(
        &self,
        tables: &Tables<'_>,
        sig: &Signature,
        symbol: &Symbol,
    ) -> Option<()> {
        let [p] = sig.parameters.as_slice() else {
            return None;
        };
        let actual = symbol.ty.as_deref()?;
        if p.ty == actual {
            return sig.lifetimes.is_empty().then_some(());
        }
        let [life] = sig.lifetimes.as_slice() else {
            return None;
        };
        let region = life.span.as_ref()?;
        let parameter = p.span.as_ref()?;
        let annotation = p.annotation.as_ref()?;
        let target = self.raw_target(tables, actual)?;
        let declared = self.raw_target(tables, &p.ty)?;
        (!life.elided
            && life.position == Some(0)
            && !life.id.is_empty()
            && !life.name.is_empty()
            && symbol.declared.as_ref()? == parameter
            && region.file == sig.span.file
            && parameter.file == region.file
            && annotation.file == region.file
            && sig.span.start <= region.start
            && region.start < region.end
            && region.end <= parameter.start
            && parameter.start < parameter.end
            && parameter.end <= annotation.start
            && annotation.start < annotation.end
            && annotation.end <= sig.span.end
            && matches!(target.kind, TypeKind::Reference | TypeKind::Tuple)
            && declared.id == target.id)
            .then_some(())
    }
}
