//! Direct effects keep the operation's site separate from the operand whose
//! reaching value identifies the object. A store target can carry the new value.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use rstyle_core::cpg::model::{AccessMode, Node, NodeKind, Place, Step, Type, TypeKind};
use rstyle_core::cpg::tree::{Body, Tables};

use crate::emit::{Arg, Emitter, Rel};
use crate::emit_value_sites::for_each_return;

pub(crate) fn emit_effects(
    emitter: &mut Emitter,
    owner: Arg<'_>,
    body: &Body<'_>,
    tables: &Tables<'_>,
) -> Result<(), String> {
    let places = body
        .function
        .places
        .iter()
        .filter(|p| !p.path.is_empty())
        .map(|p| (p.node.as_str(), p))
        .collect();
    let mut effects = Effects {
        emitter,
        owner,
        body,
        tables,
        places,
        stores: stores(body)?,
    };
    effects.accesses()?;

    for_each_return(body, tables, |_, operand, result| {
        if effects.owned(result.or(operand.ty.as_deref())) {
            effects.emit(operand, operand, ("transfers", "return"));
        }
    })
}

fn stores<'f>(body: &Body<'f>) -> Result<HashMap<&'f str, &'f Node>, String> {
    let mut stores = HashMap::new();
    for node in &body.function.nodes {
        if matches!(
            node.kind,
            NodeKind::Assignment | NodeKind::CompoundAssignment | NodeKind::DestructuringAssignment
        ) && let Some(target) = node.children.first()
        {
            for place in body.places(body.node(target)?)? {
                stores.insert(place.id.as_str(), node);
            }
        }
    }
    Ok(stores)
}

struct Effects<'a, 'f> {
    emitter: &'a mut Emitter,
    owner: Arg<'a>,
    body: &'a Body<'f>,
    tables: &'a Tables<'f>,
    places: HashMap<&'f str, &'f Place>,
    stores: HashMap<&'f str, &'f Node>,
}

fn pointer(ty: &Type) -> bool {
    matches!(ty.kind, TypeKind::Pointer | TypeKind::Reference)
}

fn deref(node: &Node) -> bool {
    node.kind == NodeKind::Operator && node.operator.as_deref() == Some("deref")
}

fn detail(node: &Node) -> Option<Cow<'_, str>> {
    if deref(node) {
        return Some(Cow::Borrowed("*"));
    }
    if let Some(name) = node.member.as_deref().filter(|name| !name.is_empty()) {
        return Some(Cow::Borrowed(name));
    }
    node.member_index.map(|index| Cow::Owned(index.to_string()))
}

impl<'f> Effects<'_, 'f> {
    fn accesses(&mut self) -> Result<(), String> {
        // Only the normalized place may show an implicit dereference. Prefer
        // the syntax site when there is one, regardless of node order.
        let function = self.body.function;
        let mut implicit: BTreeMap<_, _> = function
            .places
            .iter()
            .filter(|p| matches!(p.path.as_slice(), [Step::Deref(d)] if d.deref))
            .map(|p| (p.node.as_str(), p))
            .collect();
        for node in &function.nodes {
            if (node.kind == NodeKind::FieldAccess || deref(node))
                && let Some(first) = node.children.first()
            {
                implicit.remove(first.as_str());
                self.projection(node, self.body.node(first)?)?;
            }
        }
        for place in implicit.into_values() {
            self.implicit_access(place)?;
        }
        Ok(())
    }

    fn implicit_access(&mut self, place: &'f Place) -> Result<(), String> {
        let node = self.body.node(&place.node)?;
        let ty = node.ty.as_deref().and_then(|id| self.tables.ty(id).ok());
        if node.kind == NodeKind::Identifier && ty.is_some_and(pointer) {
            self.emit(node, node, ("requires", "valid"));
            if place.access != AccessMode::Read && place.escapes == Some(true) {
                let site = self.stores.get(node.id.as_str()).copied().unwrap_or(node);
                self.emit(site, node, ("changes", "*"));
            }
        }
        Ok(())
    }

    fn owned(&self, id: Option<&str>) -> bool {
        id.and_then(|id| self.tables.ty(id).ok())
            .is_some_and(|ty| pointer(ty) && ty.mode.as_deref() == Some("owned"))
    }

    fn emit(&mut self, site: &Node, operand: &Node, (kind, detail): (&str, &str)) {
        self.emitter.row(
            Rel::SummaryEffect,
            &[
                self.owner,
                Arg::Str(&site.id),
                Arg::Str(&operand.id),
                Arg::Str(kind),
                Arg::Str(detail),
            ],
        );
    }

    fn projection(&mut self, node: &'f Node, base: &'f Node) -> Result<(), String> {
        let ty = base.ty.as_deref().and_then(|id| self.tables.ty(id).ok());
        let indirect = deref(node) || ty.map_or_else(|| self.implicit_deref(node, base), pointer);
        if indirect {
            self.emit(node, base, ("requires", "valid"));
        }

        // In (*p).field the inner operator already requires p to be valid.
        let explicit = node.kind == NodeKind::FieldAccess && deref(base);
        let operand = if explicit {
            self.body.child(base, 0)?
        } else {
            base
        };
        if let Some(site) = self.store_site(node, (base, operand), indirect || explicit)
            && let Some(detail) = detail(node)
        {
            self.emit(site, operand, ("changes", &detail));
        }
        Ok(())
    }

    fn implicit_deref(&self, field: &Node, base: &Node) -> bool {
        [field, base].iter().any(|node| {
            self.places
                .get(node.id.as_str())
                .is_some_and(|p| matches!(p.path.as_slice(), [Step::Deref(_), Step::Field(_)]))
        })
    }

    fn store_site(
        &self,
        target: &'f Node,
        (base, operand): (&Node, &Node),
        indirect: bool,
    ) -> Option<&'f Node> {
        // A producer can put the write on the projection itself, including
        // stores in constructs that have no separate assignment node.
        let write = self.write(target).filter(|p| {
            matches!(
                (target.kind, p.path.last()),
                (NodeKind::FieldAccess, Some(Step::Field(_)))
                    | (NodeKind::Operator, Some(Step::Deref(_)))
            )
        });
        let assignment = self.stores.get(target.id.as_str()).copied();
        let site = assignment.or_else(|| write.map(|_| target))?;

        // Other producers put the place on the root binding. Without escape
        // evidence a plain record write could just update a local copy.
        let place = write.or_else(|| {
            [base, operand, site]
                .into_iter()
                .find_map(|n| self.write(n))
        });
        let escapes = place.and_then(|p| p.escapes).unwrap_or(indirect);
        escapes.then_some(site)
    }

    fn write(&self, node: &Node) -> Option<&Place> {
        self.places
            .get(node.id.as_str())
            .copied()
            .filter(|p| p.access != AccessMode::Read)
    }
}
