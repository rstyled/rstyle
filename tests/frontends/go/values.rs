//! Compare the exact values at Go return operands with the output of running
//! testdata/go-values.go under Go 1.27.2. Rebuild the capture in module
//! example.org/values (go 1.27) with rstyle-go cpg --source . --out <capture>,
//! then compress the resulting unit with zstd.

use super::support::{Returns, capture, integer, returns};
use rstyle_core::cpg::bounds::ExactValue;
use serde_json::{Value, json};
use std::sync::LazyLock;

static CAPTURE: LazyLock<Value> = LazyLock::new(|| {
    capture(
        include_bytes!("testdata/go-values.cpg.json.zst"),
        include_str!("testdata/go-values.go"),
    )
});
static RESULTS: LazyLock<Returns> = LazyLock::new(|| returns(CAPTURE.clone()));

#[test]
fn writes_follow_the_selected_storage_and_evaluation_order() {
    for (name, n) in [
        ("appendFresh", 13),
        ("appendReuse", 79),
        ("parallel", 513),
        ("compound", 194),
        ("channelEnd", 30),
        ("sparse", 48),
        ("freshPointer", 15),
        ("convertedPointer", 7),
        ("convertedSlice", 75),
        ("copiedArray", 69),
        ("arrayPointer", 4696),
        ("nilLookup", 0),
        ("replacedEntry", 70),
    ] {
        assert_eq!(RESULTS[name], integer(n), "{name}");
    }
    assert_eq!(RESULTS["nilView"], Some(ExactValue::Boolean(true)));
}

#[test]
fn conversions_and_arithmetic_respect_go_operand_types() {
    for (name, n) in [
        ("stringBytes", 107),
        ("stringRunes", 65538),
        ("invalidRune", 3),
        ("bitArithmetic", 55),
        ("signedDivision", -128),
        ("roundedSum", 0),
        ("complexParts", 2),
    ] {
        assert_eq!(RESULTS[name], integer(n), "{name}");
    }
    for (name, expected) in [
        ("negativeZero", true),
        ("infinity", true),
        ("mismatchedTypes", false),
    ] {
        assert_eq!(RESULTS[name], Some(ExactValue::Boolean(expected)), "{name}");
    }
}

#[test]
fn unknown_indices_and_guaranteed_panics_prevent_a_result() {
    for name in [
        "unsupportedIndex",
        "invalidStore",
        "failedConversion",
        "closedSend",
    ] {
        assert_eq!(RESULTS[name], None, "{name}");
    }
}

#[test]
fn malformed_slice_roles_withdraw_only_the_affected_result() {
    let mut input = CAPTURE.clone();
    let key = node(&mut input, "appendReuse", "original_kind", "SliceExpr")["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let roles = &input["unit"]["extensions"]["go:slice-bounds"][&key];
    assert_eq!(*roles, json!(["high", "max"]));
    for invalid in [["max", "high"], ["high", "high"], ["low", "max"]] {
        let mut control = input.clone();
        control["unit"]["extensions"]["go:slice-bounds"][&key] = json!(invalid);
        let results = returns(control);
        assert_eq!(results["appendReuse"], None, "{invalid:?}");
        assert_eq!(results["appendFresh"], integer(13));
    }
}

#[test]
fn nonstandard_functions_cannot_inherit_math_semantics_by_name() {
    let mut input = CAPTURE.clone();
    let defs = input["unit"]["definitions"].as_array_mut().unwrap();
    let inf = defs
        .iter_mut()
        .find(|def| def["operation"] == "go:math.Inf")
        .unwrap();
    inf["standard"] = json!(false);
    let results = returns(input);
    assert_eq!(results["infinity"], None);
    assert_eq!(results["negativeZero"], Some(ExactValue::Boolean(true)));
}

#[test]
fn channel_capacity_and_evaluation_of_receive_operands_match_go() {
    for (name, n) in [
        ("nilChannelSize", 0),
        ("bufferedSize", 14),
        ("channelCount", 2),
        ("evaluateSubscript", 30),
        ("channelControl", 3),
    ] {
        assert_eq!(RESULTS[name], integer(n), "{name}");
    }
    for name in [
        "invalidClose",
        "closeNil",
        "blockedSend",
        "blockedReceive",
        "nilRead",
        "overflowChannel",
    ] {
        assert_eq!(RESULTS[name], None, "{name}");
    }
}

#[test]
fn value_copies_and_shared_cells_remain_distinct_across_frames() {
    for (name, n) in [
        ("tupleDiscard", 7),
        ("arrayCast", 47),
        ("recordCast", 47),
        ("closureStore", 44),
        ("concreteRecord", 8),
        ("pointerLiteral", 3),
        ("arrayPassed", 2),
        ("arrayWindow", 73),
        ("assignedWildcard", 1),
        ("convertedPointerIdentity", 8),
        ("simpleLoop", 6),
        ("declaredInLoop", 12),
    ] {
        assert_eq!(RESULTS[name], integer(n), "{name}");
    }
    for name in ["noTail", "nilPassed"] {
        assert_eq!(RESULTS[name], Some(ExactValue::Boolean(true)), "{name}");
    }
    for name in [
        "nilMapWrite",
        "pointerOnNil",
        "unknownLoop",
        "loopWithCall",
        "mixedAliases",
        "escapedClosure",
        "untransferable",
        "unsupportedClosure",
        "escapedEnvironment",
        "unverifiedPointer",
    ] {
        assert_eq!(RESULTS[name], None, "{name}");
    }
}

#[test]
fn equality_and_type_assertions_use_the_dynamic_go_type() {
    for (name, expected) in [
        ("nilInterfaces", true),
        ("emptyInterface", true),
        ("boxedRight", true),
        ("boxedChannel", true),
        ("nilAssertion", false),
        ("aliasToSelf", true),
        ("boxedReverse", false),
        ("boxedComplex", true),
        ("boxedFloat", true),
        ("boxedBool", true),
        ("boxedText", false),
        ("boxedRune", true),
        ("channelsEqual", false),
        ("arraysEqual", true),
        ("recordsEqual", true),
        ("recordsUnequal", false),
        ("localPointers", false),
        ("cellPointers", false),
        ("impossibleWidth", false),
        ("assertedInterface", true),
        ("noMethod", false),
        ("countSigned", true),
        ("nonLiteralBool", true),
    ] {
        assert_eq!(RESULTS[name], Some(ExactValue::Boolean(expected)), "{name}");
    }
    assert_eq!(RESULTS["dynamicAssertion"], integer(4));
    assert_eq!(RESULTS["unboxedNumber"], integer(4));
    assert_eq!(RESULTS["invalidAssertion"], None);
}

#[test]
fn representable_numeric_results_and_conversion_limits_follow_go() {
    for (name, n) in [
        ("singleOps", 4),
        ("signedFloat", -3),
        ("complexProduct", -41),
        ("complexDivision", 38),
        ("complexFraction", 4),
        ("implicitInteger", 7),
        ("unicodeRunes", 128515),
        ("renameByte", 111),
        ("exactZeroTerms", 8),
        ("explicitComplex", 5),
        ("integerComplex", 3),
        ("dynamicComplex", 32),
        ("untypedParts", 5),
        ("floatCast", 4),
        ("largeUntyped", 9_007_199_254_740_992),
    ] {
        assert_eq!(RESULTS[name], integer(n), "{name}");
    }
    for name in ["scalarCompare", "complexCompare", "positiveInfinity"] {
        assert_eq!(RESULTS[name], Some(ExactValue::Boolean(true)), "{name}");
    }
    for name in [
        "divideByZero",
        "invalidShift",
        "unfencedSum",
        "nonFinite",
        "unknownFloat",
        "beforeOverflow",
        "unknownDivision",
        "largeRuneSequence",
        "largeByteSequence",
    ] {
        assert_eq!(RESULTS[name], None, "{name}");
    }
}

#[test]
fn calls_preserve_sequenced_mutation_and_stop_at_unsupported_transfers() {
    for (name, n) in [
        ("pointerRead", 4),
        ("scalarArgument", 6),
        ("copyMap", 4),
        ("mutateMap", 22),
        ("staticMethod", 7),
    ] {
        assert_eq!(RESULTS[name], integer(n), "{name}");
    }
    for name in [
        "nilReceiver",
        "nilInvoke",
        "unorderedMap",
        "nonLocalEnvironment",
        "directResult",
        "recordParameter",
        "returnedRecord",
        "stackLimit",
        "nestedConversion",
        "nestedInterface",
        "nonPrimitiveParam",
    ] {
        assert_eq!(RESULTS[name], None, "{name}");
    }
}

fn function<'a>(input: &'a mut Value, name: &str) -> &'a mut Value {
    input["unit"]["functions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|f| f["name"] == name)
        .unwrap()
}

fn node<'a>(input: &'a mut Value, name: &str, field: &str, value: &str) -> &'a mut Value {
    function(input, name)["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|n| n[field] == value)
        .unwrap()
}

fn ty<'a>(input: &'a mut Value, id: &Value) -> &'a mut Value {
    input["unit"]["types"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|t| &t["id"] == id)
        .unwrap()
}

#[test]
fn without_complex_constant_facts_only_exact_operands_can_be_reconstructed() {
    let mut input = CAPTURE.clone();
    input["unit"]["extensions"]["go:exact-constants"]
        .as_object_mut()
        .unwrap()
        .retain(|_, entry| entry["kind"] != "complex");
    let results = returns(input);
    assert_eq!(results["explicitComplex"], integer(5));
    assert_eq!(results["untypedParts"], integer(5));
    assert_eq!(results["dynamicComplex"], integer(32));
    assert_eq!(results["largeUntyped"], None);
    assert_eq!(results["integerComplex"], None);
}

#[test]
fn unsupported_float_components_cannot_silently_round_without_a_constant_fact() {
    for invalid in ["1/3".to_owned(), "1".repeat(4097)] {
        let mut input = CAPTURE.clone();
        function(&mut input, "floatCast")["values"] = json!([]);
        node(&mut input, "floatCast", "kind", "literal")["value"]["value"] = json!(invalid);
        let results = returns(input);
        assert_eq!(results["floatCast"], None);
        assert_eq!(results["complexFraction"], integer(4));
    }
}

#[test]
fn missing_or_duplicate_record_members_do_not_bind_by_position() {
    let mut input = CAPTURE.clone();
    node(&mut input, "concreteRecord", "kind", "record_construction")["members"] = json!([]);
    node(&mut input, "recordsEqual", "kind", "record_construction")["members"] = json!(["X", "X"]);
    let results = returns(input);
    assert_eq!(results["concreteRecord"], None);
    assert_eq!(results["recordsEqual"], None);
    assert_eq!(results["recordsUnequal"], Some(ExactValue::Boolean(false)));
}

#[test]
fn array_conversions_require_matching_lengths_and_element_types() {
    let mut input = CAPTURE.clone();
    let dest = node(&mut input, "arrayCast", "kind", "cast")["type"].clone();
    ty(&mut input, &dest)["length"] = json!(1);
    let pointer = node(&mut input, "arrayWindow", "kind", "cast")["type"].clone();
    let target = ty(&mut input, &pointer)["target"].clone();
    let boolean = function(&mut input, "recordsEqual")["signature"]["result"].clone();
    ty(&mut input, &target)["element"] = boolean;
    let results = returns(input);
    assert_eq!(results["arrayCast"], None);
    assert_eq!(results["arrayWindow"], None);
    assert_eq!(results["recordCast"], integer(47));
}

#[test]
fn channel_operations_require_a_recognized_direction() {
    let mut input = CAPTURE.clone();
    let channel = node(&mut input, "channelEnd", "kind", "call")["type"]
        .as_str()
        .unwrap()
        .to_owned();
    let fact = &mut input["unit"]["extensions"]["go:channel-types"][channel];
    assert_eq!(fact["direction"], "both");
    fact["direction"] = json!("invalid");
    let results = returns(input);
    assert_eq!(results["channelEnd"], None);
    assert_eq!(results["channelCount"], None);
    assert_eq!(results["simpleLoop"], integer(6));
}

#[test]
fn inconsistent_loop_bindings_conditions_and_headers_prevent_execution() {
    let mut input = CAPTURE.clone();
    node(&mut input, "channelCount", "kind", "pattern_wildcard")["kind"] = json!("literal");
    node(&mut input, "simpleLoop", "kind", "operator")["operator"] = json!("add");
    let header = node(&mut input, "declaredInLoop", "original_kind", "for.header");
    header["children"].as_array_mut().unwrap().pop();
    let results = returns(input);
    for name in ["channelCount", "simpleLoop", "declaredInLoop"] {
        assert_eq!(results[name], None, "{name}");
    }
    assert_eq!(results["channelEnd"], integer(30));
}

#[test]
fn type_assertions_require_an_interface_source_and_a_boolean_success_flag() {
    let mut input = CAPTURE.clone();
    let int = function(&mut input, "dynamicAssertion")["signature"]["result"].clone();
    node(&mut input, "dynamicAssertion", "kind", "identifier")["type"] = int.clone();
    let pair = node(&mut input, "countSigned", "kind", "cast")["type"].clone();
    ty(&mut input, &pair)["items"][1] = int;
    let results = returns(input);
    assert_eq!(results["dynamicAssertion"], None);
    assert_eq!(results["countSigned"], None);
    assert_eq!(results["unboxedNumber"], integer(4));
}

#[test]
fn argument_positions_and_types_are_checked_before_invocation() {
    let mut input = CAPTURE.clone();
    let boolean = function(&mut input, "recordsEqual")["signature"]["result"].clone();
    node(&mut input, "scalarArgument", "literal", "4")["type"] = boolean;
    function(&mut input, "(meter).plus")["signature"]["parameters"][0]["position"] = json!(1);
    let results = returns(input);
    assert_eq!(results["scalarArgument"], None);
    assert_eq!(results["staticMethod"], None);
    assert_eq!(results["pointerRead"], integer(4));
}

#[test]
fn matching_language_alone_cannot_authorize_exact_storage_results() {
    let mut raw = CAPTURE.clone();
    assert_eq!(RESULTS["appendReuse"], integer(79));
    raw["producer"]["version"] = json!("0.2.0");
    assert_eq!(returns(raw)["appendReuse"], None);
}
