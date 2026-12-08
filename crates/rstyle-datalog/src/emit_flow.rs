//! Emits Layer 4 flow-sensitive reaching-definition, result-use, value-flow, and taint-contract
//! facts from `rstyle_core::cpg::records` and `rstyle_core::cpg::defects::taint` so defect rules
//! run declaratively in Datalog with zero contract drift.

use std::collections::HashMap;

use rstyle_core::cpg::defects::Examined;
use rstyle_core::cpg::defects::ignored_result::ResultUse;
use rstyle_core::cpg::defects::taint::{self, Models, Sink};
use rstyle_core::cpg::defects::value_flow::{End, FlowCall, Start, ValueFlows};
use rstyle_core::cpg::flow::Derived;
use rstyle_core::cpg::model::{Definition, Document, Unit};
use rstyle_core::cpg::records::{Demand, Measured, Record};

use crate::emit::{Arg, EmitLayers, Emitter, LineTable};
use crate::emit_writes::emit_unit_writes;

/// Schema documentation for Layer 4 flow-sensitive, defect, and taint contract base relations.
pub const FLOW_SCHEMA: &[(&str, &str)] = &[
    (
        "flow_def_use",
        "(FnId, WriteNode, ReadNode, Symbol, Approx)",
    ),
    ("flow_ctrl_dep", "(FnId, BranchNode, TargetNode, Kind)"),
    ("flow_loop", "(FnId, HeadNode, MemberNode)"),
    ("flow_write", "(FnId, NodeId, SymId, SymName, Line)"),
    ("flow_unreliable_sym", "(FnId, SymId)"),
    (
        "result_use",
        "(SiteKey, FnId, CalleeId, CalleeName, Line, Dropped)",
    ),
    (
        "flow_call",
        "(FnId, CallIdx, Ns, Identity, Selected, Op, Line)",
    ),
    ("flow_call_key", "(FnId, CallIdx, Key)"),
    (
        "flow_hop",
        "(FnId, FromKind, FromIdx, ToKind, ToCallIdx, ToPos)",
    ),
    (
        "flow_hop_elem",
        "(FnId, FromKind, FromIdx, ToCallIdx, ToPos, ElemIdx)",
    ),
    ("flow_typed_param", "(FnId, Ns, ParamPos, TypeOp, Line)"),
    ("flow_literal", "(FnId, CallIdx, ArgPos, Text)"),
    ("flow_named", "(FnId, CallIdx, Param, Literal)"),
    ("flow_list_lit", "(FnId, CallIdx, ArgPos, ElemIdx, Text)"),
    ("flow_string_arg", "(FnId, CallIdx, ArgPos)"),
    ("taint_source", "(Ns, Key)"),
    ("taint_sanitizer", "(Ns, Key)"),
    ("taint_input_param", "(Ns, TypeKey, WithKey)"),
    ("taint_sink_any", "(Ns, Key, ArgPos, Risk, Cwe)"),
    ("taint_sink_only", "(Ns, Key, ArgPos, SourceKey, Risk, Cwe)"),
    (
        "taint_sink_when",
        "(Ns, Key, ArgPos, Param, Literal, Risk, Cwe)",
    ),
    ("taint_sink_argv", "(Ns, Key, ArgPos, Risk, Cwe)"),
    ("taint_sink_shell", "(Ns, Key, NameAt, FlagAt, CodeAt)"),
];

/// Emits embedded taint contract models directly from `rstyle-core` so Datalog rules stay in sync.
pub(crate) fn emit_taint_contracts(emitter: &mut Emitter) {
    for &ns in taint::NAMESPACES {
        emit_namespace_contracts(emitter, ns, Models::of(ns));
    }
}

fn emit_namespace_contracts(emitter: &mut Emitter, ns: &str, models: &Models) {
    emit_namespace_endpoints(emitter, ns, models);
    for sink in &models.sinks {
        emit_taint_sink(emitter, ns, sink);
    }
}

fn emit_namespace_endpoints(emitter: &mut Emitter, ns: &str, models: &Models) {
    for src in &models.sources {
        emitter.row("taint_source", &[Arg::Str(ns), Arg::Str(src)]);
    }
    for san in &models.sanitizers {
        emitter.row("taint_sanitizer", &[Arg::Str(ns), Arg::Str(san)]);
    }
    for param in &models.parameters {
        emitter.row(
            "taint_input_param",
            &[Arg::Str(ns), Arg::Str(&param.ty), Arg::Str(&param.with)],
        );
    }
}

fn emit_taint_sink(emitter: &mut Emitter, ns: &str, sink: &Sink) {
    for callee in &sink.callees {
        for &arg in &sink.arguments {
            emit_taint_sink_arg(emitter, ns, callee, (arg, sink));
            emit_taint_sink_shell(emitter, ns, callee, (arg, sink));
        }
    }
}

fn emit_taint_sink_arg(emitter: &mut Emitter, ns: &str, callee: &str, (arg, sink): (usize, &Sink)) {
    let pos = arg as i64;
    if !sink.sources.is_empty() {
        for src in &sink.sources {
            emitter.row(
                "taint_sink_only",
                &[
                    Arg::Str(ns),
                    Arg::Str(callee),
                    Arg::Int(pos),
                    Arg::Str(src),
                    Arg::Str(&sink.risk),
                    Arg::Str(&sink.cwe),
                ],
            );
        }
    } else if let Some(when) = &sink.when {
        emitter.row(
            "taint_sink_when",
            &[
                Arg::Str(ns),
                Arg::Str(callee),
                Arg::Int(pos),
                Arg::Str(&when.parameter),
                Arg::Str(&when.literal),
                Arg::Str(&sink.risk),
                Arg::Str(&sink.cwe),
            ],
        );
    } else {
        let rel = if sink.argv {
            "taint_sink_argv"
        } else {
            "taint_sink_any"
        };
        emitter.row(
            rel,
            &[
                Arg::Str(ns),
                Arg::Str(callee),
                Arg::Int(pos),
                Arg::Str(&sink.risk),
                Arg::Str(&sink.cwe),
            ],
        );
    }
}

fn emit_taint_sink_shell(
    emitter: &mut Emitter,
    ns: &str,
    callee: &str,
    (arg, sink): (usize, &Sink),
) {
    if let Some(shell) = &sink.shell {
        let name_at = shell.name_at.unwrap_or(arg) as i64;
        emitter.row(
            "taint_sink_shell",
            &[
                Arg::Str(ns),
                Arg::Str(callee),
                Arg::Int(name_at),
                Arg::Int(name_at + 1),
                Arg::Int(name_at + 2),
            ],
        );
    }
}

/// Derives `rstyle-core` records for every document in parallel across available worker threads.
pub(crate) fn derive_records_parallel(
    documents: &[Document],
    demand: Demand,
) -> Vec<Result<Vec<Record>, String>> {
    if documents.is_empty() {
        return Vec::new();
    }
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(documents.len());
    let chunk_size = documents.len().div_ceil(workers);
    std::thread::scope(|scope| {
        let handles: Vec<_> = documents
            .chunks(chunk_size)
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|doc| rstyle_core::cpg::records::records(doc, demand))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("record worker"))
            .collect()
    })
}

/// Emits flow-sensitive, result-use, and value-flow facts for one document's derived records.
pub(crate) fn emit_document_flow(
    emitter: &mut Emitter,
    (unit, records): (&Unit, &[Record]),
    (defs, lines): (&HashMap<&str, &Definition>, Option<&LineTable<'_>>),
    layers: EmitLayers,
) {
    if layers.has(EmitLayers::WRITES)
        && let Some(lines) = lines
    {
        let flows_by_fn: HashMap<&str, &Derived> = records
            .iter()
            .filter(|r| {
                matches!(r.measured, Measured::Known(_))
                    && matches!(r.defects, Some(Examined::Read { .. }))
            })
            .filter_map(|r| Some((r.function.as_str(), r.flow.as_ref()?)))
            .collect();
        emit_unit_writes(emitter, unit, &flows_by_fn, (defs, lines));
    }
    if layers.has(
        EmitLayers::FLOW_DATA
            | EmitLayers::FLOW_CTRL
            | EmitLayers::RESULTS
            | EmitLayers::VALUE_FLOWS,
    ) {
        for record in records {
            emit_record(emitter, record, layers);
        }
    }
}

fn emit_record(emitter: &mut Emitter, record: &Record, layers: EmitLayers) {
    if layers.has(EmitLayers::FLOW_DATA | EmitLayers::FLOW_CTRL)
        && let Some(flow) = &record.flow
    {
        emit_derived_flow(emitter, &record.identity, flow, layers);
    }
    if layers.has(EmitLayers::RESULTS | EmitLayers::VALUE_FLOWS)
        && matches!(record.measured, Measured::Known(_))
        && let Some(Examined::Read { results, flows, .. }) = &record.defects
    {
        if layers.has(EmitLayers::RESULTS) {
            emit_result_uses(emitter, &record.identity, &record.path, results);
        }
        if layers.has(EmitLayers::VALUE_FLOWS) {
            emit_value_flows(emitter, &record.identity, flows);
        }
    }
}

fn emit_derived_flow(emitter: &mut Emitter, fn_id: &str, flow: &Derived, layers: EmitLayers) {
    if layers.has(EmitLayers::FLOW_DATA) {
        emit_derived_flow_data(emitter, fn_id, flow);
    }
    if layers.has(EmitLayers::FLOW_CTRL) {
        emit_derived_flow_ctrl(emitter, fn_id, flow);
    }
    for closure in flow.closures.values() {
        emit_derived_flow(emitter, fn_id, closure, layers);
    }
}

fn emit_derived_flow_data(emitter: &mut Emitter, fn_id: &str, flow: &Derived) {
    for edge in flow.data.as_deref().unwrap_or_default() {
        emitter.row(
            "flow_def_use",
            &[
                Arg::Str(fn_id),
                Arg::Str(&edge.source),
                Arg::Str(&edge.target),
                Arg::Str(&edge.symbol),
                Arg::Bool(edge.approximate),
            ],
        );
    }
}

fn emit_derived_flow_ctrl(emitter: &mut Emitter, fn_id: &str, flow: &Derived) {
    for edge in &flow.control {
        emitter.row(
            "flow_ctrl_dep",
            &[
                Arg::Str(fn_id),
                Arg::Str(&edge.source),
                Arg::Str(&edge.target),
                Arg::Str(&edge.kind),
            ],
        );
    }
    for (head, members) in &flow.loops {
        for member in members {
            emitter.row(
                "flow_loop",
                &[Arg::Str(fn_id), Arg::Str(head), Arg::Str(member)],
            );
        }
    }
}

fn emit_result_uses(emitter: &mut Emitter, fn_id: &str, path: &str, results: &[ResultUse]) {
    for item in results {
        let site = format!("{path}:{}:{}", item.line, item.column);
        emitter.row(
            "result_use",
            &[
                Arg::Str(&site),
                Arg::Str(fn_id),
                Arg::Str(&item.callee),
                Arg::Str(&item.name),
                Arg::Int(item.line as i64),
                Arg::Bool(item.dropped),
            ],
        );
    }
}

fn emit_value_flows(emitter: &mut Emitter, fn_id: &str, flows: &ValueFlows) {
    emit_flow_calls(emitter, fn_id, &flows.namespace, &flows.calls);
    emit_flow_hops(emitter, fn_id, flows);
    for param in &flows.parameters {
        let ty_op = strip_ns(
            param.ty.operation.as_deref(),
            &param.ty.name,
            &param.ty.identity,
        );
        emitter.row(
            "flow_typed_param",
            &[
                Arg::Str(fn_id),
                Arg::Str(&flows.namespace),
                Arg::Int(param.position as i64),
                Arg::Str(ty_op),
                Arg::Int(param.line as i64),
            ],
        );
    }
}

fn emit_flow_calls(emitter: &mut Emitter, fn_id: &str, ns: &str, calls: &[FlowCall]) {
    for (idx, call) in calls.iter().enumerate() {
        let op = strip_ns(call.operation.as_deref(), &call.name, &call.identity);
        emitter.row(
            "flow_call",
            &[
                Arg::Str(fn_id),
                Arg::Int(idx as i64),
                Arg::Str(ns),
                Arg::Str(&call.identity),
                Arg::Str(&call.selected),
                Arg::Str(op),
                Arg::Int(call.line as i64),
            ],
        );
        emit_call_keys(emitter, fn_id, idx as i64, call);
        emit_call_args_meta(emitter, fn_id, idx as i64, call);
    }
}

fn emit_call_keys(emitter: &mut Emitter, fn_id: &str, call_idx: i64, call: &FlowCall) {
    let op = call.operation.as_deref();
    let bare = op.and_then(|s| s.split_once(':').map(|(_, rest)| rest));
    let candidates = [
        op,
        bare,
        Some(call.name.as_str()),
        Some(strip_identity_ns(&call.identity)),
    ];
    let mut seen = [""; 4];
    let mut count = 0usize;
    for key in candidates.into_iter().flatten().filter(|s| !s.is_empty()) {
        if !seen[..count].contains(&key) {
            seen[count] = key;
            count += 1;
            emitter.row(
                "flow_call_key",
                &[Arg::Str(fn_id), Arg::Int(call_idx), Arg::Str(key)],
            );
        }
    }
}

fn emit_call_args_meta(emitter: &mut Emitter, fn_id: &str, call_idx: i64, call: &FlowCall) {
    for (pos, text) in &call.literals {
        emitter.row(
            "flow_literal",
            &[
                Arg::Str(fn_id),
                Arg::Int(call_idx),
                Arg::Int(*pos as i64),
                Arg::Str(text),
            ],
        );
    }
    for (param, lit) in &call.named {
        emitter.row(
            "flow_named",
            &[
                Arg::Str(fn_id),
                Arg::Int(call_idx),
                Arg::Str(param),
                Arg::Str(lit),
            ],
        );
    }
    emit_call_lists_and_strings(emitter, fn_id, call_idx, call);
}

fn emit_call_lists_and_strings(emitter: &mut Emitter, fn_id: &str, call_idx: i64, call: &FlowCall) {
    for (pos, elems) in &call.lists {
        for (elem_idx, text) in elems.iter().enumerate() {
            if let Some(text) = text.as_deref() {
                emitter.row(
                    "flow_list_lit",
                    &[
                        Arg::Str(fn_id),
                        Arg::Int(call_idx),
                        Arg::Int(*pos as i64),
                        Arg::Int(elem_idx as i64),
                        Arg::Str(text),
                    ],
                );
            }
        }
    }
    for pos in &call.strings {
        emitter.row(
            "flow_string_arg",
            &[Arg::Str(fn_id), Arg::Int(call_idx), Arg::Int(*pos as i64)],
        );
    }
}

fn emit_flow_hops(emitter: &mut Emitter, fn_id: &str, flows: &ValueFlows) {
    for hop in &flows.hops {
        let (from_kind, from_idx) = match hop.from {
            Start::Result(i) => ("result", i as i64),
            Start::Parameter(p) => ("param", p as i64),
        };
        if let End::Argument {
            call,
            position,
            element: Some(elem),
        } = hop.to
        {
            emitter.row(
                "flow_hop_elem",
                &[
                    Arg::Str(fn_id),
                    Arg::Str(from_kind),
                    Arg::Int(from_idx),
                    Arg::Int(call as i64),
                    Arg::Int(position as i64),
                    Arg::Int(elem as i64),
                ],
            );
            continue;
        }
        let (to_kind, to_call, to_pos) = match hop.to {
            End::Argument { call, position, .. } => ("arg", call as i64, position as i64),
            End::Unplaced { call } => ("unplaced", call as i64, -1),
            End::Returned => ("return", -1, -1),
        };
        emitter.row(
            "flow_hop",
            &[
                Arg::Str(fn_id),
                Arg::Str(from_kind),
                Arg::Int(from_idx),
                Arg::Str(to_kind),
                Arg::Int(to_call),
                Arg::Int(to_pos),
            ],
        );
    }
}

fn strip_ns<'a>(operation: Option<&'a str>, name: &'a str, identity: &'a str) -> &'a str {
    if let Some(op) = operation {
        return op.split_once(':').map_or(op, |(_, rest)| rest);
    }
    if !name.is_empty() {
        return name;
    }
    strip_identity_ns(identity)
}

fn strip_identity_ns(identity: &str) -> &str {
    identity
        .split_once("::")
        .filter(|(ns, _)| matches!(*ns, "py" | "go" | "cxx" | "rust"))
        .map_or(identity, |(_, rest)| rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstyle_core::cpg::defects::value_flow::Hop;

    fn parse_fixture(name: &str) -> Document {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../rstyle-core/src/cpg/testdata")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn strip_ns_handles_operation_name_and_prefixed_identity() {
        let ok = strip_ns(Some("go:os.Open"), "os.Open", "go::os.Open") == "os.Open"
            && strip_ns(None, "builtins.eval", "py::builtins.eval") == "builtins.eval"
            && strip_ns(None, "", "py::os.environ") == "os.environ"
            && strip_ns(None, "", "rust::std::env::var") == "std::env::var"
            && strip_ns(None, "", "plain_fn") == "plain_fn";
        assert!(ok);
    }

    #[test]
    fn emit_flow_handles_missing_unit_and_unplaced_hop() {
        let mut doc = parse_fixture("taint-cxx.cpg.json");
        let mut emitter = Emitter::new();
        let flows = ValueFlows {
            identity: "demo::f".into(),
            namespace: "go".into(),
            calls: Vec::new(),
            hops: vec![Hop {
                from: Start::Parameter(0),
                to: End::Unplaced { call: 0 },
            }],
            parameters: Vec::new(),
        };
        emit_flow_hops(&mut emitter, "demo::f", &flows);
        doc.unit = None;
        let derived = derive_records_parallel(
            &[doc],
            Demand {
                graphs: false,
                bounds: false,
                flow: true,
                defects: true,
            },
        );
        let emitted = emitter.finish(1, 0);
        assert!(derived[0].is_err() && emitted.counts.get("flow_hop") == Some(&1));
    }

    #[test]
    fn emit_record_skips_missing_flow() {
        let doc = parse_fixture("taint-cxx.cpg.json");
        let mut records = rstyle_core::cpg::records::records(
            &doc,
            Demand {
                graphs: false,
                bounds: false,
                flow: false,
                defects: true,
            },
        )
        .unwrap();
        let mut emitter = Emitter::new();
        let record = records.remove(0);
        emit_record(&mut emitter, &record, EmitLayers::all());
        assert!(record.flow.is_none());
    }
}
