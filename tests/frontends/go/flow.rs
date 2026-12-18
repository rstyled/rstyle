//! Production flow queries on a single Go 1.27.2 capture. Rebuild by copying
//! testdata/go-flow.go into module example.org/flow (go 1.27), running
//! rstyle-go cpg --source . --out <capture>, then compressing the unit with zstd.
//! The native main prints inner, older, then 4 1 3 true 7 7 2.
use rstyle_core::cpg::{flow::Derived, layout, records};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::LazyLock;

const SOURCE: &str = include_str!("testdata/go-flow.go");
static CAPTURE: LazyLock<Value> = LazyLock::new(|| {
    let bytes = include_bytes!("testdata/go-flow.cpg.json.zst");
    let raw = zstd::decode_all(&bytes[..]).unwrap();
    let doc: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(doc["unit"]["files"][0]["content"], SOURCE);
    doc
});

type Flows = BTreeMap<String, Derived>;
static FLOWS: LazyLock<Flows> = LazyLock::new(|| derive(CAPTURE.clone()));

fn derive(raw: Value) -> Flows {
    let unit = layout::bundle(vec![raw]).unwrap();
    let demand = records::Demand {
        flow: true,
        ..Default::default()
    };
    records::records(&unit, demand)
        .unwrap()
        .into_iter()
        .map(|record| (record.name, record.flow.unwrap()))
        .collect()
}

fn only<T>(rows: &BTreeMap<String, T>) -> &T {
    assert_eq!(rows.len(), 1);
    rows.values().next().unwrap()
}

fn function<'a>(raw: &'a mut Value, name: &str) -> &'a mut Value {
    raw["unit"]["functions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|row| row["name"] == name)
        .unwrap()
}

fn node<'a>(function: &'a mut Value, key: &str, value: &str) -> &'a mut Value {
    function["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|n| n[key] == value)
        .unwrap()
}

fn range_bytes(raw: &mut Value) -> &mut Value {
    let text = node(function(raw, "ranges"), "literal", r#""é\xffZ""#);
    let id = text["id"].as_str().unwrap().to_owned();
    let bytes = &mut raw["unit"]["extensions"]["go:exact-constants"][id]["bytes"];
    assert_eq!(*bytes, "c3a9ff5a");
    bytes
}

fn single_fact(values: &mut Value) -> &mut Value {
    let entries = values.as_object_mut().unwrap();
    assert_eq!(entries.len(), 1);
    entries.values_mut().next().unwrap()
}

#[test]
fn readiness_uses_prerequisites_then_declaration_order() {
    let schedule = FLOWS["$package.init"].package_readiness.as_ref().unwrap();
    assert_eq!(schedule.earliest_ready, [1, 0, 2, 3]);
    assert_eq!(schedule.prerequisites[3], [0, 1]);
    assert_eq!(schedule.prerequisites[0], [1]);
    assert_eq!(schedule.zero_only, [2]);
}

#[test]
fn inconsistent_package_dependencies_have_no_schedule() {
    for (index, dependencies) in [
        (0, json!([1, 1])),
        (0, json!([0])),
        (0, json!([9])),
        (0, json!([])),
        (2, json!([1])),
    ] {
        let mut raw = CAPTURE.clone();
        let groups = single_fact(&mut raw["unit"]["extensions"]["go:initializer-groups"]);
        groups[index]["requires"] = dependencies;
        assert!(derive(raw)["$package.init"].package_readiness.is_none());
    }
}

#[test]
fn select_distinguishes_enabled_disabled_waiting_and_permanently_blocked() {
    for (function, fallback) in [
        ("ready", "impossible"),
        ("unavailable", "default"),
        ("two", "suspend"),
        ("silence", "permanent_block"),
    ] {
        assert_eq!(only(&FLOWS[function].select_cases).when_none, fallback);
    }
    let waiting = only(&FLOWS["two"].select_cases);
    let receive = only(&waiting.cases);
    assert_eq!(receive.receive_targets.len(), 2);
    assert_ne!(receive.receive_targets[0], receive.receive_targets[1]);
    let blocked = only(&FLOWS["unavailable"].select_cases);
    assert_eq!(blocked.cases.len(), 2);
    assert!(
        blocked
            .cases
            .values()
            .all(|case| case.readiness == "disabled")
    );
}

#[test]
fn contradictory_select_availability_invalidates_the_decision() {
    let mut raw = CAPTURE.clone();
    let availability = &mut function(&mut raw, "ready")["extensions"]["go:channel-availability"];
    *single_fact(availability) = json!("nil_channel");
    assert!(derive(raw)["ready"].select_cases.is_empty());
}

#[test]
fn channel_reads_match_the_corresponding_send_in_order() {
    let events = &FLOWS["buffered"].communications;
    let mut raw = CAPTURE.clone();
    let nodes = function(&mut raw, "buffered")["nodes"].as_array().unwrap();
    let received: Vec<_> = nodes
        .iter()
        .filter_map(|node| events.get(node["id"].as_str()?))
        .filter_map(|event| event.queued_value_source.as_deref())
        .map(|id| {
            nodes.iter().find(|node| node["id"] == id).unwrap()["literal"]
                .as_str()
                .unwrap()
        })
        .collect();
    assert_eq!(received, ["7", "11"]);
    assert_eq!(
        only(&FLOWS["blocked"].communications).completion,
        "permanent_block"
    );
    assert_eq!(
        only(&FLOWS["drained"].communications).completion,
        "immediate_closed_receive"
    );
    let observations = &FLOWS["observed"].channel_observations;
    let snapshots: BTreeMap<_, _> = observations
        .values()
        .map(|obs| (obs.operation.as_str(), obs.snapshot.as_str()))
        .collect();
    assert_eq!(snapshots["go:len"], "current_buffered_count");
    assert_eq!(snapshots["go:cap"], "fixed_capacity");
}

#[test]
fn channel_observations_require_resolved_standard_builtins() {
    let observed = &FLOWS["observed"].channel_observations;
    assert_eq!(observed.len(), 2);
    let (site, _) = observed
        .iter()
        .find(|(_, row)| row.operation == "go:len")
        .unwrap();
    for missing in ["resolution", "standard"] {
        let mut raw = CAPTURE.clone();
        let reference = function(&mut raw, "observed")["refs"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|r| r["node"] == site.as_str())
            .unwrap();
        assert_eq!(reference["dispatch"], "builtin");
        assert_eq!(reference["status"], "resolved");
        if missing == "resolution" {
            reference["status"] = json!("unresolved");
        } else {
            let id = reference["target"]["id"].clone();
            let def = raw["unit"]["definitions"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|d| d["id"] == id)
                .unwrap();
            assert_eq!(def["standard"], true);
            assert_eq!(def["operation"], "go:len");
            def["standard"] = json!(false);
        }
        let flows = derive(raw);
        let after = &flows["observed"].channel_observations;
        assert!(!after.contains_key(site), "{missing}");
        assert_eq!(only(after).operation, "go:cap");
    }
}

#[test]
fn malformed_channel_types_cannot_prove_delivery_observations_or_defaults() {
    let channel = &FLOWS["zeroChannel"].result_slots[0];
    assert_eq!(channel.initial.as_deref(), Some("nil"));
    assert_eq!(FLOWS["buffered"].communications.len(), 4);
    assert_eq!(FLOWS["observed"].channel_observations.len(), 2);
    for missing in ["element", "direction", "row"] {
        let mut raw = CAPTURE.clone();
        let row = &mut raw["unit"]["extensions"]["go:channel-types"][&channel.ty];
        assert_eq!(row["direction"], "both");
        match missing {
            "element" => row["element"] = json!("unknown-type"),
            "direction" => row["direction"] = json!("unknown-direction"),
            _ => *row = Value::Null,
        }
        let flows = derive(raw);
        assert!(flows["buffered"].communications.is_empty(), "{missing}");
        assert!(
            flows["observed"].channel_observations.is_empty(),
            "{missing}"
        );
        assert!(
            flows["zeroChannel"].result_slots[0].initial.is_none(),
            "{missing}"
        );
        assert_eq!(
            flows["delayed"].result_slots[0].initial.as_deref(),
            Some("0")
        );
        assert!(
            flows["ranges"]
                .range_items
                .values()
                .any(|r| r.order == "receive")
        );
    }
}

#[test]
fn an_unknown_channel_operand_type_only_removes_the_affected_sites() {
    let mut raw = CAPTURE.clone();
    let events = &FLOWS["buffered"].communications;
    let observations = &FLOWS["observed"].channel_observations;
    let (site, event) = events.first_key_value().unwrap();
    let (read, observation) = observations.first_key_value().unwrap();
    for (name, id) in [
        ("buffered", &event.channel),
        ("observed", &observation.channel),
    ] {
        node(function(&mut raw, name), "id", id)["type"] = json!("unresolved-type");
    }
    let flows = derive(raw);
    let remaining = &flows["buffered"].communications;
    assert!(!remaining.contains_key(site));
    assert_eq!(remaining.len(), events.len() - 1);
    let known = &flows["observed"].channel_observations;
    assert!(!known.contains_key(read));
    assert_eq!(known.len(), observations.len() - 1);
}

#[test]
fn channel_metadata_cannot_override_an_integer_result_default() {
    let mut raw = CAPTURE.clone();
    let integer = &FLOWS["delayed"].result_slots[0];
    let channel = &FLOWS["zeroChannel"].result_slots[0];
    assert_eq!(integer.initial.as_deref(), Some("0"));
    let types = raw["unit"]["extensions"]["go:channel-types"]
        .as_object_mut()
        .unwrap();
    let row = types[&channel.ty].clone();
    assert_eq!(row["element"], integer.ty);
    assert!(types.insert(integer.ty.clone(), row).is_none());
    let flows = derive(raw);
    assert_eq!(
        flows["delayed"].result_slots[0].initial.as_deref(),
        Some("0")
    );
    assert_eq!(
        flows["zeroChannel"].result_slots[0].initial.as_deref(),
        Some("nil")
    );
}

#[test]
fn a_full_private_buffer_stops_the_fifo_simulation() {
    let mut raw = CAPTURE.clone();
    let operands = &mut function(&mut raw, "buffered")["extensions"]["go:channel-operands"];
    for operand in operands.as_object_mut().unwrap().values_mut() {
        operand["capacity"] = json!(1);
    }
    let flows = derive(raw);
    let events = &flows["buffered"].communications;
    assert_eq!(events.len(), 4);
    assert!(
        events
            .values()
            .all(|event| event.queued_value_source.is_none())
    );
}

#[test]
fn recovery_runs_inside_the_deferred_frame_and_stops_propagation() {
    let inner = only(&FLOWS["inner"].panic_paths);
    let caller = only(&FLOWS["ordered"].panic_paths);
    assert_eq!(caller.origin_node, inner.origin_node);
    assert_eq!(
        caller.callee_cleanups,
        inner.cleanups.iter().cloned().collect::<Vec<_>>()
    );
    assert_eq!(caller.cleanups.len(), 2);
    assert_eq!(caller.direct_handlers.len(), 1);
    assert_eq!(only(&caller.exits), "normal");
    assert!(!caller.unhandled_program_exit);
    let nil = only(&FLOWS["nilPanic"].panic_paths);
    assert_eq!(nil.payload, "panic_nil_error");
    assert_eq!(nil.direct_handlers.len(), 1);
    assert_eq!(only(&FLOWS["main"].inactive_handlers).len(), 1);
}

#[test]
fn goroutine_and_main_report_escaping_panics() {
    let main = &FLOWS["main"];
    let guarded = &FLOWS["startGuarded"];
    assert_eq!(only(&guarded.scheduled_calls).mode, "goroutine");
    assert!(guarded.async_panics.is_empty());
    assert_eq!(
        only(&FLOWS["guardedPanic"].panic_paths)
            .direct_handlers
            .len(),
        1
    );
    let worker = only(&main.async_panics);
    let direct = only(&main.panic_paths);
    assert!(worker.unhandled_program_exit && worker.report_payload);
    assert!(direct.unhandled_program_exit && direct.report_payload);
    assert_eq!(
        worker.origin_function,
        only(&FLOWS["inner"].panic_paths).origin_function
    );
    assert_eq!(
        only(&main.program_return_exits),
        "exit_without_waiting_for_goroutines"
    );
    assert_eq!(
        only(&FLOWS["inner"].output).terminator.as_deref(),
        Some("\n")
    );
}

#[test]
fn an_unresolved_or_non_definition_worker_cannot_supply_a_target_or_panic() {
    let registration = only(&FLOWS["main"].scheduled_calls);
    assert!(registration.target.is_some());
    assert_eq!(FLOWS["main"].async_panics.len(), 1);
    for missing in ["resolution", "definition"] {
        let mut raw = CAPTURE.clone();
        let reference = function(&mut raw, "main")["refs"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|r| r["node"] == registration.call)
            .unwrap();
        assert_eq!(reference["dispatch"], "static");
        assert_eq!(reference["status"], "resolved");
        assert_eq!(reference["target"]["kind"], "definition");
        // Keep the valid local ID so resolution by ID alone would still find the worker.
        if missing == "resolution" {
            reference["status"] = json!("unresolved");
        } else {
            reference["target"]["kind"] = json!("symbol");
        }
        let flows = derive(raw);
        let main = &flows["main"];
        let call = only(&main.scheduled_calls);
        assert_eq!(call.call, registration.call);
        assert!(call.target.is_none(), "{missing}");
        assert!(main.async_panics.is_empty(), "{missing}");
        assert!(only(&main.panic_paths).unhandled_program_exit);
        assert!(only(&flows["delayed"].scheduled_calls).target.is_some());
    }
}

#[test]
fn named_return_locals_survive_into_deferred_closures() {
    let f = &FLOWS["delayed"];
    let call = only(&f.scheduled_calls);
    assert_eq!(call.mode, "defer");
    assert_eq!(call.saved_operands.len(), 2);
    let named = f.result_slots[0].symbol.as_ref().unwrap();
    assert_eq!(
        call.target.as_ref().unwrap().shared_bindings,
        [named.as_str()]
    );
    let initial: Vec<_> = FLOWS["zeros"]
        .result_slots
        .iter()
        .map(|slot| slot.initial.as_deref().unwrap())
        .collect();
    assert_eq!(initial, ["0", "", "nil"]);
    assert!(FLOWS["zeroArray"].result_slots[0].initial.is_none());
    let forward = &FLOWS["forward"];
    let returning = only(&forward.call_returns);
    assert_eq!(returning.local.as_ref().unwrap().normal_exits.len(), 1);
    assert_eq!(
        returning.continuations,
        forward.return_sources.keys().cloned().collect::<Vec<_>>()
    );
    let components = serde_json::to_value(only(&forward.return_sources)).unwrap();
    assert_eq!(components[0]["component"], 0);
    assert_eq!(components[1]["component"], 1);
    assert_eq!(components[0]["node"], components[1]["node"]);
}

#[test]
fn generic_and_aggregate_equality_respect_identity_and_early_exit() {
    for (name, result) in [
        ("genericFault", "runtime_panic"),
        ("genericSafe", "comparison_completes"),
        ("mapEq", "runtime_panic"),
        ("boxed", "comparison_completes"),
        ("distinct", "comparison_completes"),
    ] {
        assert_eq!(only(&FLOWS[name].generic_comparisons).outcome, result);
    }
    for name in ["known", "arrayEq", "byValue", "fixed"] {
        assert!(FLOWS[name].generic_comparisons.is_empty(), "{name}");
    }
    for (name, result, count) in [
        ("different", "false", 1),
        ("same", "runtime_panic", 2),
        ("record", "true", 1),
    ] {
        let comparison = only(&FLOWS[name].aggregate_comparisons);
        assert_eq!(comparison.outcome, result);
        assert_eq!(comparison.evaluated.len(), count);
    }
    let record = only(&FLOWS["record"].aggregate_comparisons);
    assert_eq!(record.evaluated[0].field.as_deref(), Some("X"));
}

#[test]
fn a_member_with_the_wrong_source_span_cannot_short_circuit() {
    let mut raw = CAPTURE.clone();
    let metadata = &mut function(&mut raw, "different")["extensions"]["go:aggregate-comparisons"];
    let members = single_fact(metadata);
    members[0]["left"] = members[0]["right"].clone();
    assert!(derive(raw)["different"].aggregate_comparisons.is_empty());
}

#[test]
fn concrete_type_switch_arms_are_specialized_at_the_call() {
    let arms: BTreeMap<_, _> = FLOWS["main"]
        .type_switches
        .iter()
        .map(|entry| (entry.dynamic_type.as_str(), entry.arm.as_str()))
        .collect();
    assert_eq!(arms["[]int"], arms["[]uint8"]);
    assert_eq!(arms["[2]int32"], arms["*int"]);
    assert_ne!(arms["int"], arms["[]int"]);
    assert_ne!(arms["nil"], arms["*int"]);
    // An interface case before string requires a separate implementation query.
    assert!(!arms.contains_key("string"));
    // With no binding, a concrete case after T is known only when T can be resolved.
    let mut specialized = BTreeMap::<&str, Vec<&str>>::new();
    for site in &FLOWS["choices"].type_switches {
        specialized
            .entry(&site.call)
            .or_default()
            .push(&site.dynamic_type);
    }
    let mut matches: Vec<_> = specialized.into_values().collect();
    matches.sort();
    assert_eq!(
        matches,
        [vec!["bool"], vec!["bool"], vec!["bool", "int", "string"]]
    );
}

#[test]
fn yield_after_false_panics_only_when_the_iterator_calls_again() {
    for (name, continues) in [("full", true), ("stop", false)] {
        let callback = only(&FLOWS[name].range_callbacks);
        assert_eq!(*only(&callback.feedback), continues);
        let first = &callback.yields[callback.initial.yields.first().unwrap()];
        assert_eq!(first.on_true.yields.len(), 1);
        assert!(first.on_false.yields.is_empty());
        if continues {
            assert_eq!(first.on_false.exits.len(), 1);
            assert!(first.on_false.reentry_panics.is_empty());
        } else {
            assert_eq!(first.on_false.reentry_panics, first.on_true.yields);
        }
    }
}

#[test]
fn for_declaration_renews_storage_but_assignment_reuses_it() {
    assert!(FLOWS["ranged"].iteration_storage[0].distinct_across_iterations);
    assert!(!FLOWS["reused"].iteration_storage[0].distinct_across_iterations);
    let counted = &FLOWS["counted"];
    let phase = &counted.iteration_phases[0];
    assert_eq!(phase.symbol, counted.iteration_storage[0].symbol);
    assert_eq!(phase.last_direct_writes.len(), 1);
    assert!(phase.copy_before_post.is_some());
    let conditional = &FLOWS["conditional"].iteration_phases[0];
    assert_eq!(conditional.last_direct_writes.len(), 2);
    assert!(
        conditional
            .last_direct_writes
            .contains(&conditional.first_declaration)
    );
}

#[test]
fn range_preserves_byte_offsets_unknown_items_and_optional_map_visits() {
    let ranges = &FLOWS["ranges"].range_items;
    let text = ranges.values().find(|r| r.order == "byte_offset").unwrap();
    assert_eq!(
        json!(text.items),
        json!([["0", "233"], ["2", "65533"], ["3", "90"]])
    );
    let channel = ranges.values().find(|r| r.order == "receive").unwrap();
    assert_eq!(channel.components, ["int16"]);
    assert!(channel.items.is_none());
    assert_eq!(
        ranges
            .values()
            .filter(|r| r.items.as_ref().is_some_and(Vec::is_empty))
            .count(),
        2
    );
    let updates = &only(&FLOWS["updates"].range_items).map_updates;
    assert_eq!(updates.len(), 2, "ignore writes to the other map");
    let visits: BTreeMap<_, _> = updates
        .values()
        .map(|u| (u.condition.as_str(), u.later_visit.as_slice()))
        .collect();
    assert_eq!(visits["new_entry"], ["skip", "visit"]);
    assert_eq!(visits["unvisited_entry_while_deleted"], ["skip"]);
}

#[test]
fn logical_guard_orders_a_read_but_argument_order_and_map_stores_are_partial() {
    let guard = only(&FLOWS["guarded"].evaluation_orders);
    assert!(guard.unsequenced.is_empty());
    assert!(
        guard
            .must_precede
            .iter()
            .any(|[a, b]| guard.events[a] == "read" && guard.events[b] == "call")
    );
    for (name, left, right) in [
        ("variable", "read", "call"),
        ("stores", "map_store", "map_store"),
    ] {
        let order = only(&FLOWS[name].evaluation_orders);
        assert!(
            order
                .unsequenced
                .iter()
                .any(|[a, b]| order.events[a] == left && order.events[b] == right)
        );
    }
}

#[test]
fn a_channel_shared_with_another_call_has_no_private_queue() {
    assert_eq!(
        only(&FLOWS["shared"].communications).completion,
        "buffer_space_or_waiting_receiver_or_closed"
    );
    assert_eq!(
        only(&FLOWS["sendClosed"].communications).completion,
        "immediate_panic"
    );
    let events = &FLOWS["rendezvous"].communications;
    let waits: BTreeMap<_, _> = events
        .values()
        .map(|e| (e.operation.as_str(), e.completion.as_str()))
        .collect();
    assert_eq!(waits["send"], "waiting_receiver_or_closed");
    assert_eq!(waits["receive"], "waiting_sender_or_closed");
    assert_eq!(
        FLOWS["zeroChannel"].result_slots[0].initial.as_deref(),
        Some("nil")
    );
    let one = only(&FLOWS["one"].select_cases);
    assert_eq!(only(&one.cases).receive_targets.len(), 1);
}

#[test]
fn callbacks_preserve_multiple_bindings_and_unbound_yields() {
    let looped = only(&FLOWS["stride"].range_callbacks);
    let step = only(&looped.yields);
    assert_eq!(looped.initial.yields, step.on_true.yields);
    assert_eq!(step.on_true.yields.len(), 1);
    assert_eq!(step.on_false.exits.len(), 1);
    assert!(step.on_false.reentry_panics.is_empty());
    assert!(*only(&looped.feedback));

    let f = &FLOWS["collect"];
    let mut arities: Vec<_> = f
        .range_callbacks
        .values()
        .map(|c| c.bindings.len())
        .collect();
    arities.sort_unstable();
    assert_eq!(arities, [0, 2]);
    let write = only(&f.output);
    assert_eq!(write.arguments.len(), 2);
    assert!(write.separator.is_none() && write.terminator.is_none());
}

#[test]
fn a_nil_slice_and_a_partially_initialized_array_are_distinct() {
    let partial = &FLOWS["partial"].range_items;
    assert_eq!(partial.len(), 3);
    assert!(partial.values().all(|r| r.items.is_none()));

    let ranges = &FLOWS["sparse"].range_items;
    let indexed = ranges
        .values()
        .find(|r| r.load_element == Some(true))
        .unwrap();
    let nil = ranges
        .values()
        .find(|r| r.load_element == Some(false))
        .unwrap();
    assert!(indexed.items.is_none());
    assert_eq!(nil.items, Some(Vec::new()));
    let text = ranges.values().find(|r| r.order == "byte_offset").unwrap();
    assert_eq!(json!(text.items), json!([["0", "8364"], ["3", "127808"]]));
}

#[test]
fn a_nil_spelling_alone_does_not_prove_an_empty_range() {
    let (id, row) = FLOWS["sparse"]
        .range_items
        .iter()
        .find(|(_, r)| r.load_element == Some(false))
        .unwrap();
    assert_eq!(row.items, Some(Vec::new()));

    let mut raw = CAPTURE.clone();
    let null = raw["unit"]["definitions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|d| d["operation"] == "go:nil")
        .unwrap();
    assert_eq!(null["name"], "nil");
    null.as_object_mut().unwrap().remove("operation").unwrap();
    assert!(derive(raw)["sparse"].range_items[id].items.is_none());
}

#[test]
fn call_and_field_read_have_no_order_beyond_local_prerequisites() {
    let read = only(&FLOWS["read"].evaluation_orders);
    assert!(
        read.unsequenced
            .iter()
            .any(|[a, b]| read.events[a] == "field" && read.events[b] == "call")
    );
    assert!(
        read.must_precede
            .iter()
            .any(|[a, b]| read.events[a] == "indirection" && read.events[b] == "field")
    );
}

#[test]
fn a_callback_that_can_be_reassigned_is_not_traced_as_a_yield() {
    let mut raw = CAPTURE.clone();
    let parameter = &mut function(&mut raw, "seq")["symbols"][0];
    assert_eq!(parameter["name"], "yield");
    parameter["mutable"] = json!(true);
    let flows = derive(raw);
    assert!(flows["full"].range_callbacks.is_empty());
    assert_eq!(flows["collect"].range_callbacks.len(), 1);
}

#[test]
fn a_non_exceptional_transfer_cannot_propagate_the_recorded_panic() {
    let mut raw = CAPTURE.clone();
    let edges = function(&mut raw, "inner")["cfg"]["edges"]
        .as_array_mut()
        .unwrap();
    let edge = edges.iter_mut().find(|e| e["kind"] == "exception").unwrap();
    edge["kind"] = json!("normal");
    let flows = derive(raw);
    assert!(flows["inner"].panic_paths.is_empty());
    assert!(flows["ordered"].panic_paths.is_empty());
    assert!(flows["main"].async_panics.is_empty());
    assert_eq!(flows["main"].panic_paths.len(), 1);
}

#[test]
fn fabricated_block_reasons_and_unstable_map_bindings_cannot_create_flow_facts() {
    let mut raw = CAPTURE.clone();
    let blocks = &mut function(&mut raw, "blocked")["extensions"]["go:permanent-blocks"];
    *single_fact(blocks) = json!("ordinary_wait");
    let ranges = &mut function(&mut raw, "updates")["extensions"]["go:stable-map-ranges"];
    *single_fact(ranges) = json!("another-map");
    let flows = derive(raw);
    assert!(flows["blocked"].permanent_blocks.is_empty());
    assert!(only(&flows["updates"].range_items).map_updates.is_empty());
}

#[test]
fn an_iteration_variable_requires_a_dominating_initial_definition() {
    let mut raw = CAPTURE.clone();
    let bindings =
        single_fact(&mut function(&mut raw, "counted")["extensions"]["go:iteration-bindings"]);
    let post = bindings["post_entry"].clone();
    *single_fact(&mut bindings["initial"]) = post;
    assert!(derive(raw)["counted"].iteration_phases.is_empty());
}

#[test]
fn untracked_operations_do_not_interfere_with_a_private_buffer() {
    let events = &FLOWS["mixed"].communications;
    let sent: Vec<_> = events
        .values()
        .filter(|e| e.completion == "immediate_buffered_send")
        .filter_map(|e| e.sent_value.as_ref())
        .collect();
    let delivered: Vec<_> = events
        .values()
        .filter_map(|e| e.queued_value_source.as_ref())
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent, delivered);

    let empty = &FLOWS["emptyQueue"].communications;
    assert_eq!(empty.len(), 2);
    assert!(
        empty
            .values()
            .all(|e| !e.completion.starts_with("immediate"))
    );
}

#[test]
fn a_missing_or_invalid_member_cannot_prove_comparison() {
    let mut raw = CAPTURE.clone();
    for name in ["different", "record", "same"] {
        let members =
            single_fact(&mut function(&mut raw, name)["extensions"]["go:aggregate-comparisons"]);
        match name {
            "different" => members[0]["relation"] = json!("unknown"),
            "record" => members[0]["relation"] = json!("invalid"),
            _ => {
                members.as_array_mut().unwrap().pop();
            }
        }
    }
    let flows = derive(raw);
    let uncertain = only(&flows["different"].aggregate_comparisons);
    assert_eq!(uncertain.outcome, "unknown");
    assert_eq!(uncertain.evaluated.len(), 1);
    assert!(flows["record"].aggregate_comparisons.is_empty());
    assert!(flows["same"].aggregate_comparisons.is_empty());
}

#[test]
fn malformed_bytes_and_duplicate_map_keys_keep_component_types_only() {
    let mut raw = CAPTURE.clone();
    *range_bytes(&mut raw) = json!("abc");
    let last = node(function(&mut raw, "ranges"), "literal", r#""b""#);
    last["value"]["value"] = json!("a");
    let flows = derive(raw);
    for ty in [["int", "rune"], ["string", "int"]] {
        let locate = |rows: &Flows| {
            rows["ranges"]
                .range_items
                .values()
                .find(|r| r.components == ty)
                .unwrap()
                .items
                .clone()
        };
        assert!(locate(&FLOWS).is_some());
        assert!(locate(&flows).is_none());
    }
}

#[test]
fn no_proof_of_recovery_from_a_defer_without_a_recover_site() {
    let mut raw = CAPTURE.clone();
    function(&mut raw, "settle")["extensions"]
        .as_object_mut()
        .unwrap()
        .remove("go:recover-sites")
        .unwrap();
    let flows = derive(raw);
    let caller = only(&flows["ordered"].panic_paths);
    assert_eq!(caller.cleanups.len(), 2);
    assert!(caller.direct_handlers.is_empty());
    assert_eq!(
        only(&flows["nilPanic"].panic_paths).direct_handlers.len(),
        1
    );
}

#[test]
fn a_non_exceptional_exit_cannot_escape_to_a_caller_or_another_goroutine() {
    let mut raw = CAPTURE.clone();
    let exits = function(&mut raw, "inner")["cfg"]["exits"]
        .as_array_mut()
        .unwrap();
    let exit = exits
        .iter_mut()
        .find(|e| e["kind"] == "exceptional")
        .unwrap();
    exit["kind"] = json!("normal");
    let flows = derive(raw);
    assert_eq!(flows["inner"].panic_paths.len(), 1);
    assert!(flows["ordered"].panic_paths.is_empty());
    assert!(flows["main"].async_panics.is_empty());
}

#[test]
fn a_callee_operand_disagreeing_with_the_call_target_has_no_return_edge() {
    let mut raw = CAPTURE.clone();
    let wrong_target = function(&mut raw, "seed")["definition"].clone();
    let callee = &mut function(&mut raw, "forward")["refs"][0];
    assert_eq!(callee["target"]["kind"], "definition");
    callee["target"]["id"] = wrong_target;
    let flows = derive(raw);
    assert!(flows["forward"].call_returns.is_empty());
    assert_eq!(flows["forward"].return_sources.len(), 1);
}

#[test]
fn dominating_non_writes_and_unrecognized_storage_policies_are_not_evidence() {
    let mut raw = CAPTURE.clone();
    let counted = function(&mut raw, "counted");
    let declaration = node(counted, "original_kind", "ValueSpec")["id"].clone();
    let bindings = single_fact(&mut counted["extensions"]["go:iteration-bindings"]);
    *single_fact(&mut bindings["initial"]) = declaration;
    let ranged =
        single_fact(&mut function(&mut raw, "ranged")["extensions"]["go:iteration-bindings"]);
    *single_fact(&mut ranged["bindings"]) = json!("invalid");
    let flows = derive(raw);
    assert!(flows["counted"].iteration_phases.is_empty());
    assert!(flows["ranged"].iteration_storage.is_empty());
}

#[test]
fn damaged_bodies_cannot_supply_flow_summaries_to_their_callers() {
    let mut raw = CAPTURE.clone();
    for name in ["choose", "ready", "collect", "ranges", "forward", "inner"] {
        let nodes = function(&mut raw, name)["nodes"].as_array_mut().unwrap();
        nodes.push(nodes[0].clone());
    }
    let unit = layout::bundle(vec![raw]).unwrap();
    let demand = records::Demand {
        flow: true,
        ..Default::default()
    };
    let flows: Flows = records::records_with_gaps(&unit, demand)
        .unwrap()
        .into_iter()
        .map(|r| (r.name, r.flow.unwrap()))
        .collect();
    assert!(flows["main"].type_switches.is_empty());
    assert!(flows["ready"].select_cases.is_empty());
    assert!(flows["collect"].range_callbacks.is_empty());
    assert!(flows["collect"].output.is_empty());
    assert!(flows["ranges"].range_items.is_empty());
    assert!(flows["forward"].call_returns.is_empty());
    assert!(flows["ordered"].panic_paths.is_empty());
    assert_eq!(flows["main"].panic_paths.len(), 1);
}

#[test]
fn missing_graphs_do_not_manufacture_closure_frames_or_type_switches() {
    let mut raw = CAPTURE.clone();
    function(&mut raw, "delayed")["cfg"]["closures"][0]["edges"] = json!([]);
    function(&mut raw, "choose")["cfg"]["edges"] = json!([]);
    function(&mut raw, "rendezvous")["cfg"]["edges"] = json!([]);
    let flows = derive(raw);
    assert!(flows["main"].type_switches.is_empty());
    assert!(!flows["choose"].reasons.is_empty());
    assert!(flows["delayed"].closures.is_empty());
    assert!(only(&flows["delayed"].scheduled_calls).target.is_none());
    assert!(flows["rendezvous"].closures.is_empty());
    assert!(flows["rendezvous"].communications.is_empty());
}

#[test]
fn absent_or_conflicting_direction_data_cannot_claim_delivery() {
    let mut raw = CAPTURE.clone();
    let extensions = raw["unit"]["extensions"].as_object_mut().unwrap();
    extensions.remove("go:channel-types").unwrap();
    let flows = derive(raw);
    assert!(flows["buffered"].communications.is_empty());
    assert!(flows["observed"].channel_observations.is_empty());

    let mut raw = CAPTURE.clone();
    let types = raw["unit"]["extensions"]["go:channel-types"]
        .as_object_mut()
        .unwrap();
    for ty in types.values_mut() {
        ty["direction"] = json!("send");
    }
    let flows = derive(raw);
    let events = &flows["buffered"].communications;
    assert_eq!(events.len(), 2);
    assert!(events.values().all(|e| e.operation == "send"));
    assert!(
        flows["ranges"]
            .range_items
            .values()
            .all(|r| r.order != "receive")
    );
}

#[test]
fn channel_range_requires_an_explicit_receive_direction() {
    let before = &FLOWS["ranges"].range_items;
    let (id, channel) = before
        .iter()
        .find(|(_, row)| row.order == "receive")
        .unwrap();
    assert_eq!(channel.components, ["int16"]);

    for direction in [Some("both"), Some("unknown"), None] {
        let mut raw = CAPTURE.clone();
        let ty = raw["unit"]["extensions"]["go:channel-types"]
            .as_object_mut()
            .unwrap()
            .values_mut()
            .find(|ty| ty["direction"] == "receive")
            .unwrap();
        if let Some(value) = direction {
            ty["direction"] = json!(value);
        } else {
            ty.as_object_mut().unwrap().remove("direction").unwrap();
        }

        let flows = derive(raw);
        let after = &flows["ranges"].range_items;
        if direction == Some("both") {
            assert_eq!(after[id].order, "receive");
            assert_eq!(after[id].components, channel.components);
        } else {
            assert!(!after.contains_key(id));
            assert_eq!(after.len() + 1, before.len());
        }
    }
}

#[test]
fn a_select_requires_a_complete_and_well_formed_communication() {
    let mut raw = CAPTURE.clone();
    for name in ["two", "silence"] {
        let recv = node(function(&mut raw, name), "operator", "go:receive");
        recv["operator"] = json!("not");
    }
    let headers = function(&mut raw, "one")["nodes"].as_array_mut().unwrap();
    for node in headers
        .iter_mut()
        .filter(|n| n["original_kind"] == "select.header")
    {
        node["original_kind"] = json!("BlockStmt");
    }
    let flows = derive(raw);
    for name in ["two", "one", "silence"] {
        assert!(flows[name].select_cases.is_empty(), "{name}");
    }
    assert_eq!(flows["ready"].select_cases.len(), 1);
}

#[test]
fn iterator_signatures_and_all_uses_of_yield_must_agree() {
    let mut raw = CAPTURE.clone();
    let refs = function(&mut raw, "seq")["refs"].as_array_mut().unwrap();
    let call = refs
        .iter_mut()
        .find(|r| r["dispatch"] == "function_value")
        .unwrap();
    call.as_object_mut().unwrap().remove("dispatch");
    let result = function(&mut raw, "seed")["signature"]["result"].clone();
    function(&mut raw, "pairs")["signature"]["result"] = result;
    function(&mut raw, "broken")["signature"]["parameters"] = json!([]);
    let flows = derive(raw);
    for name in ["full", "stop", "collect"] {
        assert!(flows[name].range_callbacks.is_empty(), "{name}");
    }
}

#[test]
fn aggregate_member_facts_require_equal_supported_types_and_an_equality_operator() {
    let mut raw = CAPTURE.clone();
    let int = function(&mut raw, "seed")["signature"]["result"].clone();
    for (name, n_operands) in [("different", 1), ("same", 2)] {
        let f = function(&mut raw, name);
        let ids = node(f, "operator", "eq")["children"].clone();
        for id in &ids.as_array().unwrap()[..n_operands] {
            node(f, "id", id.as_str().unwrap())["type"] = int.clone();
        }
    }
    node(function(&mut raw, "record"), "operator", "ne")["operator"] = json!("lt");
    let flows = derive(raw);
    for name in ["same", "different", "record"] {
        assert!(flows[name].aggregate_comparisons.is_empty(), "{name}");
    }
}

#[test]
fn mismatching_return_arity_rejects_scalar_tuple_and_call_sources() {
    let mut raw = CAPTURE.clone();
    let three = function(&mut raw, "zeros")["signature"]["result"].clone();
    let names = ["seed", "buffered", "forward"];
    for name in names {
        function(&mut raw, name)["signature"]["result"] = three.clone();
    }
    let flows = derive(raw);
    for name in names {
        assert_eq!(FLOWS[name].return_sources.len(), 1);
        assert_eq!(flows[name].result_slots.len(), 3);
        assert!(flows[name].return_sources.is_empty(), "{name}");
    }
}

#[test]
fn a_builtin_name_without_the_standard_definition_is_not_output() {
    let mut raw = CAPTURE.clone();
    let defs = raw["unit"]["definitions"].as_array_mut().unwrap();
    let println = defs
        .iter_mut()
        .find(|d| d["operation"] == "go:println")
        .unwrap();
    println["standard"] = json!(false);
    let flows = derive(raw);
    assert!(flows["inner"].output.is_empty());
    assert_eq!(flows["collect"].output.len(), 1);
}

#[test]
fn an_ambiguous_unwind_cannot_be_propagated_as_a_single_defer_chain() {
    // A bypass to the same exit skips the defer. A second exit also rules out a forced escape.
    for exit_kind in ["exceptional", "normal"] {
        let mut raw = CAPTURE.clone();
        let cfg = &mut function(&mut raw, "inner")["cfg"];
        let terminal = cfg["exits"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["kind"] == exit_kind)
            .unwrap()["id"]
            .clone();
        let edges = cfg["edges"].as_array_mut().unwrap();
        let mut direct = edges
            .iter()
            .find(|e| e["kind"] == "exception")
            .unwrap()
            .clone();
        direct["id"] = json!("direct");
        direct["target"] = terminal;
        edges.push(direct);
        let flows = derive(raw);
        assert_eq!(only(&flows["inner"].panic_paths).cleanups.len(), 1);
        assert!(flows["ordered"].panic_paths.is_empty());
        assert!(flows["main"].async_panics.is_empty());
    }
}

#[test]
fn a_defer_without_a_resolved_target_cannot_prove_the_cause_of_a_caller_panic() {
    for missing in [true, false] {
        let mut raw = CAPTURE.clone();
        let hidden = only(&FLOWS["inner"].scheduled_calls).call.as_str();
        let refs = function(&mut raw, "inner")["refs"].as_array_mut().unwrap();
        if missing {
            refs.retain(|r| r["node"] != hidden);
        } else {
            let call = refs.iter_mut().find(|r| r["node"] == hidden).unwrap();
            call["dispatch"] = json!("function_value");
        }
        let flows = derive(raw);
        assert_eq!(only(&flows["inner"].panic_paths).cleanups.len(), 1);
        assert!(flows["ordered"].panic_paths.is_empty());
        assert!(flows["main"].async_panics.is_empty());
    }
}

#[test]
fn invalid_range_constants_cannot_invent_a_finite_iteration_count() {
    let mut raw = CAPTURE.clone();
    let f = function(&mut raw, "ranges");
    let ints: Vec<_> = f["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["kind"] == "for")
        .filter(|n| FLOWS["ranges"].range_items[n["id"].as_str().unwrap()].components == ["int"])
        .map(|n| n["children"][1].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ints.len(), 2);
    node(f, "id", &ints[0])["value"]["value"] = json!("1.5");
    node(f, "id", &ints[1])["value"]
        .as_object_mut()
        .unwrap()
        .remove("value");
    let flows = derive(raw);
    for r in flows["ranges"]
        .range_items
        .values()
        .filter(|r| r.components == ["int"])
    {
        assert!(r.items.is_none());
    }
}

#[test]
fn a_truncated_operation_fails_locally_without_invalidating_sibling_sites() {
    let mut raw = CAPTURE.clone();
    for (name, kind) in [
        ("$package.init", "Stmt"),
        ("observed", "CallExpr"),
        ("compare", "BinaryExpr"),
        ("choose", "CaseClause.bound"),
        ("pairs", "CallExpr"),
        ("one", "SelectStmt"),
        ("ranges", "KeyValueExpr"),
    ] {
        let operation = node(function(&mut raw, name), "original_kind", kind);
        operation["children"] = json!([]);
    }
    node(
        function(&mut raw, "classify"),
        "original_kind",
        "CaseClause.type",
    )["kind"] = json!("identifier");
    let flows = derive(raw);
    assert!(flows["$package.init"].package_readiness.is_none());
    assert!(flows["choices"].type_switches.is_empty());
    assert_eq!(
        only(&flows["observed"].channel_observations).operation,
        "go:cap"
    );
    assert!(flows["genericSafe"].generic_comparisons.is_empty());
    assert!(flows["main"].type_switches.is_empty());
    assert_eq!(flows["collect"].range_callbacks.len(), 1);
    assert!(flows["one"].select_cases.is_empty());
    let keyed = flows["ranges"]
        .range_items
        .values()
        .find(|r| r.components == ["string", "int"])
        .unwrap();
    assert!(keyed.items.is_none());
}

#[test]
fn saved_arguments_must_be_evaluated_before_registration() {
    let mut raw = CAPTURE.clone();
    let delayed = function(&mut raw, "delayed");
    let scheduled = only(&FLOWS["delayed"].scheduled_calls);
    let argument = &scheduled.saved_operands[1];
    let edges = delayed["cfg"]["edges"].as_array_mut().unwrap();
    let predecessor = edges.iter().find(|e| e["target"] == *argument).unwrap()["source"].clone();
    edges.retain(|e| e["target"] != *argument);
    let outgoing = edges.iter_mut().find(|e| e["source"] == *argument).unwrap();
    outgoing["source"] = predecessor;
    let flows = derive(raw);
    assert!(flows["delayed"].scheduled_calls.is_empty());
    assert_eq!(flows["delayed"].return_sources.len(), 1);
}

#[test]
fn a_missing_closure_signature_does_not_fabricate_a_return_type() {
    let mut raw = CAPTURE.clone();
    for (name, ty) in [
        ("counted", json!("missing-signature")),
        (
            "variable",
            function(&mut raw, "seed")["signature"]["result"].clone(),
        ),
    ] {
        assert_eq!(only(&FLOWS[name].closures).result_slots.len(), 1);
        node(function(&mut raw, name), "kind", "closure")["type"] = ty;
    }
    let flows = derive(raw);
    for name in ["variable", "counted"] {
        let closure = only(&flows[name].closures);
        assert!(closure.result_slots.is_empty());
        assert!(closure.return_sources.is_empty());
        assert_eq!(flows[name].result_slots.len(), 1);
    }
}

#[test]
fn a_wrong_literal_kind_or_non_string_bytes_are_not_decoded() {
    let mut raw = CAPTURE.clone();
    *range_bytes(&mut raw) = json!(255);
    let sparse = function(&mut raw, "sparse");
    let string = sparse["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|n| n["value"]["kind"] == "string")
        .unwrap();
    string["value"]["kind"] = json!("integer");
    let flows = derive(raw);
    for name in ["sparse", "ranges"] {
        let text = flows[name]
            .range_items
            .values()
            .find(|r| r.order == "byte_offset")
            .unwrap();
        assert_eq!(text.components, ["int", "rune"]);
        assert!(text.items.is_none());
    }
}

#[test]
fn evaluation_budget_keeps_the_last_complete_call_and_no_partial_orders() {
    let flow = &FLOWS["orderLimit"];
    let mut calls: Vec<_> = flow
        .output
        .iter()
        .map(|(id, event)| (event.arguments.len(), id))
        .collect();
    calls.sort();
    assert_eq!(
        calls.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        [47, 48, 49]
    );
    assert_eq!(flow.evaluation_orders.len(), 1);
    let accepted = &flow.evaluation_orders[calls[0].1];
    assert_eq!(accepted.events.len(), 48);
    assert_eq!(accepted.must_precede.len(), 47);
    assert_eq!(accepted.unsequenced.len(), 47 * 46 / 2);
}

#[test]
fn a_reference_to_a_slice_is_not_a_rangeable_array_pointer() {
    let mut raw = CAPTURE.clone();
    let types = raw["unit"]["types"].as_array_mut().unwrap();
    let slice = types.iter().find(|t| t["spelling"] == "[]int").unwrap()["id"].clone();
    let pointer = types
        .iter_mut()
        .find(|t| t["spelling"] == "*[2]int")
        .unwrap();
    pointer["target"] = slice;
    let flows = derive(raw);
    let before = &FLOWS["ranges"].range_items;
    let after = &flows["ranges"].range_items;
    assert_eq!(before.len(), after.len() + 1);
    let indexed: Vec<_> = after
        .values()
        .filter(|r| r.load_element == Some(true))
        .collect();
    assert_eq!(indexed.len(), 1);
    assert_eq!(json!(indexed[0].items), json!([["0", "7"], ["1", "4"]]));
}

#[test]
fn generic_comparisons_require_the_callee_and_both_static_and_dynamic_types() {
    for (name, kind) in [("boxed", "literal"), ("compare", "identifier")] {
        let mut raw = CAPTURE.clone();
        node(function(&mut raw, name), "kind", kind)["type"] = json!("unavailable");
        let flows = derive(raw);
        assert!(flows["boxed"].generic_comparisons.is_empty());
        assert_eq!(
            flows["genericSafe"].generic_comparisons.is_empty(),
            name == "compare"
        );
    }

    // The target remains a valid definition, but its body lives in another unit.
    let mut raw = CAPTURE.clone();
    raw["unit"]["functions"]
        .as_array_mut()
        .unwrap()
        .retain(|f| f["name"] != "compare");
    let flows = derive(raw);
    assert!(flows["genericSafe"].generic_comparisons.is_empty());
    assert!(flows["boxed"].generic_comparisons.is_empty());
}

#[test]
fn legacy_and_unknown_producers_keep_generic_flow_without_assuming_exact_bytes() {
    let original = &FLOWS["ranges"];
    assert!(!original.range_items.is_empty());
    assert!(!original.dominators.is_empty());
    for (field, value) in [
        ("version", "0.2.0"),
        ("version", "future"),
        ("name", "other"),
        ("namespace", "other"),
    ] {
        let mut raw = CAPTURE.clone();
        // An older capture encodes an invalid byte as a three-byte replacement
        // character and does not preserve the original bytes in an extension.
        let n = node(function(&mut raw, "ranges"), "literal", r#""é\xffZ""#);
        n["value"]["value"] = json!("é�Z");
        raw["unit"]["extensions"]
            .as_object_mut()
            .unwrap()
            .remove("go:exact-constants");
        raw["producer"][field] = json!(value);
        let flow = derive(raw);
        assert!(flow["ranges"].range_items.is_empty(), "{field} {value}");
        assert!(flow["main"].scheduled_calls.is_empty());
        assert!(flow["ready"].select_cases.is_empty());
        assert_eq!(flow["ranges"].dominators, original.dominators);
    }
}
