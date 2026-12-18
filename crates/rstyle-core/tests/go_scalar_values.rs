//! The bundled Go frontend capture contains the complete source. The successful native
//! controls returned 52, 23, 30, 187 and 14. The unbuffered send never finishes.
use rstyle_core::cpg::{bounds::ExactValue, layout, model::NodeKind, records};
use serde_json::{Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!("../src/cpg/testdata/scalars-go.cpg.json")).unwrap()
}

fn result(json: Value) -> std::collections::BTreeMap<String, Option<ExactValue>> {
    let doc = layout::bundle(vec![json]).unwrap();
    let out = records::records(
        &doc,
        records::Demand {
            values: true,
            ..Default::default()
        },
    )
    .unwrap();
    let functions = doc.unit.unwrap().functions.unwrap();
    out.into_iter()
        .zip(functions)
        .map(|(record, function)| {
            let last = function
                .nodes
                .iter()
                .filter(|node| node.kind == NodeKind::Return)
                .max_by_key(|node| node.span.as_ref().map(|span| span.start))
                .and_then(|node| node.children.first());
            let known = record.exact_values.unwrap();
            (record.name, last.and_then(|id| known.get(id).cloned()))
        })
        .collect()
}

#[test]
fn sequential_buffers_are_observed_at_the_return_operand() {
    let values = result(fixture());
    for (name, n) in [
        ("overlap", 52),
        ("overlapCopy", 23),
        ("drain", 30),
        ("bytesCopied", 187),
        ("mapAlias", 14),
        ("receiver", 10),
        ("namedPtr", 10),
        ("exact", 4),
        ("skipped", 2),
    ] {
        assert_eq!(
            values[name],
            Some(ExactValue::Integer(n.to_string())),
            "{name}"
        );
    }
    for name in ["blocked", "unknown"] {
        assert_eq!(values[name], None, "{name}");
    }
}

#[test]
fn a_spread_referring_to_the_wrong_node_cannot_produce_a_value() {
    let mut doc = fixture();
    let calls = doc["unit"]["extensions"]["go:spread-arguments"]
        .as_object_mut()
        .unwrap();
    let target = calls
        .values_mut()
        .find(|v| v.as_array().is_some_and(|a| !a.is_empty()))
        .unwrap();
    *target = json!(["unrelated-node"]);
    assert_eq!(result(doc)["overlap"], None);
}

#[test]
fn a_field_bound_to_the_wrong_pointer_target_cannot_produce_a_value() {
    let mut doc = fixture();
    let types = doc["unit"]["types"].as_array_mut().unwrap();
    let int_id = types.iter().find(|t| t["spelling"] == "int").unwrap()["id"].clone();
    let named = types
        .iter_mut()
        .find(|t| t["spelling"] == "example.org/scalars.P")
        .unwrap();
    named["target"] = int_id;
    assert_eq!(result(doc)["namedPtr"], None);
}

fn methods() -> Value {
    serde_json::from_str(include_str!("../src/cpg/testdata/methods-go.cpg.json")).unwrap()
}

#[test]
fn dynamic_and_bound_calls_follow_the_receiver_value() {
    let values = result(methods());
    for (name, n) in [
        ("callA", 6),
        ("callB", 12),
        ("bound", 13),
        ("assertA", 4),
        ("assertB", 3),
    ] {
        assert_eq!(
            values[name],
            Some(ExactValue::Integer(n.to_string())),
            "{name}"
        );
    }
    assert_eq!(values["typedNil"], Some(ExactValue::Boolean(false)));
    assert_eq!(values["incomparable"], None);
}

#[test]
fn a_missing_dynamic_method_target_cannot_select_a_body() {
    let mut input = methods();
    let unit = input["unit"].as_object_mut().unwrap();
    unit["extensions"]
        .as_object_mut()
        .unwrap()
        .remove("go:method-targets");
    let values = result(input);
    assert_eq!(values["callA"], None);
    assert_eq!(values["callB"], None);
    assert_eq!(values["bound"], Some(ExactValue::Integer("13".to_string())));
}

#[test]
fn array_pointer_writes_map_key_types_and_channel_termination_are_preserved() {
    let values = result(
        serde_json::from_str(include_str!(
            "../src/cpg/testdata/array-channel-go.cpg.json"
        ))
        .unwrap(),
    );
    for (name, n) in [("arrayView", 676), ("mapKeys", 239), ("drained", 37)] {
        assert_eq!(
            values[name],
            Some(ExactValue::Integer(n.to_string())),
            "{name}"
        );
    }
    assert_eq!(values["dynamicKey"], Some(ExactValue::Boolean(false)));
    assert_eq!(values["zeroPointer"], Some(ExactValue::Boolean(true)));
    assert_eq!(values["shortSlice"], None);
    assert_eq!(values["openChannel"], None);
}

fn memory_fixture() -> Value {
    serde_json::from_str(include_str!(
        "../src/cpg/testdata/unsafe-memory-go.cpg.json"
    ))
    .unwrap()
}

#[test]
fn memory_views_and_symbolic_addresses_agree_with_native_go() {
    let values = result(memory_fixture());
    for (name, n) in [("shifted", 3), ("window", 25), ("text", 9), ("align", 3)] {
        assert_eq!(
            values[name],
            Some(ExactValue::Integer(n.to_string())),
            "{name}"
        );
    }
    assert_eq!(values["field"], Some(ExactValue::Boolean(true)));
}

#[test]
fn layout_and_operation_controls_change_the_affected_memory_result() {
    let mut doc = memory_fixture();
    let layouts = doc["unit"]["extensions"]["go:address-layouts"]
        .as_object_mut()
        .unwrap();
    let rec = layouts
        .values_mut()
        .find(|lay| lay.get("offsets").is_some())
        .unwrap();
    rec["offsets"][1] = json!(0);
    let def = doc["unit"]["definitions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|d| d["operation"] == "go:unsafe.SliceData")
        .unwrap();
    def["standard"] = json!(false);
    let values = result(doc);
    assert_eq!(values["field"], Some(ExactValue::Boolean(false)));
    assert_eq!(values["window"], None);
    assert_eq!(values["shifted"], Some(ExactValue::Integer("3".into())));
}

#[test]
fn instantiated_widths_variadic_storage_and_multi_value_arguments_reach_the_caller() {
    let values = result(frames());
    for (name, n) in [
        ("narrow", 73),
        ("wide", 329),
        ("packet", 67),
        ("shared", 27),
        ("multi", 68),
        ("multiVar", 68),
        ("clean", 44),
    ] {
        assert_eq!(
            values[name],
            Some(ExactValue::Integer(n.to_string())),
            "{name}"
        );
    }
    for (name, b) in [
        ("emptyPack", true),
        ("emptySpread", false),
        ("nilFn", true),
        ("boxedNilFn", false),
        ("literalFn", false),
    ] {
        assert_eq!(values[name], Some(ExactValue::Boolean(b)), "{name}");
    }
    assert_eq!(values["dirty"], Some(ExactValue::Integer("19".into())));
}

#[test]
fn sequenced_pointer_calls_preserve_aliases_and_loop_posts_follow_the_body() {
    let values = result(
        serde_json::from_str(include_str!(
            "../src/cpg/testdata/pointer-frames-go.cpg.json"
        ))
        .unwrap(),
    );
    for (name, n) in [
        ("captured", 48),
        ("expression", 29),
        ("copy", 92),
        ("aliases", 772),
        ("independent", 557),
        ("post", 12),
        ("none", 7),
    ] {
        assert_eq!(
            values[name],
            Some(ExactValue::Integer(n.to_string())),
            "{name}"
        );
    }
    // Go does not require the unrelated read to follow the call in this expression.
    assert_eq!(values["uncertain"], None);
    assert_eq!(values["forever"], None);
}

fn numeric_records() -> Value {
    serde_json::from_str(include_str!(
        "../src/cpg/testdata/go-numeric-records.cpg.json"
    ))
    .unwrap()
}

#[test]
fn ordered_extrema_reflection_and_operand_evaluation_match_native_go() {
    let values = result(numeric_records());
    for (name, n) in [
        ("tags", 2),
        ("promoted", 35),
        ("quotient", 62),
        ("skip", 3),
        ("evaluate", 30),
    ] {
        assert_eq!(
            values[name],
            Some(ExactValue::Integer(n.to_string())),
            "{name}"
        );
    }
    for name in ["first", "sign", "nan"] {
        assert_eq!(values[name], Some(ExactValue::Boolean(true)), "{name}");
    }
}

#[test]
fn only_certified_tag_and_constant_site_facts_produce_their_values() {
    let mut doc = numeric_records();
    let tags = doc["unit"]["extensions"]["go:field-tags"]
        .as_object_mut()
        .unwrap();
    let tag = tags
        .values_mut()
        .find(|v| v["0"] == "6b3a22616222")
        .unwrap();
    tag["0"] = json!("6b3a2261626322");
    function(&mut doc, "skip")["values"] = json!([]);
    let values = result(doc);
    assert_eq!(values["tags"], Some(ExactValue::Integer("3".into())));
    assert_eq!(values["skip"], None);
    assert_eq!(values["evaluate"], Some(ExactValue::Integer("30".into())));
}

#[test]
fn closure_activations_and_sequenced_mutations_preserve_shared_storage() {
    let values = result(closures());
    for (name, n) in [
        ("copies", 34),
        ("separate", 38),
        ("late", 7),
        ("named", 43),
        ("fresh", 39),
        ("resetSlice", 200),
        ("resetMap", 0),
        ("sequencedSlice", 19),
    ] {
        assert_eq!(
            values[name],
            Some(ExactValue::Integer(n.to_string())),
            "{name}"
        );
    }
    assert_eq!(values["unordered"], None);
    assert_eq!(values["unorderedSlice"], None);
    // A saved pointer method can carry a different range variable from each iteration.
    assert_eq!(values["escapedIterations"], None);
}

fn method_instances() -> Value {
    serde_json::from_str(include_str!(
        "../src/cpg/testdata/method-instances-go.cpg.json"
    ))
    .unwrap()
}

#[test]
fn receiver_and_method_widths_are_independent_and_zero_size_keys_stay_unknown() {
    let values = result(method_instances());
    for (name, n) in [("wideReceiver", 256), ("wideMethod", 512), ("keyValue", 7)] {
        assert_eq!(
            values[name],
            Some(ExactValue::Integer(n.to_string())),
            "{name}"
        );
    }
    assert_eq!(values["zeroKey"], None);
}

fn instance_type<'a>(doc: &'a mut Value, spelling: &str) -> &'a mut Value {
    doc["unit"]["types"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|ty| ty["spelling"] == spelling)
        .unwrap()
}

fn assert_method_rejected(doc: Value) {
    let values = result(doc);
    assert_eq!(values["wideMethod"], None);
    assert_eq!(
        values["wideReceiver"],
        Some(ExactValue::Integer("256".into()))
    );
}

#[test]
fn method_instance_requires_matching_receiver_identity_arity_and_transferable_fields() {
    let mut doc = method_instances();
    let cell = instance_type(&mut doc, "example.org/probe.Cell").clone();
    let receiver = "example.org/probe.Box[uint8]";
    instance_type(&mut doc, receiver)["definition"] = cell["definition"].clone();
    assert_method_rejected(doc);

    let mut doc = method_instances();
    instance_type(&mut doc, receiver)["arguments"] = json!([]);
    assert_method_rejected(doc);

    // An omitted nested record gets its zero value. It cannot cross this scalar frame.
    let mut doc = method_instances();
    instance_type(&mut doc, receiver)["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"Nested", "type":cell["id"]}));
    assert_method_rejected(doc);
}

#[test]
fn method_instance_checks_selection_and_substituted_call_signature() {
    let narrow = instance_type(&mut method_instances(), "uint8")["id"].clone();
    for (path, replacement) in [
        ("/instance_arguments/0", narrow.clone()),
        ("/signature/parameters", json!([])),
        ("/signature/parameters/0", narrow.clone()),
        ("/signature/result", narrow),
    ] {
        let mut doc = method_instances();
        *first_call(&mut doc, "wideMethod")
            .pointer_mut(path)
            .unwrap() = replacement;
        assert_method_rejected(doc);
    }

    // Agreement of the selector and call is insufficient if both omit T.
    let mut doc = method_instances();
    for reference in function(&mut doc, "wideMethod")["refs"]
        .as_array_mut()
        .unwrap()
    {
        assert!(reference["instance_arguments"].is_array());
        reference["instance_arguments"] = json!([]);
    }
    assert_method_rejected(doc);
}

fn assert_both_instances_rejected(doc: Value) {
    let values = result(doc);
    assert_eq!(values["wideMethod"], None);
    assert_eq!(values["wideReceiver"], None);
    assert_eq!(values["keyValue"], Some(ExactValue::Integer("7".into())));
}

#[test]
fn method_instance_requires_a_numbered_generic_declaration() {
    let mut doc = method_instances();
    function(&mut doc, "(Box).Calc")["signature"]["generics"][0]["position"] = json!(1);
    assert_both_instances_rejected(doc);

    let mut doc = method_instances();
    function(&mut doc, "(Box).Calc")["signature"]["generics"] = json!([]);
    assert_both_instances_rejected(doc);
}

#[test]
fn method_instance_cannot_reuse_the_receiver_parameter_or_an_unrelated_type_parameter() {
    let mut doc = method_instances();
    let signature = &function(&mut doc, "(Box).Calc")["signature"];
    let span = &signature["generics"][0]["span"];
    let key = format!("{}:{}", span["file"].as_str().unwrap(), span["start"]);
    let declared = signature["parameters"][0]["type"].clone();
    let receiver = instance_type(&mut doc, "example.org/probe.Box[R]")["arguments"][0].clone();
    let unrelated = doc["unit"]["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ty| ty["spelling"] == "T" && ty["id"] != declared)
        .unwrap()["id"]
        .clone();
    for parameter in [receiver, unrelated] {
        let mut changed = doc.clone();
        let binding = &mut changed["unit"]["extensions"]["go:lexical-bindings"][&key];
        assert_eq!(binding["type"], declared);
        binding["type"] = parameter;
        assert_both_instances_rejected(changed);
    }
}

fn frames() -> Value {
    serde_json::from_str(include_str!("../src/cpg/testdata/frames-go.cpg.json")).unwrap()
}

fn closures() -> Value {
    serde_json::from_str(include_str!(
        "../src/cpg/testdata/closure-frames-go.cpg.json"
    ))
    .unwrap()
}

fn function<'a>(doc: &'a mut Value, name: &str) -> &'a mut Value {
    doc["unit"]["functions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|f| f["name"] == name)
        .unwrap()
}

fn first_call<'a>(doc: &'a mut Value, name: &str) -> &'a mut Value {
    function(doc, name)["refs"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r.get("dispatch").is_some())
        .unwrap()
}

fn closure<'a>(doc: &'a mut Value, name: &str) -> &'a mut Value {
    function(doc, name)["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|n| n["kind"] == "closure")
        .unwrap()
}

#[test]
fn generic_calls_require_the_instantiated_argument_and_result_types() {
    for (path, replacement) in [
        ("/instance_arguments", json!([])),
        ("/signature/parameters/0", Value::Null),
        ("/signature/result", Value::Null),
    ] {
        let mut doc = frames();
        *first_call(&mut doc, "narrow").pointer_mut(path).unwrap() = replacement;
        let values = result(doc);
        assert_eq!(values["narrow"], None, "{path}");
        assert_eq!(values["wide"], Some(ExactValue::Integer("329".into())));
    }
}

#[test]
fn ambiguous_parameter_positions_cannot_bind_arguments() {
    for (callee, index, position, caller) in [
        ("combineVar", 1, 0, "multiVar"),
        ("combine", 1, 0, "multi"),
        ("pack", 0, 1, "packet"),
        ("pair", 0, 1, "multi"),
    ] {
        let mut doc = frames();
        function(&mut doc, callee)["signature"]["parameters"][index]["position"] = json!(position);
        let values = result(doc);
        assert_eq!(values[caller], None, "{callee}");
        assert_eq!(values["narrow"], Some(ExactValue::Integer("73".into())));
    }
}

#[test]
fn multi_value_calls_require_matching_arity_and_a_slice_for_the_variadic_tail() {
    let mut doc = frames();
    function(&mut doc, "combine")["signature"]["parameters"]
        .as_array_mut()
        .unwrap()
        .pop();
    let values = result(doc);
    assert_eq!(values["multi"], None);
    assert_eq!(values["multiVar"], Some(ExactValue::Integer("68".into())));

    let mut doc = frames();
    let int = function(&mut doc, "combine")["signature"]["result"].clone();
    function(&mut doc, "combineVar")["signature"]["parameters"][1]["type"] = int.clone();
    let values = result(doc);
    assert_eq!(values["multiVar"], None);
    assert_eq!(values["multi"], Some(ExactValue::Integer("68".into())));

    let mut doc = frames();
    function(&mut doc, "pair")["signature"]["result"] = int;
    let values = result(doc);
    assert_eq!(values["multi"], None);
    assert_eq!(values["multiVar"], None);
}

#[test]
fn missing_or_unrelated_spread_operands_do_not_bind_variadic_storage() {
    for bad in [json!([]), json!(["unrelated-node"])] {
        let mut doc = frames();
        let key = first_call(&mut doc, "shared")["node"]
            .as_str()
            .unwrap()
            .to_owned();
        doc["unit"]["extensions"]["go:spread-arguments"][key] = bad;
        let values = result(doc);
        assert_eq!(values["shared"], None);
        assert_eq!(values["packet"], Some(ExactValue::Integer("67".into())));
    }
}

#[test]
fn malformed_capture_facts_invalidate_only_the_affected_closures() {
    let mut doc = closures();
    closure(&mut doc, "counter")["captures"][0]["mode"] = json!("shared");
    let late = closure(&mut doc, "late");
    late["captures"][0]["type"] = late["type"].clone();
    let values = result(doc);
    for name in ["copies", "separate", "late"] {
        assert_eq!(values[name], None, "{name}");
    }
    assert_eq!(values["named"], Some(ExactValue::Integer("43".into())));
}

#[test]
fn named_results_require_a_matching_closure_signature_and_result_slots() {
    let mut doc = closures();
    let slots = function(&mut doc, "named")["extensions"]["go:named-results"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .next()
        .unwrap();
    *slots = json!([]);
    assert_eq!(result(doc)["named"], None);

    let mut doc = closures();
    let wrong_arity = closure(&mut doc, "late")["type"].clone();
    let scalar = function(&mut doc, "named")["signature"]["result"].clone();
    for ty in [wrong_arity, scalar] {
        closure(&mut doc, "named")["type"] = ty;
        let values = result(doc.clone());
        assert_eq!(values["named"], None);
        assert_eq!(values["late"], Some(ExactValue::Integer("7".into())));
    }
}

#[test]
fn method_selection_needs_a_resolved_reference_to_the_receiver() {
    for (field, replacement) in [
        ("dispatch", json!("builtin")),
        ("status", json!("unresolved")),
        ("arguments", json!([])),
    ] {
        let mut doc = methods();
        first_call(&mut doc, "callA")[field] = replacement;
        let values = result(doc);
        assert_eq!(values["callA"], None, "{field}");
        assert_eq!(values["callB"], Some(ExactValue::Integer("12".into())));
    }
}

#[test]
fn ambiguous_targets_and_incompatible_method_sets_prevent_dynamic_dispatch() {
    let mut doc = methods();
    let target = first_call(&mut doc, "callA")["target"]["id"].clone();
    let entry = doc["unit"]["extensions"]["go:method-targets"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .find(|v| v["Get"] == target)
        .unwrap();
    entry["Other"] = target;
    assert_dynamic_calls_unknown(doc);

    for replacement in [json!({}), json!({"Get":"unknown-type"})] {
        let mut doc = methods();
        for methods in doc["unit"]["extensions"]["go:method-sets"]
            .as_object_mut()
            .unwrap()
            .values_mut()
        {
            *methods = replacement.clone();
        }
        assert_dynamic_calls_unknown(doc);
    }

    let mut doc = methods();
    for interface in doc["unit"]["extensions"]["go:interface-sets"]
        .as_object_mut()
        .unwrap()
        .values_mut()
    {
        interface["comparable"] = json!(true);
    }
    assert_dynamic_calls_unknown(doc);
}

fn assert_dynamic_calls_unknown(doc: Value) {
    let values = result(doc);
    assert_eq!(values["callA"], None);
    assert_eq!(values["callB"], None);
    assert_eq!(values["bound"], Some(ExactValue::Integer("13".into())));
}
