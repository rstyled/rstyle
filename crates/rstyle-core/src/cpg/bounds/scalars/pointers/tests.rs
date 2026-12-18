use super::super::storage::{MAX_ITEMS, View};
use super::super::test_support::{node, with_walk};
use super::*;
use crate::cpg::model::Document;

const SOURCE: &str = include_str!("../../../testdata/scalars-go.cpg.json");

#[test]
fn heap_limit_does_not_alias_a_live_pointer() {
    with_walk(SOURCE, "namedPtr", |w| {
        for i in 0..MAX_ITEMS {
            assert_eq!(
                w.allocate_address(Scalar::Int(i as i128)),
                Some(Address::Heap(i))
            );
        }
        assert_eq!(w.fresh_pointer(Scalar::Int(9)), None);
        assert_eq!(w.pointed(&Address::Heap(0)), Some(Scalar::Int(0)));
        assert_eq!(w.heap.len(), MAX_ITEMS);
    });
}

#[test]
fn whole_array_writes_preserve_length_and_are_visible_through_aliases() {
    with_walk(SOURCE, "overlap", |w| {
        let initial = [Scalar::Int(1), Scalar::Int(2)];
        let addr = w
            .allocate_address(Scalar::Sequence(initial.clone().into()))
            .unwrap();
        let alias = Address::Cell(0, 1);
        assert_eq!(w.write_address(&addr, Scalar::Int(9)), None);
        assert_eq!(
            w.write_address(&addr, Scalar::Sequence([Scalar::Int(4)].into())),
            None
        );
        assert_eq!(w.pointed(&addr), Some(Scalar::Sequence(initial.into())));
        w.write_address(
            &addr,
            Scalar::Sequence([Scalar::Int(4), Scalar::Int(8)].into()),
        )
        .unwrap();
        assert_eq!(w.pointed(&alias), Some(Scalar::Int(8)));
        let overrun = Address::Array(View::window(0, 1, 2));
        assert_eq!(w.pointed(&overrun), None);
    });
}

#[test]
fn field_access_requires_an_addressable_record() {
    with_walk(SOURCE, "namedPtr", |w| {
        let field = node(w, NodeKind::FieldAccess, 0);
        let base = w.child(field, 0).unwrap();
        let id = w.facts.local(base).unwrap();
        let deref = node(w, NodeKind::Operator, 0);
        w.store(id, Scalar::Nil).unwrap();
        assert_eq!(w.address(deref, 0), None);
        w.store(id, Scalar::Pointer(None)).unwrap();
        assert_eq!(w.address(field, 0), None);
        let scalar = w.allocate_address(Scalar::Int(5)).unwrap();
        w.store(id, Scalar::Pointer(Some(scalar.clone()))).unwrap();
        assert_eq!(w.address(field, 0), None);
        let invented = Address::Field(Box::new(scalar.clone()), "X".into());
        assert_eq!(w.pointed(&invented), None);
        assert_eq!(w.write_address(&invented, Scalar::Int(8)), None);
        assert_eq!(w.replace_slot(&invented, Scalar::Int(9)), None);
        assert_eq!(w.write_binding(&scalar, Scalar::Int(9)), None);
        assert_eq!(w.pointed(&scalar), Some(Scalar::Int(5)));
    });
}

#[test]
fn record_literals_have_addresses_but_primitive_literals_do_not() {
    with_walk(SOURCE, "namedPtr", |w| {
        let record = node(w, NodeKind::RecordConstruction, 0);
        let addr = w.address(record, 0).unwrap();
        assert_eq!(
            w.pointed(&Address::Field(Box::new(addr), "X".into())),
            Some(Scalar::Int(3))
        );
        assert_eq!(w.address(node(w, NodeKind::Literal, 0), 0), None);
    });
}

#[test]
fn field_type_must_match_its_record_declaration() {
    let mut doc: Document = serde_json::from_str(SOURCE).unwrap();
    let functions = doc.unit.as_mut().unwrap().functions.as_mut().unwrap();
    let f = functions.iter_mut().find(|f| f.name == "namedPtr").unwrap();
    let field = f
        .nodes
        .iter_mut()
        .find(|n| n.kind == NodeKind::FieldAccess)
        .unwrap();
    field.ty = None;
    with_walk(&serde_json::to_string(&doc).unwrap(), "namedPtr", |w| {
        let field = node(w, NodeKind::FieldAccess, 0);
        assert_eq!(w.field_value(field, 0), None);
    });
}
