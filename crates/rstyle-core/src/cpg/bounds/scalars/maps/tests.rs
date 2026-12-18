use super::super::storage::MAX_ITEMS;
use super::super::test_support::{node, with_capture, with_walk};
use super::*;
use crate::cpg::model::Document;

const SOURCE: &str = crate::cpg::test_captures::SCALARS;
const VALUES: &[u8] = crate::cpg::test_captures::VALUES;
const METADATA: &[u8] = crate::cpg::test_captures::METADATA;

#[test]
fn map_limit_preserves_existing_slots_and_the_walk_budget() {
    with_walk(SOURCE, "mapAlias", |w| {
        for slot in 0..MAX_ITEMS {
            assert_eq!(w.map(Items::new()), Some(Scalar::Map(Some(slot))));
        }
        let remaining = w.remaining;
        assert_eq!(w.map(Items::new()), None);
        assert_eq!(w.remaining, remaining);
        assert_eq!(w.maps.len(), MAX_ITEMS);
    });
}

#[test]
fn an_oversized_map_literal_is_rejected_before_evaluating_its_entries() {
    let mut doc: Document = serde_json::from_str(SOURCE).unwrap();
    let functions = doc.unit.as_mut().unwrap().functions.as_mut().unwrap();
    let f = functions.iter_mut().find(|f| f.name == "mapAlias").unwrap();
    let pair = f
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Tuple)
        .unwrap()
        .clone();
    let entries: Vec<_> = pair
        .children
        .iter()
        .map(|id| f.nodes.iter().find(|n| n.id == *id).unwrap().clone())
        .collect();
    let mut keys = Vec::new();
    for i in 0..MAX_ITEMS {
        let mut extra = pair.clone();
        extra.id = format!("pair-{i}");
        extra.children.clear();
        for mut item in entries.clone() {
            item.id = format!("{}-{i}", item.id);
            // The captured entry uses key 1. Give each new pair a distinct key and value.
            let literal = (i + 2).to_string();
            item.value.as_mut().unwrap().value = Some(literal.clone());
            item.literal = Some(literal);
            extra.children.push(item.id.clone());
            f.nodes.push(item);
        }
        keys.push(extra.id.clone());
        f.nodes.push(extra);
    }
    let map = f
        .nodes
        .iter_mut()
        .find(|n| n.kind == NodeKind::Array)
        .unwrap();
    map.children.extend(keys);
    with_walk(&serde_json::to_string(&doc).unwrap(), "mapAlias", |w| {
        let budget = w.remaining;
        assert_eq!(w.map_literal(node(w, NodeKind::Array, 0), 0), None);
        assert_eq!(w.remaining, budget);
        assert!(w.maps.is_empty());
    });
}

#[test]
fn a_reflected_type_is_not_a_boxed_primitive_key() {
    with_capture(METADATA, "same", |w| {
        let ty = w.value(node(w, NodeKind::Call, 0), 0).unwrap();
        assert!(matches!(ty, Scalar::ReflectedType(_)));
        assert_eq!(w.dynamic_key(ty), None);
    });
}

#[test]
fn mutation_requires_a_map_and_the_active_write_site() {
    with_walk(SOURCE, "mapAlias", |w| {
        let decl = node(w, NodeKind::LocalDeclaration, 0);
        w.statement(decl, 0).unwrap();
        let call = node(w, NodeKind::Call, 0);
        let key = Key::Int(1);
        assert_eq!(w.map_builtin(call, &w.profile.clear, 0), None);
        let alias = node(w, NodeKind::LocalDeclaration, 1);
        assert_eq!(w.map_builtin(alias, &w.profile.clear, 0), None);
        assert_eq!(w.mutate_map((alias, &w.profile.delete), Some(0), 0), None);
        assert_eq!(w.maps[0].get(&key), Some(&Scalar::Int(3)));
    });
}

#[test]
fn inconsistent_lookup_and_tuple_evidence_cannot_bind_a_partial_result() {
    with_capture(VALUES, "replacedEntry", |w| {
        let tuple = node(w, NodeKind::PatternTuple, 0);
        let scalar = node(w, NodeKind::PatternBinding, 0);
        let access = node(w, NodeKind::IndexAccess, 1);
        let base = w.child(access, 0).unwrap();
        assert_eq!(w.map_bindings(scalar, access, 0), None);
        assert_eq!(w.pair_bindings(scalar, Scalar::Int(7), true), None);
        assert!(w.locals.is_empty());
        // A bare nil lacks even a typed map header.
        w.store(w.facts.local(base).unwrap(), Scalar::Nil).unwrap();
        assert_eq!(w.map_bindings(tuple, access, 0), None);
        assert_eq!(w.locals.len(), 1);
    });
}

#[test]
fn nested_map_keys_omit_only_the_configured_record_member() {
    let record = Scalar::Record(
        BTreeMap::from([
            ("discard".into(), Scalar::Int(9)),
            ("retain".into(), Scalar::Int(4)),
        ])
        .into(),
    );
    let array = Scalar::Sequence([record].into());
    for (ignored, kept, value) in [("discard", "retain", 4), ("retain", "discard", 9)] {
        let key = Key::Record(vec![(kept.into(), Key::Int(value))]);
        assert_eq!(Key::of(&array, ignored), Some(Key::Array(vec![key])));
    }
}
