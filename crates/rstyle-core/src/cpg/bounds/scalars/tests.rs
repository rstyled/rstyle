mod rules;

use super::pointers::Address;
use super::test_support::{node, with_capture, with_document, with_walk};
use super::*;
use crate::cpg::model::{Document, Function};
const METADATA: &[u8] = crate::cpg::test_captures::METADATA;

#[test]
fn extracting_components_preserves_their_kind_and_representation() {
    assert_eq!(Scalar::Int(i128::MIN).into_integer(), Some(i128::MIN));
    assert_eq!(Scalar::Bool(false).into_integer(), None);
    assert_eq!(Scalar::Real(1.0).into_integer(), None);
    assert_eq!(Scalar::Int(1).into_real(), None);
    let bits = Scalar::Real(-0.0).into_real().map(f64::to_bits);
    assert_eq!(bits, Some((-0.0f64).to_bits()));

    let items = vec![Scalar::Int(3), Scalar::Bool(true)];
    let tuple = Scalar::Tuple(items.clone());
    let fields = Arc::new(BTreeMap::from([("pair".to_owned(), tuple.clone())]));
    let record = Scalar::Record(fields.clone());
    assert_eq!(record.clone().into_tuple(), None);
    assert_eq!(tuple.clone().into_record(), None);
    assert_eq!(tuple.into_tuple(), Some(items));
    let extracted = record.into_record().unwrap();
    assert!(Arc::ptr_eq(&extracted, &fields));
}

#[test]
fn predeclared_booleans_can_be_read_without_a_folded_fact() {
    for (name, expected) in [("guaranteed", true), ("untouched", false)] {
        with_capture(METADATA, name, |walk| {
            let id = node(walk, NodeKind::Identifier, 0);
            assert_eq!(walk.identifier(id), Some(Scalar::Bool(expected)));
            let operator = node(walk, NodeKind::Operator, 0);
            assert_eq!(walk.effect_statement(operator, 0), None);
        });
    }
}

#[test]
fn a_bare_return_reads_only_the_active_frames_result() {
    let source = crate::cpg::test_captures::CLOSURE_FRAMES;
    with_walk(source, "named", |walk| {
        let ret = walk
            .facts
            .body
            .function
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Return && n.children.is_empty())
            .unwrap();
        let result = walk
            .facts
            .body
            .function
            .symbols
            .iter()
            .find(|s| s.name == "r")
            .unwrap();
        assert_eq!(walk.return_value(ret, 0), None);
        walk.named_return = Some(&result.id);
        walk.locals.insert(&result.id, Scalar::Int(7));
        assert_eq!(walk.return_value(ret, 0), Some(Scalar::Int(7)));
    });
}

const VALUES: &[u8] = crate::cpg::test_captures::VALUES;

fn edited(
    bytes: &[u8],
    name: &str,
    edit: impl FnOnce(&mut Function),
    check: impl FnOnce(&mut Walk<'_, '_, '_>),
) {
    let mut doc: Document = serde_json::from_slice(&zstd::decode_all(bytes).unwrap()).unwrap();
    let function = doc
        .unit
        .as_mut()
        .unwrap()
        .functions
        .as_mut()
        .unwrap()
        .iter_mut()
        .find(|f| f.name == name)
        .unwrap();
    edit(function);
    with_document(&doc, name, check);
}

#[test]
fn a_unit_return_cannot_supply_the_result_of_a_nested_literal() {
    edited(
        METADATA,
        "main",
        |f| {
            let root = f.nodes.iter_mut().find(|n| n.id == f.root).unwrap();
            root.kind = NodeKind::Return;
            root.children.clear();
        },
        |walk| {
            let ret = node(walk, NodeKind::Return, 0);
            assert_eq!(walk.return_value(ret, 0), Some(Scalar::Nil));
            walk.inside_literal = true;
            assert_eq!(walk.return_value(ret, 0), None);
        },
    );
}

#[test]
fn untyped_integer_storage_retains_precision_and_rejects_booleans() {
    with_capture(VALUES, "compound", |walk| {
        let place = walk
            .facts
            .body
            .function
            .nodes
            .iter()
            .find(|n| walk.unbounded_integer(n))
            .unwrap();
        let wide = Scalar::Int(i128::MAX);
        assert_eq!(walk.for_storage(place, wide.clone()), Some(wide));
        assert_eq!(walk.for_storage(place, Scalar::Bool(true)), None);
    });
}

#[test]
fn dependent_constants_and_referenced_operators_are_not_builtins() {
    edited(
        METADATA,
        "guaranteed",
        |f| {
            f.refs[0].status = RefStatus::Dependent;
            let mut reference = f.refs[0].clone();
            reference.node = f
                .nodes
                .iter()
                .find(|n| n.kind == NodeKind::Operator)
                .unwrap()
                .id
                .clone();
            f.refs.push(reference);
        },
        |walk| {
            let id = node(walk, NodeKind::Identifier, 0);
            assert_eq!(walk.identifier(id), None);
            let op = node(walk, NodeKind::Operator, 0);
            assert_eq!(walk.operation(op, 0), None);
            assert_eq!(walk.effect_statement(op, 0), None);
            assert!(walk.values.is_empty());
        },
    );
}

#[test]
fn operations_require_the_expected_operand_count() {
    edited(
        METADATA,
        "guaranteed",
        |f| {
            let op = f
                .nodes
                .iter_mut()
                .find(|n| n.kind == NodeKind::Operator)
                .unwrap();
            op.children.clear();
        },
        |walk| {
            let op = node(walk, NodeKind::Operator, 0);
            assert_eq!(walk.operation(op, 0), None);
        },
    );
}

#[test]
fn a_numeric_condition_does_not_select_a_branch() {
    edited(
        METADATA,
        "guaranteed",
        |f| {
            let op = f
                .nodes
                .iter_mut()
                .find(|n| n.kind == NodeKind::Operator)
                .unwrap();
            op.kind = NodeKind::If;
            op.operator = None;
        },
        |walk| {
            let branch = node(walk, NodeKind::If, 0);
            assert_eq!(walk.statement(branch, 0), None);
            assert_eq!(walk.values.len(), 1);
        },
    );
}

#[test]
fn unsupported_and_non_integer_compound_results_leave_the_target_alone() {
    for operator in ["eq", "unknown"] {
        edited(
            VALUES,
            "closureStore",
            |f| {
                let op = f
                    .nodes
                    .iter_mut()
                    .find(|n| n.kind == NodeKind::CompoundAssignment)
                    .unwrap();
                op.operator = Some(operator.into());
            },
            |walk| {
                let op = node(walk, NodeKind::CompoundAssignment, 0);
                let local = walk.facts.local(walk.child(op, 0).unwrap()).unwrap();
                walk.locals.insert(local, Scalar::Int(3));
                assert_eq!(walk.statement(op, 0), None);
                assert_eq!(walk.local_value(local), Some(Scalar::Int(3)));
            },
        );
    }
}

#[test]
fn symbolic_addresses_require_consistent_layout_and_relative_operations() {
    with_capture(METADATA, "liveRaw", |walk| {
        let n = &walk.facts.body.function.symbols[0];
        let origin = n.ty.as_deref().unwrap();
        let local = Address::Local(n.id.clone());
        let word = walk.address_word(&local, origin).unwrap();
        assert_eq!(
            walk.word_operation("sub", word.clone(), word.clone()),
            Some(Scalar::Int(0))
        );
        assert_eq!(walk.word_operation("add", word.clone(), word), None);
        let field = Address::Field(Box::new(local), "x".into());
        assert_eq!(walk.address_word(&field, origin), None);
        assert_eq!(walk.address_word(&Address::Heap(0), origin), None);
    });
}

#[test]
fn array_pointer_indexing_requires_a_live_sequence() {
    with_capture(METADATA, "byValue", |walk| {
        let at = node(walk, NodeKind::IndexAccess, 1);
        let p = walk.facts.local(walk.child(at, 0).unwrap()).unwrap();
        walk.locals.insert(p, Scalar::Pointer(None));
        assert_eq!(walk.value(at, 0), None);
        walk.heap.push(Scalar::Int(3));
        walk.locals
            .insert(p, Scalar::Pointer(Some(Address::Heap(0))));
        assert_eq!(walk.value(at, 0), None);
        assert!(!walk.values.contains_key(at.id.as_str()));
        walk.heap[0] = Scalar::Sequence([Scalar::Int(3), Scalar::Int(7)].into());
        assert_eq!(walk.value(at, 0), Some(Scalar::Int(7)));
    });
}

#[test]
fn an_index_result_type_must_match_the_pointed_array_element() {
    edited(
        METADATA,
        "byValue",
        |f| {
            let at = f
                .nodes
                .iter_mut()
                .filter(|n| n.kind == NodeKind::IndexAccess)
                .nth(1)
                .unwrap();
            at.ty.clone_from(&f.symbols[0].ty);
        },
        |walk| {
            let at = node(walk, NodeKind::IndexAccess, 1);
            let p = walk.facts.local(walk.child(at, 0).unwrap()).unwrap();
            let array = Scalar::Sequence([Scalar::Int(3), Scalar::Int(7)].into());
            let ptr = walk.fresh_pointer(array).unwrap();
            walk.locals.insert(p, ptr);
            assert_eq!(walk.index_value(at, 0), None);
        },
    );
}

#[test]
fn a_non_integer_index_cannot_publish_an_element_value() {
    edited(
        METADATA,
        "byValue",
        |f| {
            let at = f
                .nodes
                .iter_mut()
                .find(|n| n.kind == NodeKind::IndexAccess)
                .unwrap();
            at.children.swap(0, 1);
        },
        |walk| {
            let at = node(walk, NodeKind::IndexAccess, 0);
            let q = walk.facts.local(walk.child(at, 1).unwrap()).unwrap();
            walk.locals
                .insert(q, Scalar::Sequence([Scalar::Int(3), Scalar::Int(7)].into()));
            assert_eq!(walk.index_value(at, 0), None);
            assert!(!walk.values.contains_key(at.id.as_str()));
        },
    );
}

#[test]
fn a_nil_channel_range_cannot_finish_or_execute_its_body() {
    with_capture(VALUES, "channelCount", |walk| {
        let head = node(walk, NodeKind::For, 0);
        assert_eq!(walk.iterate(head, Scalar::Channel(None), 0), None);
        assert!(walk.values.is_empty());
        assert!(walk.locals.is_empty());
    });
}

#[test]
fn a_truncated_assignment_cannot_write_a_default_value() {
    edited(
        METADATA,
        "byValue",
        |f| {
            let assignment = f
                .nodes
                .iter_mut()
                .find(|n| n.kind == NodeKind::Assignment)
                .unwrap();
            assignment.children.truncate(1);
        },
        |walk| {
            let assignment = node(walk, NodeKind::Assignment, 0);
            assert_eq!(walk.statement(assignment, 0), None);
            assert!(walk.locals.is_empty());
        },
    );
}

#[test]
fn indexing_a_pointer_requires_its_target_to_describe_the_array_elements() {
    let mut doc: Document = serde_json::from_slice(&zstd::decode_all(METADATA).unwrap()).unwrap();
    let mut target = None;
    with_document(&doc, "byValue", |walk| {
        let at = node(walk, NodeKind::IndexAccess, 1);
        let pointer = walk.child(at, 0).unwrap();
        target.clone_from(&walk.facts.ty(pointer).unwrap().target);
    });
    let target = target.unwrap();
    let array = doc
        .unit
        .as_mut()
        .unwrap()
        .types
        .iter_mut()
        .find(|t| t.id == target)
        .unwrap();
    assert!(array.element.take().is_some());
    with_document(&doc, "byValue", |walk| {
        let at = node(walk, NodeKind::IndexAccess, 1);
        let p = walk.facts.local(walk.child(at, 0).unwrap()).unwrap();
        let array = Scalar::Sequence([Scalar::Int(3), Scalar::Int(7)].into());
        let ptr = walk.fresh_pointer(array).unwrap();
        walk.locals.insert(p, ptr);
        assert_eq!(walk.index_value(at, 0), None);
    });
}
