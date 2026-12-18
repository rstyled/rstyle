//! Direct tuple bindings, densely initialized sequences, and by-value record fields.
use super::{Scalar, Walk};
use crate::cpg::model::{Node, NodeKind, TypeKind};
use std::collections::BTreeMap;
use std::sync::Arc;

impl<'a> Walk<'_, '_, 'a> {
    pub(super) fn binding(&self, place: &Node) -> Option<&'a str> {
        if place.kind == NodeKind::PatternBinding
            && place.children.is_empty()
            && place.binding_mode.as_deref().unwrap_or("value") == "value"
        {
            self.bindings.get(place.id.as_str()).copied()
        } else {
            self.facts
                .local(place)
                .filter(|id| self.locals.contains_key(id))
        }
    }

    pub(super) fn assign(
        &mut self,
        (place, rhs): (&'a Node, &'a Node),
        kind: NodeKind,
        depth: usize,
    ) -> Option<()> {
        let declaration =
            kind == NodeKind::LocalDeclaration && place.kind == NodeKind::PatternTuple;
        let parallel = kind == NodeKind::Assignment && place.kind == NodeKind::Tuple;
        if (declaration || parallel)
            && rhs.kind == NodeKind::Tuple
            && place.children.len() == rhs.children.len()
        {
            return self.parallel_bindings(place, rhs, depth);
        }
        if declaration && rhs.kind == NodeKind::IndexAccess {
            return self.map_bindings(place, rhs, depth);
        }
        self.assign_or_unpack((place, rhs), kind, depth)
    }

    fn assign_or_unpack(
        &mut self,
        (place, rhs): (&'a Node, &'a Node),
        kind: NodeKind,
        depth: usize,
    ) -> Option<()> {
        if kind == NodeKind::LocalDeclaration && place.kind == NodeKind::PatternTuple {
            let receive = rhs.kind == NodeKind::Operator
                && rhs.operator.as_deref() == Some(&self.profile.receive)
                && rhs.children.len() == 1
                && self.facts.reference(rhs).is_none();
            if receive || rhs.kind == NodeKind::Cast {
                let (item, ok) = self.comma_ok(rhs, depth)?;
                return self.pair_bindings(place, item, ok);
            }
        }
        self.assign_one((place, rhs), kind, depth)
    }

    fn comma_ok(&mut self, rhs: &'a Node, depth: usize) -> Option<(Scalar, bool)> {
        if rhs.kind == NodeKind::Cast {
            self.asserted(rhs, depth, true)
        } else {
            self.receive(rhs, depth)
        }
    }

    fn assign_one(
        &mut self,
        (place, rhs): (&'a Node, &'a Node),
        kind: NodeKind,
        depth: usize,
    ) -> Option<()> {
        if kind == NodeKind::Assignment {
            if place.kind == NodeKind::FieldAccess
                || (place.kind == NodeKind::Operator && place.operator.as_deref() == Some("deref"))
            {
                return self.assign_address(place, rhs, depth);
            }
            if place.kind == NodeKind::IndexAccess {
                return self.assign_index(place, rhs, depth);
            }
        }
        self.assign_local((place, rhs), kind, depth)
    }

    fn assign_address(&mut self, place: &'a Node, rhs: &'a Node, depth: usize) -> Option<()> {
        let address = self.address(place, depth)?;
        let value = self.value(rhs, depth)?;
        self.write_address(&address, self.for_storage(place, value)?)
    }

    fn assign_index(&mut self, place: &'a Node, rhs: &'a Node, depth: usize) -> Option<()> {
        let source = self.child(place, 0)?;
        if self.facts.ty(source)?.kind == TypeKind::Map {
            return self.map_assign(place, rhs, depth);
        }
        let view = self.view(source, depth)?;
        self.assign_element((place, rhs), view, depth)
    }

    fn assign_element(
        &mut self,
        (place, rhs): (&'a Node, &'a Node),
        view: super::storage::View,
        depth: usize,
    ) -> Option<()> {
        let i = self.index(self.child(place, 1)?, depth)?;
        if i >= view.len {
            return None;
        }
        let value = self.assignment_value(place, rhs, depth)?;
        self.set(view, i, value)
    }

    fn assign_local(
        &mut self,
        (place, rhs): (&'a Node, &'a Node),
        kind: NodeKind,
        depth: usize,
    ) -> Option<()> {
        let value = self.assignment_value(place, rhs, depth)?;
        if place.kind == NodeKind::PatternWildcard {
            return Some(());
        }
        let symbol = if kind == NodeKind::LocalDeclaration {
            self.binding(place)?
        } else {
            self.facts
                .local(place)
                .filter(|s| self.locals.contains_key(s))?
        };
        self.store(symbol, value)
    }

    fn assignment_value(&mut self, place: &'a Node, rhs: &'a Node, depth: usize) -> Option<Scalar> {
        self.write_at = matches!(
            place.kind,
            NodeKind::PatternBinding | NodeKind::PatternWildcard | NodeKind::Identifier
        )
        .then_some(&rhs.id);
        let value = self.value(rhs, depth)?;
        if place.kind == NodeKind::PatternWildcard {
            return Some(value);
        }
        let ty = self.facts.ty(place)?;
        if ty.kind == TypeKind::Interface {
            return self.interface_value(ty, rhs, value);
        }
        if matches!(value, Scalar::Pointer(Some(_))) && ty.target != self.facts.ty(rhs)?.target {
            return None;
        }
        self.for_storage(place, value)
    }

    pub(super) fn record(&mut self, node: &'a Node, depth: usize) -> Option<Scalar> {
        let ty = self.facts.ty(node)?;
        let record = if ty.kind == TypeKind::Reference {
            self.facts.type_of(ty.target.as_deref()?)?
        } else {
            ty
        };
        let fields = record.fields.as_deref()?;
        if fields.len() > 128 || node.children.len() > fields.len() {
            return None;
        }
        let mut items = BTreeMap::new();
        if node
            .members
            .as_ref()
            .is_some_and(|members| members.len() != node.children.len())
        {
            return None;
        }
        for (i, child) in node.children.iter().enumerate() {
            let name = match &node.members {
                Some(names) => names.get(i)?,
                None => &fields.get(i)?.name,
            };
            let def = fields.iter().find(|field| &field.name == name)?;
            let value = self.item_value(
                self.facts.type_of(&def.ty)?,
                self.facts.body.node(child).ok()?,
                depth,
            )?;
            if items.insert(def.name.clone(), value).is_some() {
                return None;
            }
        }
        for field in fields {
            if !items.contains_key(&field.name) {
                let zero = self.zero(self.facts.type_of(&field.ty)?)?;
                items.insert(field.name.clone(), zero);
            }
        }
        let value = Scalar::Record(Arc::new(items));
        if ty.kind == TypeKind::Reference {
            self.fresh_pointer(value)
        } else {
            Some(value)
        }
    }

    fn map_destination(
        &mut self,
        place: &'a Node,
        depth: usize,
    ) -> Option<(usize, super::maps::Key)> {
        let base = self.child(place, 0)?;
        let Scalar::Map(Some(slot)) = self.value(base, depth)? else {
            return None;
        };
        let key = self.map_key(base, self.child(place, 1)?, depth)?;
        Some((slot, key))
    }

    fn map_assign(&mut self, place: &'a Node, rhs: &'a Node, depth: usize) -> Option<()> {
        let (slot, key) = self.map_destination(place, depth)?;
        let value = self.item_value(self.facts.ty(place)?, rhs, depth)?;
        let stored = self.for_storage(place, value)?;
        let map = self.maps.get_mut(slot)?;
        if map.len() >= super::storage::MAX_ITEMS && !map.contains_key(&key) {
            return None;
        }
        map.insert(key, stored);
        Some(())
    }

    fn parallel_bindings(&mut self, place: &'a Node, rhs: &'a Node, depth: usize) -> Option<()> {
        // Evaluate all right-hand expressions against the incoming state before storing any.
        let mut bindings = Vec::new();
        for (p, v) in place.children.iter().zip(&rhs.children) {
            let p = self.facts.body.node(p).ok()?;
            let value = self.value(self.facts.body.node(v).ok()?, depth)?;
            if p.kind != NodeKind::PatternWildcard {
                bindings.push((self.binding(p)?, self.for_storage(p, value)?));
            }
        }
        for (symbol, value) in bindings {
            self.store(symbol, value)?;
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        maps::Key,
        storage::MAX_ITEMS,
        test_support::{node, with_walk},
    };
    use super::{NodeKind, Scalar};
    use serde_json::{Value, json};

    const GO: &str = include_str!("../../testdata/scalars-go.cpg.json");

    #[test]
    fn record_fields_must_exist_and_their_initializers_must_evaluate() {
        with_walk(GO, "namedPtr", |walk| {
            let literal = node(walk, NodeKind::RecordConstruction, 0);
            assert!(matches!(walk.record(literal, 0), Some(Scalar::Record(_))));
            walk.remaining = 0;
            assert_eq!(walk.record(literal, 0), None);
        });
        let mut doc: Value = serde_json::from_str(GO).unwrap();
        let point = doc["unit"]["types"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|ty| ty["spelling"] == "example.org/scalars.Point")
            .unwrap();
        point["fields"] = json!([]);
        with_walk(&doc.to_string(), "namedPtr", |walk| {
            assert_eq!(
                walk.record(node(walk, NodeKind::RecordConstruction, 0), 0),
                None
            );
        });
    }

    #[test]
    fn a_full_map_allows_replacement_but_rejects_growth_without_writing() {
        with_walk(GO, "mapAlias", |walk| {
            for i in 0..2 {
                walk.statement(node(walk, NodeKind::LocalDeclaration, i), 0)
                    .unwrap();
            }
            let assignment = node(walk, NodeKind::Assignment, 0);
            let map = &mut walk.maps[0];
            for i in 2..=MAX_ITEMS {
                map.insert(Key::Int(i as i128), Scalar::Int(0));
            }
            assert_eq!(map.len(), MAX_ITEMS);
            walk.statement(assignment, 0).unwrap();
            assert_eq!(walk.maps[0][&Key::Int(1)], Scalar::Int(7));

            walk.maps[0].remove(&Key::Int(1));
            walk.maps[0].insert(Key::Int(0), Scalar::Int(9));
            let full = walk.maps[0].clone();
            assert_eq!(walk.statement(assignment, 0), None);
            assert_eq!(walk.maps[0], full);
        });
    }
}
