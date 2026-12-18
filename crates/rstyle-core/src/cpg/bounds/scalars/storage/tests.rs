use super::super::pointers::Address;
use super::super::test_support::{node, with_capture, with_walk};
use super::*;
use crate::cpg::model::Document;

const SOURCE: &str = crate::cpg::test_captures::SCALARS;
const STORAGE: &[u8] = crate::cpg::test_captures::STORAGE;

#[test]
fn zero_initialization_checks_depth_and_unique_field_names() {
    with_walk(SOURCE, "namedPtr", |w| {
        let record = node(w, NodeKind::RecordConstruction, 0);
        let mut ty = w.facts.ty(record).unwrap().clone();
        let fields = ty.fields.as_mut().unwrap();
        let field_ty = w.facts.type_of(&fields[0].ty).unwrap();
        let mut budget = MAX_ITEMS;
        assert_eq!(w.zero_at(field_ty, 32, &mut budget), Some(Scalar::Int(0)));
        assert_eq!(w.zero_at(field_ty, 33, &mut budget), None);
        fields.push(fields[0].clone());
        assert_eq!(w.zero(&ty), None);
    });
}

#[test]
fn buffer_and_window_limits_prevent_out_of_bounds_writes() {
    with_walk(SOURCE, "overlap", |w| {
        assert_eq!(w.allocate(vec![Scalar::Int(0); MAX_ITEMS + 1].into()), None);
        assert!(w.buffers.is_empty());
        let items: Arc<[Scalar]> = [Scalar::Int(3), Scalar::Int(4)].into();
        w.store_array("a", &items).unwrap();
        let short = [Scalar::Int(5)].into();
        assert_eq!(w.store_array("a", &short), None);
        let first = View::window(w.array_slots["a"], 0, 1);
        assert_eq!(w.set(first, 1, Scalar::Int(9)), None);
        assert_eq!(w.local_value("a"), Some(Scalar::Sequence(items)));
    });
}

#[test]
fn incomplete_sources_cannot_partially_update_a_copy_or_append() {
    with_walk(SOURCE, "overlap", |w| {
        let append = node(w, NodeKind::Call, 0);
        let view = w.child(append, 2).unwrap();
        let base = w.child(view, 0).unwrap();
        let id = w.facts.local(base).unwrap();
        let slot = w.allocate([Scalar::Int(1), Scalar::Int(2)].into()).unwrap();
        let missing_tail = View::window(slot, 0, 3);
        w.store(id, Scalar::Slice(missing_tail)).unwrap();
        let dest = View::window(slot, 0, 2);
        assert_eq!(w.append_arguments(append, 0), None);
        assert_eq!(w.copy_slice(append, dest, 0), None);
        assert_eq!(w.append_slice(missing_tail, vec![Scalar::Int(3)]), None);
        assert_eq!(w.buffers.len(), 1);
        assert_eq!(w.element(dest, 0), Some(&Scalar::Int(1)));
    });
}

#[test]
fn record_pointers_cannot_be_sized_or_sliced_like_arrays() {
    with_walk(SOURCE, "namedPtr", |w| {
        w.statement(node(w, NodeKind::LocalDeclaration, 0), 0)
            .unwrap();
        w.statement(node(w, NodeKind::LocalDeclaration, 1), 0)
            .unwrap();
        let field = node(w, NodeKind::FieldAccess, 0);
        let pointer = w.child(field, 0).unwrap();
        assert!(matches!(
            w.value(pointer, 0),
            Some(Scalar::Pointer(Some(_)))
        ));
        assert_eq!(w.view(pointer, 0), None);
        assert_eq!(w.size(pointer, &w.profile.byte_length, 0), None);
        assert_eq!(w.array_address_view(&Address::Heap(0), 1), None);
    });
}

#[test]
fn a_write_builtin_cannot_be_evaluated_as_a_read_or_with_the_wrong_arity() {
    with_walk(SOURCE, "overlapCopy", |w| {
        w.statement(node(w, NodeKind::LocalDeclaration, 0), 0)
            .unwrap();
        let copy = node(w, NodeKind::Call, 0);
        let dest = w.view(w.child(copy, 1).unwrap(), 0).unwrap();
        assert_eq!(w.mutate_slice(copy, &w.profile.copy, 0), None);
        assert_eq!(w.update_slice((copy, &w.profile.clear), dest, 0), None);
        assert_eq!(w.element(dest, 0), Some(&Scalar::Int(2)));
    });
}

#[test]
fn invalid_builtin_operand_types_stay_unknown() {
    with_walk(SOURCE, "bytesCopied", |w| {
        let text = node(w, NodeKind::Literal, 0);
        assert_eq!(w.index(text, 0), None);
        assert_eq!(w.size(text, &w.profile.capacity, 0), None);
        let copy = node(w, NodeKind::Call, 0);
        w.statement(node(w, NodeKind::LocalDeclaration, 0), 0)
            .unwrap();
        assert_eq!(w.extreme(copy, &w.profile.minimum, 0), None);
        assert_eq!(w.make_slice(copy, 0), None);
        assert_eq!(w.new_variable(copy, text, 0), None);
    });
    with_capture(STORAGE, "appendAndClear", |w| {
        let append = node(w, NodeKind::Call, 1);
        let dest = View::window(w.allocate([Scalar::Int(1)].into()).unwrap(), 0, 1);
        assert_eq!(w.copy_slice(append, dest, 0), None);
        assert_eq!(w.element(dest, 0), Some(&Scalar::Int(1)));
    });
}

#[test]
fn missing_sequence_shape_or_non_list_slice_roles_are_not_defaults() {
    let mut doc: Document = serde_json::from_str(SOURCE).unwrap();
    let unit = doc.unit.as_mut().unwrap();
    let ty = unit
        .types
        .iter_mut()
        .find(|t| t.kind == TypeKind::Sequence && t.fixed == Some(false))
        .unwrap();
    ty.fixed = None;
    let roles = unit.extensions.as_mut().unwrap()
        [&crate::cpg::test_captures::scalars().slice_bounds]
        .as_object_mut()
        .unwrap();
    for entry in roles.values_mut() {
        *entry = serde_json::json!("high");
    }
    with_walk(&serde_json::to_string(&doc).unwrap(), "overlap", |w| {
        assert_eq!(w.array(node(w, NodeKind::Array, 0), 0), None);
        assert_eq!(w.slice(node(w, NodeKind::Extension, 0), 0), None);
        assert!(w.buffers.is_empty());
    });
}

#[test]
fn invalid_element_types_prevent_spread_and_clear() {
    let raw = zstd::decode_all(STORAGE).unwrap();
    let mut doc: Document = serde_json::from_slice(&raw).unwrap();
    let types = &mut doc.unit.as_mut().unwrap().types;
    let unit = types
        .iter()
        .find(|t| t.kind == TypeKind::Unit)
        .unwrap()
        .id
        .clone();
    for ty in types
        .iter_mut()
        .filter(|t| t.kind == TypeKind::Sequence && t.fixed == Some(false))
    {
        ty.element = Some(unit.clone());
    }
    let input = serde_json::to_string(&doc).unwrap();
    with_walk(&input, "appendText", |w| {
        let append = node(w, NodeKind::Call, 1);
        assert_eq!(w.append_arguments(append, 0), None);
    });
    with_walk(&input, "appendAndClear", |w| {
        let clear = node(w, NodeKind::Call, 2);
        let dest = View::window(w.allocate([Scalar::Int(3)].into()).unwrap(), 0, 1);
        assert_eq!(w.update_slice((clear, &w.profile.clear), dest, 0), None);
        assert_eq!(w.element(dest, 0), Some(&Scalar::Int(3)));
    });
}

#[test]
fn subslice_indices_are_checked_before_adding_the_backing_offset() {
    let view = View::window(3, 1, 2);
    assert_eq!(view.position(1), Some((3, 2)));
    assert_eq!(view.position(2), None);
    assert_eq!(view.position(usize::MAX), None);
    assert_eq!(View::window(3, usize::MAX, 2).position(1), None);
}
