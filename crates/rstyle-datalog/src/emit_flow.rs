//! Emits Layer 4 flow-sensitive reaching-definition, result-use, and value-flow facts
//! from `rstyle_core::cpg::run_records` so defect rules can run declaratively in Datalog.

use rstyle_core::cpg::defects::Examined;
use rstyle_core::cpg::defects::ignored_result::ResultUse;
use rstyle_core::cpg::defects::value_flow::{End, FlowCall, Start, ValueFlows};
use rstyle_core::cpg::flow::Derived;
use rstyle_core::cpg::model::{AccessMode, Document, Origin};
use rstyle_core::cpg::records::{Demand, Record};

use crate::emit::{Arg, Emitter, LineTable};

/// Schema documentation for Layer 4 flow-sensitive & defect base relations.
pub const FLOW_SCHEMA: &[(&str, &str)] = &[
    (
        "flow_def_use",
        "(FnId, WriteNode, ReadNode, Symbol, Approx)",
    ),
    ("flow_ctrl_dep", "(FnId, BranchNode, TargetNode, Kind)"),
    ("flow_loop", "(FnId, HeadNode, MemberNode)"),
    ("flow_write", "(FnId, NodeId, SymId, SymName, Line)"),
    (
        "result_use",
        "(SiteIdx, FnId, CalleeId, CalleeName, Line, Dropped)",
    ),
    (
        "flow_call",
        "(FnId, CallIdx, Ns, Identity, Selected, Op, Line)",
    ),
    (
        "flow_hop",
        "(FnId, FromKind, FromIdx, ToKind, ToCallIdx, ToPos)",
    ),
    ("flow_typed_param", "(FnId, Ns, ParamPos, TypeOp, Line)"),
    ("flow_literal", "(FnId, CallIdx, ArgPos, Text)"),
];

/// Emits flow-sensitive, result-use, and value-flow facts for `documents`.
pub(crate) fn emit_flow_layer(emitter: &mut Emitter, documents: &[Document]) {
    emit_source_writes(emitter, documents);
    let demand = Demand {
        graphs: false,
        bounds: false,
        flow: true,
        defects: true,
    };
    let mut next_site: i64 = 0;
    for doc in documents {
        let value = serde_json::to_value(doc).expect("Document is serializable");
        let Ok(records) = rstyle_core::cpg::run_records(vec![value], demand) else {
            continue;
        };
        for record in &records {
            next_site = emit_record(emitter, record, next_site);
        }
    }
}

fn emit_source_writes(emitter: &mut Emitter, documents: &[Document]) {
    for doc in documents {
        let Some(unit) = doc.unit.as_ref() else {
            continue;
        };
        let lines = LineTable::new(unit);
        let defs: std::collections::HashMap<&str, &str> = unit
            .definitions
            .iter()
            .map(|d| (d.id.as_str(), d.stable_identity.as_str()))
            .collect();
        for function in unit.functions.as_deref().unwrap_or_default() {
            let fn_id = defs
                .get(function.definition.as_str())
                .copied()
                .unwrap_or(&function.name);
            emit_fn_writes(emitter, fn_id, function, &lines);
        }
    }
}

fn emit_fn_writes(
    emitter: &mut Emitter,
    fn_id: &str,
    function: &rstyle_core::cpg::model::Function,
    lines: &LineTable<'_>,
) {
    let nodes: std::collections::HashMap<&str, &rstyle_core::cpg::model::Node> =
        function.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let symbols: std::collections::HashMap<&str, &str> = function
        .symbols
        .iter()
        .map(|s| (s.id.as_str(), s.name.as_str()))
        .collect();
    for access in &function.accesses {
        if access.mode != AccessMode::Write {
            continue;
        }
        let Some(node) = nodes.get(access.node.as_str()) else {
            continue;
        };
        if node.provenance.origin != Origin::Source {
            continue;
        }
        let sym_name = symbols.get(access.symbol.as_str()).copied().unwrap_or("");
        let line = lines.line_of(node.span.as_ref());
        emitter.row(
            "flow_write",
            &[
                Arg::Str(fn_id),
                Arg::Str(&access.node),
                Arg::Str(&access.symbol),
                Arg::Str(sym_name),
                Arg::Int(line),
            ],
        );
    }
}

fn emit_record(emitter: &mut Emitter, record: &Record, mut next_site: i64) -> i64 {
    if let Some(flow) = &record.flow {
        emit_derived_flow(emitter, &record.identity, flow);
    }
    if let Some(Examined::Read { results, flows, .. }) = &record.defects {
        next_site = emit_result_uses(emitter, &record.identity, results, next_site);
        emit_value_flows(emitter, &record.identity, flows);
    }
    next_site
}

fn emit_derived_flow(emitter: &mut Emitter, fn_id: &str, flow: &Derived) {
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

fn emit_result_uses(
    emitter: &mut Emitter,
    fn_id: &str,
    results: &[ResultUse],
    mut next_site: i64,
) -> i64 {
    for item in results {
        emitter.row(
            "result_use",
            &[
                Arg::Int(next_site),
                Arg::Str(fn_id),
                Arg::Str(&item.callee),
                Arg::Str(&item.name),
                Arg::Int(item.line as i64),
                Arg::Bool(item.dropped),
            ],
        );
        next_site += 1;
    }
    next_site
}

fn emit_value_flows(emitter: &mut Emitter, fn_id: &str, flows: &ValueFlows) {
    emit_flow_calls(emitter, fn_id, &flows.namespace, &flows.calls);
    emit_flow_hops(emitter, fn_id, flows);
    for param in &flows.parameters {
        let ty_op = strip_ns(param.ty.operation.as_deref(), &param.ty.identity);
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
        let op = strip_ns(call.operation.as_deref(), &call.identity);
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
        for (pos, text) in &call.literals {
            emitter.row(
                "flow_literal",
                &[
                    Arg::Str(fn_id),
                    Arg::Int(idx as i64),
                    Arg::Int(*pos as i64),
                    Arg::Str(text),
                ],
            );
        }
    }
}

fn emit_flow_hops(emitter: &mut Emitter, fn_id: &str, flows: &ValueFlows) {
    for hop in &flows.hops {
        let (from_kind, from_idx) = match hop.from {
            Start::Result(i) => ("result", i as i64),
            Start::Parameter(p) => ("param", p as i64),
        };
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

fn strip_ns<'a>(operation: Option<&'a str>, fallback: &'a str) -> &'a str {
    let Some(op) = operation else {
        return fallback;
    };
    op.split_once(':').map_or(op, |(_, rest)| rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstyle_core::cpg::defects::value_flow::Hop;
    use rstyle_core::cpg::model::Access;

    fn parse_fixture(name: &str) -> Document {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../rstyle-core/src/cpg/testdata")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn emit_flow_handles_missing_unit_dangling_access_and_unplaced_hop() {
        let mut doc = parse_fixture("taint-cxx.cpg.json");
        let unit = doc.unit.as_ref().unwrap();
        let mut func = unit.functions.as_ref().unwrap()[0].clone();
        func.accesses.push(Access {
            node: "missing-node-id".into(),
            symbol: "sym".into(),
            mode: AccessMode::Write,
        });
        let lines = LineTable::new(unit);
        let mut emitter = Emitter::new();
        emit_fn_writes(&mut emitter, "demo::f", &func, &lines);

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
        emit_flow_layer(&mut emitter, &[doc]);
        let emitted = emitter.finish(1, 0);
        assert_eq!(emitted.counts.get("flow_hop"), Some(&1));
    }

    #[test]
    fn emit_record_skips_missing_flow() {
        let doc = parse_fixture("taint-cxx.cpg.json");
        let value = serde_json::to_value(&doc).unwrap();
        let mut records = rstyle_core::cpg::run_records(
            vec![value],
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
        let next = emit_record(&mut emitter, &record, 0);
        assert!(record.flow.is_none() && next >= 0);
    }
}
