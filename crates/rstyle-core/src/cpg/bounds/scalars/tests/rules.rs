//! Hold the graph and all operation names constant. Removing just one
//! guarantee must prevent the affected result, while unrelated facts survive.
use super::super::test_support::{with_capture, with_walk};
use super::super::{Scalar, ScalarProfile, ScalarRule, Walk};
use crate::cpg::test_captures as capture;

fn result(walk: &mut Walk<'_, '_, '_>) -> Option<Scalar> {
    walk.statement(walk.facts.body.root().unwrap(), 0);
    walk.returned.take()
}

fn requires(walk: &mut Walk<'_, '_, '_>, rule: ScalarRule, expected: Scalar) {
    let name = &walk.facts.body.function.name;
    let mut profile = walk.profile.clone();
    assert!(profile.rules.remove(&rule));
    assert_eq!(result(walk), Some(expected), "{name}");
    let mut restricted = Walk::new(walk.facts, &profile, 2048);
    assert_eq!(result(&mut restricted), None, "{name} without {rule:?}");
}

#[test]
fn storage_semantics_are_required_even_when_the_operations_match() {
    use ScalarRule::*;
    for (name, rule, value) in [
        ("sparse", ZeroInitialization, 48),
        ("nilLookup", SharedMapsWithZeroDefault, 0),
        ("replacedEntry", SharedMapsWithZeroDefault, 70),
        ("appendReuse", ArrayCopiesAndSliceViews, 79),
        ("channelEnd", ClosableFifoChannels, 30),
        ("stringRunes", Utf8TextConversions, 65538),
        ("invalidRune", Utf8TextConversions, 3),
    ] {
        with_capture(capture::VALUES, name, |walk| {
            requires(walk, rule, Scalar::Int(value));
        });
    }
}

#[test]
fn method_calls_and_implicit_results_need_their_own_guarantees() {
    use ScalarRule::*;
    with_walk(capture::METHODS, "typedNil", |walk| {
        requires(walk, BoxedMethodSets, Scalar::Bool(false));
    });
    with_walk(capture::METHODS, "bound", |walk| {
        requires(walk, ImplicitReceiverAdjustment, Scalar::Int(13));
    });
    with_walk(capture::CLOSURE_FRAMES, "named", |walk| {
        requires(walk, ImplicitSlotReturns, Scalar::Int(43));
    });
}

#[test]
fn a_constant_query_and_an_aliasing_view_are_independent() {
    use ScalarRule::*;
    with_walk(capture::NUMERIC_RECORDS, "skip", |walk| {
        requires(walk, UnevaluatedConstantExtents, Scalar::Int(3));
    });
    with_walk(capture::UNSAFE_MEMORY, "align", |walk| {
        requires(walk, UnevaluatedConstantLayouts, Scalar::Int(3));
    });
    for (name, value) in [("shifted", 3), ("window", 25), ("text", 9)] {
        with_walk(capture::UNSAFE_MEMORY, name, |walk| {
            requires(walk, ByteAddressedViews, Scalar::Int(value));
        });
    }
}

#[test]
fn field_identity_and_attribute_lookup_have_separate_contracts() {
    with_capture(capture::METADATA, "tags", |walk| {
        requires(
            walk,
            ScalarRule::FieldTagsAffectIdentity,
            Scalar::Bool(true),
        );
    });
    with_capture(capture::METADATA, "fieldName", |walk| {
        let mut profile = walk.profile.clone();
        profile.rules.remove(&ScalarRule::FieldTagsAffectIdentity);
        let mut independent = Walk::new(walk.facts, &profile, 2048);
        assert_eq!(result(&mut independent), Some(Scalar::Text(b"x".to_vec())));
        profile.reflect.lookup = None;
        let mut restricted = Walk::new(walk.facts, &profile, 2048);
        assert_eq!(result(&mut restricted), None);
    });
}

#[test]
fn omitting_rules_preserves_only_ordinary_arithmetic() {
    let mut contract = capture::contract().remove("scalar").unwrap();
    contract.as_table_mut().unwrap().remove("rules");
    let profile: ScalarProfile = contract.try_into().unwrap();
    assert!(profile.rules.is_empty());
    for (name, expected) in [
        ("bitArithmetic", Some(Scalar::Int(55))),
        ("nilLookup", None),
    ] {
        with_capture(capture::VALUES, name, |walk| {
            let mut restricted = Walk::new(walk.facts, &profile, 2048);
            assert_eq!(result(&mut restricted), expected);
        });
    }
}
