//! Emits `datafox::NumberedFacts` from one or more Rstyle `compat.cpg` documents.
//!
//! Facts are emitted in four layers from a single parallel `rstyle_core::cpg::records` pass:
//! 1. **Unit & symbols**: `unit`, `file`, `capability`, `import`, `def`, `implements`.
//! 2. **Derived semantic facts** (from `Record.measured` + CPG callbacks):
//!    `fn_def`, `param`, `call`, `ext_call`, `callback_edge`, `effect`, `mutation`,
//!    `mutates_type`, `guard_clause`.
//! 3. **Intra-procedural CPG/CFG/PDG**: `cfg_edge`, `cfg_exit`, `pdg_node`, `pdg_edge`,
//!    `place_access`, `call_ref`, `cpg_node`, closure metadata and graph membership.
//! 4. **Flow-sensitive, defect, and taint contract facts** (`emit_flow`).

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use datafox::{FactId, NumberedFacts, NumberedFactsBuilder};
use rstyle_core::config::EffectPaths;
use rstyle_core::cpg::model::{
    Definition, Document, FileSpan, Function, NodeKind, Producer, Ran, RefTarget, Step, TargetKind,
    Unit,
};
use rstyle_core::cpg::records::{Demand, Measured, Record};
use rstyle_core::facts::{CallEvent, EdgeKind, EffectKind, FnFacts, LibraryClass, Pdg};
use serde::Serialize;

/// Bitmask selecting which CPG fact layers to derive and emit for a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmitLayers(u32);

impl EmitLayers {
    pub const UNIT: u32 = 1 << 0;
    pub const FN_DEF: u32 = 1 << 1;
    pub const FN_DETAILS: u32 = 1 << 2;
    pub const PDG: u32 = 1 << 3;
    pub const CPG_CFG: u32 = 1 << 4;
    pub const FLOW_DATA: u32 = 1 << 5;
    pub const FLOW_CTRL: u32 = 1 << 6;
    pub const WRITES: u32 = 1 << 7;
    pub const RESULTS: u32 = 1 << 8;
    pub const VALUE_FLOWS: u32 = 1 << 9;
    pub const CALLBACKS: u32 = 1 << 10;
    pub const CFG: u32 = 1 << 11;
    pub const FLOW_ORDER: u32 = 1 << 12;
    pub const SYNTAX: u32 = 1 << 13;
    pub const CALL_NODES: u32 = 1 << 14;
    pub const CLOSURES: u32 = 1 << 15;
    pub const FLOW_MEMBERS: u32 = 1 << 16;
    pub const VALUES: u32 = 1 << 17;
    pub const SUMMARY_INPUTS: u32 = 1 << 18;
    pub(crate) const CASES: u32 = 1 << 19;
    pub(crate) const SUMMARIES: u32 =
        Self::CASES | Self::SUMMARY_INPUTS | Self::VALUES | Self::CLOSURES;
    pub const PATH_TESTS: u32 = 1 << 20;
    pub(crate) const PATHS: u32 = Self::PATH_TESTS | Self::CFG | Self::FLOW_MEMBERS;
    pub const PATH_BINDINGS: u32 = 1 << 21;
    pub(crate) const SUMMARY_PATHS: u32 =
        Self::PATHS | Self::PATH_BINDINGS | Self::SYNTAX | Self::SUMMARIES;
    const ALL_BITS: u32 = (1 << 22) - 1;
    const GRAPHS: u32 = Self::CFG | Self::FLOW_MEMBERS;
    pub(crate) const DERIVED_FLOW: u32 = Self::FLOW_DATA | Self::FLOW_CTRL | Self::FLOW_ORDER;
    pub(crate) const RECORD_FLOW: u32 = Self::DERIVED_FLOW | Self::RESULTS | Self::VALUE_FLOWS;
    const KEPT_BITS: u32 = Self::FN_DEF | Self::FN_DETAILS | Self::PDG | Self::RECORD_FLOW;
    const NEEDS_RECORDS: u32 = Self::KEPT_BITS | Self::WRITES | Self::CALL_NODES;

    pub const fn all() -> Self {
        Self(Self::ALL_BITS)
    }

    pub const fn empty() -> Self {
        Self(0)
    }

    pub const fn has(self, mask: u32) -> bool {
        (self.0 & mask) != 0
    }

    pub(crate) const fn contains(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// The layers a store's records hold. The others are read from a document's unit.
    pub const fn kept() -> Self {
        Self(Self::KEPT_BITS)
    }

    /// The base relations in these layers that a store's records don't hold.
    pub fn document_only(self) -> Vec<&'static str> {
        let missing = self.0 & !Self::KEPT_BITS;
        let relations = Rel::LAYERS.iter();
        relations
            .filter(|(_, mask)| mask & missing != 0)
            .map(|&(name, _)| name)
            .collect()
    }

    pub fn add_predicate(&mut self, predicate: &str) {
        if let Some(mask) = Rel::layer_of(predicate).or_else(|| crate::stdlib::layer_of(predicate))
        {
            self.0 |= mask;
        }
    }

    pub(crate) fn available_in_store(demand: Demand) -> Self {
        let mut layers = Self::FN_DEF | Self::FN_DETAILS;
        if demand.graphs {
            layers |= Self::PDG;
        }
        if demand.flow {
            layers |= Self::DERIVED_FLOW;
        }
        if demand.defects {
            layers |= Self::RESULTS | Self::VALUE_FLOWS;
        }
        Self(layers)
    }

    pub(crate) fn demand(self) -> Demand {
        Demand {
            values: false,
            graphs: self.has(Self::PDG),
            bounds: false,
            flow: self.has(Self::DERIVED_FLOW | Self::WRITES),
            defects: self.has(Self::WRITES | Self::RESULTS | Self::VALUE_FLOWS | Self::CALL_NODES),
        }
    }
}

macro_rules! define_relations {
    (
        base { $( $BaseVar:ident ($base_name:literal, $base_sig:literal, $base_layer:expr) ),* $(,)? }
        flow { $( $FlowVar:ident ($flow_name:literal, $flow_sig:literal, $flow_layer:expr) ),* $(,)? }
    ) => {
        /// Typed base relation identifier generated from a single source of truth so
        /// emission sites, schema documentation, and `EmitLayers` cannot drift.
        #[repr(u8)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum Rel {
            $( $BaseVar, )*
            $( $FlowVar, )*
        }

        impl Rel {
            const NAMES: &[&str] = &[
                $( $base_name, )*
                $( $flow_name, )*
            ];

            const LAYERS: &[(&str, u32)] = &[
                $( ($base_name, $base_layer), )*
                $( ($flow_name, $flow_layer), )*
            ];

            pub(crate) const fn name(self) -> &'static str {
                Self::NAMES[self as usize]
            }

            pub(crate) fn layer_of(name: &str) -> Option<u32> {
                Self::LAYERS
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|&(_, mask)| mask)
            }
        }

        /// Schema documentation for every base relation emitted from a CPG document.
        pub const BASE_SCHEMA: &[(&str, &str)] = &[
            $( ($base_name, $base_sig), )*
        ];

        /// Schema documentation for Layer 4 flow-sensitive, defect, and taint contract relations.
        pub const FLOW_SCHEMA: &[(&str, &str)] = &[
            $( ($flow_name, $flow_sig), )*
        ];
    };
}

define_relations! {
    base {
        Unit("unit", "(UnitId, Language, LangVersion, Producer)", EmitLayers::UNIT),
        File("file", "(FileId, Path, IsTest)", EmitLayers::UNIT),
        Capability("capability", "(UnitId, Name, Status)", EmitLayers::UNIT),
        Import("import", "(UnitId, Namespace, Path)", EmitLayers::UNIT),
        Def("def", "(DefId, Kind, Name, StableId, Scope, Standard)", EmitLayers::UNIT),
        Implements("implements", "(ImplDef, TraitDef)", EmitLayers::UNIT | EmitLayers::FN_DEF),
        FnDef("fn_def", "(FnId, Name, File, Line, Params, Statements, Cyclomatic, Cognitive)", EmitLayers::FN_DEF),
        Param("param", "(FnId, Index, Name, Type, Uses) — Index matches pdg_node (1-based when receiver is at 0)", EmitLayers::FN_DETAILS),
        Call("call", "(CallerId, CalleeId, Line, Dynamic)", EmitLayers::FN_DETAILS),
        ExtCall("ext_call", "(CallerId, CalleeName, Line, Dynamic, LibraryClass)", EmitLayers::FN_DETAILS),
        CallbackEdge("callback_edge", "(CallerId, ViaCallee, RanId, Line)", EmitLayers::CALLBACKS),
        Effect("effect", "(FnId, Kind, Detail, Line)", EmitLayers::FN_DETAILS),
        Mutation("mutation", "(FnId, Root, FieldPath, Line, Escapes, Delegated)", EmitLayers::FN_DETAILS),
        MutatesType("mutates_type", "(FnId, TypeId)", EmitLayers::FN_DETAILS),
        GuardClause("guard_clause", "(FnId, Line, NestedStatements)", EmitLayers::FN_DETAILS),
        Closure("closure", "(FnId, ClosureNode) — syntax identity, even without a separate body CFG", EmitLayers::CLOSURES),
        ClosureEntry("closure_entry", "(FnId, ClosureNode, Entry) — separate body CFG, when recorded", EmitLayers::CLOSURES),
        FlowMember("flow_member", "(FnId, Entry, NodeId) — outer or closure CFG vertex including boundaries", EmitLayers::FLOW_MEMBERS),
        ClosureCapture("closure_capture", "(FnId, ClosureNode, SymbolId, Mode)", EmitLayers::CLOSURES),
        ClosureInvoke("closure_invoke", "(FnId, CallNode, ClosureNode, Kind) — direct or callback", EmitLayers::CLOSURES),
        CfgEdge("cfg_edge", "(FnId, SourceNode, TargetNode, Kind, LoopRole)", EmitLayers::CFG),
        CfgExit("cfg_exit", "(FnId, NodeId, Kind)", EmitLayers::CFG),
        PdgNode("pdg_node", "(FnId, NodeIdx, Kind, CalleeId, Detail, Line)", EmitLayers::PDG),
        PdgEdge("pdg_edge", "(FnId, FromIdx, ToIdx, Kind, ArgPos)", EmitLayers::PDG),
        PlaceAccess("place_access", "(FnId, NodeId, RootName, Path, Access, Mode, Escapes, Line)", EmitLayers::CPG_CFG),
        CallRef("call_ref", "(FnId, NodeId, Target, Dispatch, Status, CallsBack, Line)", EmitLayers::CPG_CFG),
        Operator("operator", "(FnId, NodeId, Op)", EmitLayers::SYNTAX),
        Operand("operand", "(FnId, NodeId, Position, ChildNode) — zero-based", EmitLayers::SYNTAX),
        BranchCondition("branch_condition", "(FnId, BranchNode, ConditionNode)", EmitLayers::SYNTAX),
        BranchTaken("branch_taken", "(FnId, BranchNode, TargetNode, Truth) — true = 1, false = 0", EmitLayers::SYNTAX),
        CallNode("call_node", "(FnId, CallIdx, NodeId) — joins flow_call to CPG nodes", EmitLayers::CALL_NODES),
        CallArgument("call_argument", "(FnId, CallIdx, ArgPos, NodeId) — positions match flow_hop", EmitLayers::CALL_NODES),
        PathConflict("path_conflict", "(Fn) — multiple control graphs or test interpretations for one stable identity", EmitLayers::PATH_TESTS),
        PathBindingConflict("path_binding_conflict", "(Fn) — documents disagree on call bindings or parameters", EmitLayers::PATH_BINDINGS),
        PathBinding("path_binding", "(Fn, Node, Symbol, Kind, Value, Min, Max) — formal or actual scalar binding", EmitLayers::PATH_BINDINGS),
        PathTest("path_test", "(Fn, Branch, Symbol, Op, Value, Min, Max) — stable predicate, decimal string bounds", EmitLayers::PATH_TESTS),
        SummarySite("summary_site", "(Fn, Entry, Site) — reachable in this body", EmitLayers::SUMMARY_INPUTS),
        SummaryGuard("summary_guard", "(Fn, Entry, Site, Test, Truth) — required branch outcome", EmitLayers::SUMMARY_INPUTS),
        SummaryEffect("summary_effect", "(Fn, Site, Operand, Kind, Detail) — local operation on an operand", EmitLayers::SUMMARY_INPUTS),
        SummaryBoolean("summary_boolean", "(Fn, Node, Pos, Positive) — formal or constant (-1)", EmitLayers::SUMMARY_INPUTS),
        ValueEntry("value_entry", "(FnId, Entry) — outer CFG only", EmitLayers::VALUES),
        ValueParam("value_param", "(FnId, Pos, Symbol, TypeId) — receiver first", EmitLayers::VALUES),
        ValueCall("value_call", "(FnId, Call, Callee) — empty for unknown targets", EmitLayers::VALUES),
        ValueCallee("value_callee", "(FnId, Call, Operand) — called function value", EmitLayers::VALUES),
        ValueArgument("value_argument", "(FnId, Call, Pos, Node) — inner operand, -1 for unplaced arguments", EmitLayers::VALUES),
        ValueMode("value_mode", "(FnId, Node, Mode) — argument mode after adjustments", EmitLayers::VALUES),
        ValueReturn("value_return", "(FnId, Entry, Node) — separate function and closure returns", EmitLayers::VALUES),
        ValueSeed("value_seed", "(FnId, Kind, Origin, Node) — site or binding that introduces a value", EmitLayers::VALUES),
        ValueStep("value_step", "(FnId, From, To, Kind) — direct provenance edge", EmitLayers::VALUES),
        ValueComponent("value_component", "(FnId, Source, Position, Target) — destructured result", EmitLayers::VALUES),
        ValueField("value_field", "(FnId, Field, Base, Member) — empty for unknown members", EmitLayers::VALUES),
        ValueMember("value_member", "(FnId, Record, Member, Initializer)", EmitLayers::VALUES),
        ValueFieldFlow("value_field_flow", "(FnId, WriteField, ReadField) — candidate before checking base identity", EmitLayers::VALUES),
        ValueInitial("value_initial", "(FnId, ReadField) — may still see the initializer", EmitLayers::VALUES),
        CpgNode("cpg_node", "(FnId, NodeId, Kind, OriginalKind, Line)", EmitLayers::CPG_CFG),
    }
    flow {
        FlowIdom("flow_idom", "(FnId, Dominator, NodeId) — immediate, excludes entry", EmitLayers::FLOW_ORDER),
        FlowIpdom("flow_ipdom", "(FnId, PostDominator, NodeId) — immediate, excludes virtual exit", EmitLayers::FLOW_ORDER),
        FlowExecution("flow_execution", "(FnId, Before, After) — nearest required predecessor operation", EmitLayers::FLOW_ORDER),
        FlowDefUse("flow_def_use", "(FnId, WriteNode, ReadNode, Symbol, Approx)", EmitLayers::FLOW_DATA),
        FlowCtrlDep("flow_ctrl_dep", "(FnId, BranchNode, TargetNode, Kind)", EmitLayers::FLOW_CTRL),
        FlowLoop("flow_loop", "(FnId, HeadNode, MemberNode)", EmitLayers::FLOW_CTRL),
        FlowWrite("flow_write", "(FnId, NodeId, SymId, SymName, Line)", EmitLayers::WRITES),
        FlowUnreliableSym("flow_unreliable_sym", "(FnId, SymId)", EmitLayers::WRITES),
        ResultUse("result_use", "(SiteKey, FnId, CalleeId, CalleeName, Line, Dropped)", EmitLayers::RESULTS),
        FlowCall("flow_call", "(FnId, CallIdx, Ns, Identity, Selected, Op, Line)", EmitLayers::VALUE_FLOWS),
        FlowCallKey("flow_call_key", "(FnId, CallIdx, Key)", EmitLayers::VALUE_FLOWS),
        FlowHop("flow_hop", "(FnId, FromKind, FromIdx, ToKind, ToCallIdx, ToPos)", EmitLayers::VALUE_FLOWS),
        FlowHopElem("flow_hop_elem", "(FnId, FromKind, FromIdx, ToCallIdx, ToPos, ElemIdx)", EmitLayers::VALUE_FLOWS),
        FlowTypedParam("flow_typed_param", "(FnId, Ns, ParamPos, TypeOp, Line)", EmitLayers::VALUE_FLOWS),
        FlowLiteral("flow_literal", "(FnId, CallIdx, ArgPos, Text)", EmitLayers::VALUE_FLOWS),
        FlowNamed("flow_named", "(FnId, CallIdx, Param, Literal)", EmitLayers::VALUE_FLOWS),
        FlowListLit("flow_list_lit", "(FnId, CallIdx, ArgPos, ElemIdx, Text)", EmitLayers::VALUE_FLOWS),
        FlowStringArg("flow_string_arg", "(FnId, CallIdx, ArgPos)", EmitLayers::VALUE_FLOWS),
        TaintSource("taint_source", "(Ns, Key)", EmitLayers::VALUE_FLOWS),
        TaintSanitizer("taint_sanitizer", "(Ns, Key)", EmitLayers::VALUE_FLOWS),
        TaintInputParam("taint_input_param", "(Ns, TypeKey, WithKey)", EmitLayers::VALUE_FLOWS),
        TaintSinkAny("taint_sink_any", "(Ns, Key, ArgPos, Risk, Cwe)", EmitLayers::VALUE_FLOWS),
        TaintSinkOnly("taint_sink_only", "(Ns, Key, ArgPos, SourceKey, Risk, Cwe)", EmitLayers::VALUE_FLOWS),
        TaintSinkWhen("taint_sink_when", "(Ns, Key, ArgPos, Param, Literal, Risk, Cwe)", EmitLayers::VALUE_FLOWS),
        TaintSinkArgv("taint_sink_argv", "(Ns, Key, ArgPos, Risk, Cwe)", EmitLayers::VALUE_FLOWS),
        TaintSinkShell("taint_sink_shell", "(Ns, Key, NameAt, FlagAt, CodeAt)", EmitLayers::VALUE_FLOWS),
    }
}

/// Emitted numbered facts together with per-relation tuple counts.
pub struct EmittedFacts {
    pub numbered: NumberedFacts,
    pub counts: BTreeMap<String, usize>,
    pub fn_files: HashMap<String, String>,
    pub total_facts: usize,
    pub documents_loaded: usize,
    pub functions_loaded: usize,
}

#[derive(Clone, Copy)]
pub(crate) enum Arg<'a> {
    Str(&'a str),
    Int(i64),
    Bool(bool),
}

pub(crate) struct Emitter {
    builder: NumberedFactsBuilder,
    counts: BTreeMap<&'static str, usize>,
    fn_files: HashMap<String, String>,
    scratch: Vec<FactId>,
}

impl Emitter {
    pub(crate) fn new() -> Self {
        Self {
            builder: NumberedFactsBuilder::new(),
            counts: BTreeMap::new(),
            fn_files: HashMap::new(),
            scratch: Vec::with_capacity(8),
        }
    }

    pub(crate) fn record_fn_file(&mut self, fn_id: &str, path: &str) {
        self.fn_files.insert(fn_id.to_owned(), path.to_owned());
    }

    pub(crate) fn row(&mut self, relation: Rel, args: &[Arg<'_>]) {
        let name = relation.name();
        push_row(&mut self.builder, &mut self.scratch, name, args);
        *self.counts.entry(name).or_insert(0) += 1;
    }

    pub(crate) fn finish(self, documents_loaded: usize, functions_loaded: usize) -> EmittedFacts {
        let total_facts = self.counts.values().sum();
        let counts = self
            .counts
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect();
        EmittedFacts {
            numbered: self.builder.finish(),
            counts,
            fn_files: self.fn_files,
            total_facts,
            documents_loaded,
            functions_loaded,
        }
    }
}

fn push_row(
    builder: &mut NumberedFactsBuilder,
    scratch: &mut Vec<FactId>,
    relation: &'static str,
    args: &[Arg<'_>],
) {
    scratch.clear();
    scratch.extend(args.iter().map(|arg| match *arg {
        Arg::Str(s) => builder.str(s),
        Arg::Int(n) => builder.int(n),
        Arg::Bool(b) => builder.int(i64::from(b)),
    }));
    builder.push(relation, scratch);
}

/// O(log lines) line-lookup table precomputing newline offsets for each file in a CPG unit.
pub(crate) struct LineTable<'a> {
    newlines: HashMap<&'a str, Vec<usize>>,
}

impl<'a> LineTable<'a> {
    pub(crate) fn new(unit: &'a Unit) -> Self {
        let newlines = unit
            .files
            .iter()
            .filter_map(|file| {
                let content = file.content.as_deref()?;
                let offsets: Vec<usize> = content
                    .as_bytes()
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &b)| (b == b'\n').then_some(i))
                    .collect();
                Some((file.id.as_str(), offsets))
            })
            .collect();
        Self { newlines }
    }

    pub(crate) fn line_of(&self, span: Option<&FileSpan>) -> i64 {
        let Some(span) = span else { return 0 };
        let Some(offsets) = self.newlines.get(span.file.as_str()) else {
            return 0;
        };
        let line = offsets.partition_point(|&nl| nl < span.start) + 1;
        i64::try_from(line).unwrap_or(0)
    }
}

struct FnCtx<'a> {
    fn_id: &'a str,
    defs: &'a HashMap<&'a str, &'a Definition>,
    symbols: HashMap<&'a str, &'a str>,
    nodes: HashMap<&'a str, (Option<&'a FileSpan>, NodeKind)>,
    lines: &'a LineTable<'a>,
}

/// Emits all four CPG fact layers (including flow-sensitive & defect facts) for `documents`.
pub fn emit_documents(documents: &[Document]) -> Result<EmittedFacts, String> {
    emit_documents_with_layers(documents, EmitLayers::all())
}

/// Emits only the CPG fact layers requested by `layers`, avoiding unneeded derivations.
pub fn emit_documents_with_layers(
    documents: &[Document],
    layers: EmitLayers,
) -> Result<EmittedFacts, String> {
    let mut emitter = Emitter::new();
    if layers.has(EmitLayers::VALUE_FLOWS) {
        crate::emit_flow::emit_taint_contracts(&mut emitter);
    }
    let derived = if layers.has(EmitLayers::NEEDS_RECORDS) {
        crate::emit_flow::derive_records_parallel(documents, layers.demand())
    } else {
        documents.iter().map(|_| Ok(Vec::new())).collect()
    };
    let mut trees = TreeFacts {
        layers,
        paths: crate::path_tests::Index::default(),
    };
    let mut functions_loaded = 0usize;

    for (doc, records) in documents.iter().zip(derived) {
        let records = records?;
        let unit = doc
            .unit
            .as_ref()
            .ok_or_else(|| "The document has no unit".to_owned())?;
        functions_loaded += emit_document(&mut emitter, doc, (unit, &records), layers);
        if layers.has(
            EmitLayers::VALUES
                | EmitLayers::CALL_NODES
                | EmitLayers::SUMMARY_INPUTS
                | EmitLayers::PATH_TESTS
                | EmitLayers::PATH_BINDINGS,
        ) {
            trees.emit(&mut emitter, (unit, &doc.producer), &records)?;
        }
    }

    Ok(emitter.finish(documents.len(), functions_loaded))
}

struct TreeFacts<'a> {
    layers: EmitLayers,
    paths: crate::path_tests::Index<'a>,
}

impl<'a> TreeFacts<'a> {
    fn emit(
        &mut self,
        emitter: &mut Emitter,
        (unit, producer): (&'a Unit, &Producer),
        records: &[Record],
    ) -> Result<(), String> {
        let tables = rstyle_core::cpg::tree::Tables::for_producer(unit, producer)?;
        if self.layers.has(EmitLayers::CALL_NODES) {
            crate::emit_calls::emit_calls(emitter, unit, &tables, records)?;
        }
        self.paths
            .emit_layers(emitter, (unit, &tables), self.layers)?;
        self.emit_value_inputs(emitter, unit, &tables)
    }

    fn emit_value_inputs(
        &self,
        emitter: &mut Emitter,
        unit: &Unit,
        tables: &rstyle_core::cpg::tree::Tables<'_>,
    ) -> Result<(), String> {
        if self.layers.has(EmitLayers::VALUES) {
            crate::emit_values::emit_values(emitter, unit, tables)?;
        }
        if self.layers.has(EmitLayers::SUMMARY_INPUTS) {
            crate::summary_inputs::emit_inputs(emitter, unit, tables)?;
        }
        Ok(())
    }
}

/// Emits the layers of `layers` that pre-derived `rstyle-core` [`Record`]s hold, as a store's
/// `RSFACT` packs keep them, without a document. [`EmitLayers::document_only`] names the rest.
pub fn emit_records_with_layers(
    records: &[Record],
    packs_loaded: usize,
    layers: EmitLayers,
) -> EmittedFacts {
    let mut emitter = Emitter::new();
    if layers.has(EmitLayers::VALUE_FLOWS) {
        crate::emit_flow::emit_taint_contracts(&mut emitter);
    }
    let functions_loaded = emit_record_facts(&mut emitter, records, layers);
    for record in records {
        crate::emit_flow::emit_record(&mut emitter, record, layers);
    }
    emitter.finish(packs_loaded, functions_loaded)
}

fn emit_document(
    emitter: &mut Emitter,
    doc: &Document,
    (unit, records): (&Unit, &[Record]),
    layers: EmitLayers,
) -> usize {
    if layers.has(EmitLayers::UNIT) {
        emit_unit_layer(emitter, doc, unit);
    }
    let functions_loaded = emit_record_facts(emitter, records, layers);
    emit_unit_cpg_and_flow(emitter, unit, records, layers);
    functions_loaded
}

fn emit_record_facts(emitter: &mut Emitter, records: &[Record], layers: EmitLayers) -> usize {
    let emit_any = layers.has(EmitLayers::FN_DEF | EmitLayers::FN_DETAILS | EmitLayers::PDG);
    let mut functions_loaded = 0usize;
    for record in records {
        if let Measured::Known(facts) | Measured::Body(facts) = &record.measured {
            if emit_any {
                emit_fn_facts(
                    emitter,
                    facts,
                    record.graph.as_ref().or(facts.pdg.as_ref()),
                    layers,
                );
            }
            functions_loaded += 1;
        }
    }
    functions_loaded
}

fn emit_unit_cpg_and_flow(
    emitter: &mut Emitter,
    unit: &Unit,
    records: &[Record],
    layers: EmitLayers,
) {
    let need_cpg = layers.has(EmitLayers::CPG_CFG);
    let need_cb = layers.has(EmitLayers::CALLBACKS) && unit_has_callbacks(unit);
    let need_cfg = layers.has(EmitLayers::GRAPHS | EmitLayers::SYNTAX | EmitLayers::CLOSURES);
    let need_lines = need_cpg || need_cb || layers.has(EmitLayers::WRITES);
    let lines = need_lines.then(|| LineTable::new(unit));
    let defs: HashMap<&str, &Definition> = if need_lines || need_cfg {
        unit.definitions
            .iter()
            .map(|d| (d.id.as_str(), d))
            .collect()
    } else {
        HashMap::new()
    };
    if need_cfg {
        emit_unit_cfg(emitter, unit, &defs, layers);
    }
    if let Some(lines) = lines.as_ref()
        && (need_cpg || need_cb)
    {
        emit_unit_functions(emitter, unit, (&defs, lines), layers);
    }
    if layers.has(EmitLayers::RECORD_FLOW | EmitLayers::WRITES) {
        crate::emit_flow::emit_document_flow(
            emitter,
            (unit, records),
            (&defs, lines.as_ref()),
            layers,
        );
    }
}

fn emit_unit_cfg(
    emitter: &mut Emitter,
    unit: &Unit,
    defs: &HashMap<&str, &Definition>,
    layers: EmitLayers,
) {
    for function in unit.functions.as_deref().unwrap_or_default() {
        let fn_id = defs
            .get(function.definition.as_str())
            .map_or(function.name.as_str(), |d| d.stable_identity.as_str());
        if layers.has(EmitLayers::GRAPHS) {
            crate::emit_cfg::emit_graphs(emitter, fn_id, &function.cfg, layers);
        }
        if layers.has(EmitLayers::CLOSURES) {
            crate::emit_closures::emit_closures(emitter, fn_id, function);
        }
        if layers.has(EmitLayers::SYNTAX) {
            crate::emit_syntax::emit_syntax(emitter, fn_id, function);
        }
    }
}

fn fn_has_callbacks(function: &Function) -> bool {
    function
        .refs
        .iter()
        .any(|r| r.calls_back.as_ref().is_some_and(|cb| cb.runs.is_some()))
}

fn unit_has_callbacks(unit: &Unit) -> bool {
    unit.functions
        .as_deref()
        .unwrap_or_default()
        .iter()
        .any(fn_has_callbacks)
}

fn emit_unit_functions(
    emitter: &mut Emitter,
    unit: &Unit,
    (defs, lines): (&HashMap<&str, &Definition>, &LineTable<'_>),
    layers: EmitLayers,
) {
    let full_cpg = layers.has(EmitLayers::CPG_CFG);
    for function in unit.functions.as_deref().unwrap_or_default() {
        if full_cpg || fn_has_callbacks(function) {
            emit_function_cpg(emitter, function, (defs, lines), layers);
        }
    }
}

fn emit_unit_layer(emitter: &mut Emitter, doc: &Document, unit: &Unit) {
    emit_unit_meta(emitter, doc, unit);
    emit_imports(emitter, unit);
    emit_definitions(emitter, &unit.definitions);
}

fn emit_unit_meta(emitter: &mut Emitter, doc: &Document, unit: &Unit) {
    emitter.row(
        Rel::Unit,
        &[
            Arg::Str(&unit.id),
            Arg::Str(&unit.language.name),
            Arg::Str(&unit.language.version),
            Arg::Str(&doc.producer.name),
        ],
    );

    for file in &unit.files {
        emitter.row(
            Rel::File,
            &[
                Arg::Str(&file.id),
                Arg::Str(&file.path),
                Arg::Bool(file.test),
            ],
        );
    }

    for (name, cap) in &doc.coverage.capabilities {
        let status = enum_snake_name(&cap.status);
        emitter.row(
            Rel::Capability,
            &[
                Arg::Str(&unit.id),
                Arg::Str(name),
                Arg::Str(status.as_str()),
            ],
        );
    }
}

fn emit_imports(emitter: &mut Emitter, unit: &Unit) {
    let ns_names: HashMap<&str, &str> = unit
        .namespaces
        .iter()
        .map(|ns| (ns.id.as_str(), ns.name.as_str()))
        .collect();
    for import in &unit.imports {
        let ns = ns_names
            .get(import.namespace.as_str())
            .copied()
            .unwrap_or(&import.namespace);
        emitter.row(
            Rel::Import,
            &[Arg::Str(&unit.id), Arg::Str(ns), Arg::Str(&import.path)],
        );
    }
}

fn emit_definitions(emitter: &mut Emitter, definitions: &[Definition]) {
    let def_identities: HashMap<&str, &str> = definitions
        .iter()
        .map(|d| (d.id.as_str(), d.stable_identity.as_str()))
        .collect();
    for def in definitions {
        let kind = enum_snake_name(&def.kind);
        let scope = enum_snake_name(&def.scope);
        emitter.row(
            Rel::Def,
            &[
                Arg::Str(&def.id),
                Arg::Str(kind.as_str()),
                Arg::Str(&def.name),
                Arg::Str(&def.stable_identity),
                Arg::Str(scope.as_str()),
                Arg::Bool(def.standard),
            ],
        );

        if let Some(target_id) = def.implements.as_deref() {
            let target_stable = def_identities.get(target_id).copied().unwrap_or(target_id);
            emitter.row(
                Rel::Implements,
                &[Arg::Str(&def.stable_identity), Arg::Str(target_stable)],
            );
        }
    }
}

fn emit_fn_facts(emitter: &mut Emitter, facts: &FnFacts, pdg: Option<&Pdg>, layers: EmitLayers) {
    if layers.has(EmitLayers::FN_DEF) {
        emit_fn_def(emitter, facts);
    }
    if layers.has(EmitLayers::FN_DETAILS) {
        emit_fn_details(emitter, facts);
    }
    if layers.has(EmitLayers::PDG)
        && let Some(pdg) = pdg
    {
        emit_pdg(emitter, &facts.id, pdg);
    }
}

fn emit_fn_details(emitter: &mut Emitter, facts: &FnFacts) {
    emit_fn_params(emitter, facts);
    emit_fn_calls_and_effects(emitter, facts);
    emit_fn_mutations(emitter, facts);
}

fn emit_fn_def(emitter: &mut Emitter, facts: &FnFacts) {
    let cyc = facts.complexity.as_ref().map_or(0, |m| m.cyclomatic as i64);
    let cog = facts.complexity.as_ref().map_or(0, |m| m.cognitive as i64);
    emitter.record_fn_file(&facts.id, &facts.path);
    emitter.row(
        Rel::FnDef,
        &[
            Arg::Str(&facts.id),
            Arg::Str(&facts.name),
            Arg::Str(&facts.path),
            Arg::Int(facts.line as i64),
            Arg::Int(facts.params as i64),
            Arg::Int(facts.statements as i64),
            Arg::Int(cyc),
            Arg::Int(cog),
        ],
    );

    if let Some(iface) = facts.implements.as_deref() {
        emitter.row(Rel::Implements, &[Arg::Str(&facts.id), Arg::Str(iface)]);
    }
}

fn emit_fn_params(emitter: &mut Emitter, facts: &FnFacts) {
    let param_offset = i64::from(facts.has_self);
    for (idx, param) in facts.param_list.iter().enumerate() {
        emitter.row(
            Rel::Param,
            &[
                Arg::Str(&facts.id),
                Arg::Int(idx as i64 + param_offset),
                Arg::Str(&param.name),
                Arg::Str(&param.ty),
                Arg::Int(param.uses as i64),
            ],
        );
    }
}

fn emit_fn_calls_and_effects(emitter: &mut Emitter, facts: &FnFacts) {
    for edge in &facts.edges {
        emitter.row(
            Rel::Call,
            &[
                Arg::Str(&facts.id),
                Arg::Str(&edge.callee),
                Arg::Int(edge.line as i64),
                Arg::Bool(edge.dynamic),
            ],
        );
    }
    emit_ext_calls(emitter, facts);
    for eff in &facts.effects {
        emitter.row(
            Rel::Effect,
            &[
                Arg::Str(&facts.id),
                Arg::Str(eff.kind.name()),
                Arg::Str(&eff.detail),
                Arg::Int(eff.line as i64),
            ],
        );
    }
}

fn default_effect_paths() -> &'static EffectPaths {
    static PATHS: OnceLock<EffectPaths> = OnceLock::new();
    PATHS.get_or_init(EffectPaths::default)
}

fn classify_call_effect(call: &CallEvent) -> (Option<EffectKind>, &'static str) {
    if let Some(kind) = default_effect_paths().classify(&call.callee) {
        return (Some(kind), kind.name());
    }
    match call.library {
        Some(LibraryClass::Pure) => (None, "pure"),
        Some(LibraryClass::Effect(kind)) => (Some(kind), kind.name()),
        None if call.dynamic => (Some(EffectKind::Unknown), EffectKind::Unknown.name()),
        None => (None, "unclassified"),
    }
}

fn emit_ext_calls(emitter: &mut Emitter, facts: &FnFacts) {
    for call in &facts.calls {
        let (effect_kind, lib_str) = classify_call_effect(call);
        emitter.row(
            Rel::ExtCall,
            &[
                Arg::Str(&facts.id),
                Arg::Str(&call.callee),
                Arg::Int(call.line as i64),
                Arg::Bool(call.dynamic),
                Arg::Str(lib_str),
            ],
        );
        if let Some(kind) = effect_kind {
            emitter.row(
                Rel::Effect,
                &[
                    Arg::Str(&facts.id),
                    Arg::Str(kind.name()),
                    Arg::Str(&call.callee),
                    Arg::Int(call.line as i64),
                ],
            );
        }
    }
}

fn emit_fn_mutations(emitter: &mut Emitter, facts: &FnFacts) {
    for mut_ev in &facts.mutations {
        emitter.row(
            Rel::Mutation,
            &[
                Arg::Str(&facts.id),
                Arg::Str(&mut_ev.root),
                Arg::Str(&mut_ev.field_path),
                Arg::Int(mut_ev.line as i64),
                Arg::Bool(mut_ev.escapes),
                Arg::Bool(mut_ev.delegated),
            ],
        );
    }
    for ty in &facts.mutated_types {
        emitter.row(Rel::MutatesType, &[Arg::Str(&facts.id), Arg::Str(ty)]);
    }
    for gc in &facts.guard_clauses {
        emitter.row(
            Rel::GuardClause,
            &[
                Arg::Str(&facts.id),
                Arg::Int(gc.line as i64),
                Arg::Int(gc.statements as i64),
            ],
        );
    }
}

fn emit_pdg(emitter: &mut Emitter, fn_id: &str, pdg: &Pdg) {
    for (idx, node) in pdg.nodes.iter().enumerate() {
        let kind = enum_snake_name(&node.kind);
        emitter.row(
            Rel::PdgNode,
            &[
                Arg::Str(fn_id),
                Arg::Int(idx as i64),
                Arg::Str(kind.as_str()),
                Arg::Str(node.callee_id.as_deref().unwrap_or("")),
                Arg::Str(&node.detail),
                Arg::Int(node.line as i64),
            ],
        );
    }

    for edge in &pdg.edges {
        let kind = match edge.kind {
            EdgeKind::Data => "data",
            EdgeKind::Ctrl => "ctrl",
        };
        emitter.row(
            Rel::PdgEdge,
            &[
                Arg::Str(fn_id),
                Arg::Int(edge.from as i64),
                Arg::Int(edge.to as i64),
                Arg::Str(kind),
                Arg::Int(edge.arg_pos as i64),
            ],
        );
    }
}

fn emit_function_cpg(
    emitter: &mut Emitter,
    function: &Function,
    (defs, lines): (&HashMap<&str, &Definition>, &LineTable<'_>),
    layers: EmitLayers,
) {
    let fn_id = defs
        .get(function.definition.as_str())
        .map_or(function.name.as_str(), |d| d.stable_identity.as_str());

    let ctx = FnCtx {
        fn_id,
        defs,
        symbols: function
            .symbols
            .iter()
            .map(|s| (s.id.as_str(), s.name.as_str()))
            .collect(),
        nodes: function
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), (n.span.as_ref(), n.kind)))
            .collect(),
        lines,
    };

    if layers.has(EmitLayers::CPG_CFG) {
        emit_function_nodes(emitter, &ctx, function);
        emit_function_places(emitter, &ctx, function);
    }
    emit_function_refs(emitter, &ctx, function, layers);
}

fn emit_function_nodes(emitter: &mut Emitter, ctx: &FnCtx<'_>, function: &Function) {
    for node in &function.nodes {
        let kind = enum_snake_name(&node.kind);
        emitter.row(
            Rel::CpgNode,
            &[
                Arg::Str(ctx.fn_id),
                Arg::Str(&node.id),
                Arg::Str(kind.as_str()),
                Arg::Str(&node.original_kind),
                Arg::Int(ctx.lines.line_of(node.span.as_ref())),
            ],
        );
    }
}

fn emit_function_places(emitter: &mut Emitter, ctx: &FnCtx<'_>, function: &Function) {
    for place in &function.places {
        let root_name = place
            .root
            .symbol
            .as_deref()
            .and_then(|sid| ctx.symbols.get(sid).copied())
            .or_else(|| {
                place
                    .root
                    .definition
                    .as_deref()
                    .and_then(|did| ctx.defs.get(did).map(|d| d.stable_identity.as_str()))
            })
            .unwrap_or("");
        let path_str = format_place_path(&place.path);
        let access = enum_snake_name(&place.access);
        let mode = enum_snake_name(&place.mode);
        let escapes = match place.escapes {
            Some(true) => 1,
            Some(false) => 0,
            None => -1,
        };
        let line = ctx.lines.line_of(
            ctx.nodes
                .get(place.node.as_str())
                .and_then(|&(span, _)| span),
        );
        emitter.row(
            Rel::PlaceAccess,
            &[
                Arg::Str(ctx.fn_id),
                Arg::Str(&place.node),
                Arg::Str(root_name),
                Arg::Str(&path_str),
                Arg::Str(access.as_str()),
                Arg::Str(mode.as_str()),
                Arg::Int(escapes),
                Arg::Int(line),
            ],
        );
    }
}

fn emit_function_refs(
    emitter: &mut Emitter,
    ctx: &FnCtx<'_>,
    function: &Function,
    layers: EmitLayers,
) {
    let emit_call_ref = layers.has(EmitLayers::CPG_CFG);
    let emit_callbacks = layers.has(EmitLayers::CALLBACKS);
    for r in &function.refs {
        let node_info = ctx.nodes.get(r.node.as_str()).copied();
        let is_call = r.dispatch.is_some()
            || r.calls_back.is_some()
            || node_info.is_some_and(|(_, kind)| kind == NodeKind::Call);
        if !is_call {
            continue;
        }
        let line = ctx.lines.line_of(node_info.and_then(|(span, _)| span));
        let target_str = resolve_ref_target(
            r.selected.as_ref().or(r.target.as_ref()),
            ctx.defs,
            &ctx.symbols,
        );
        if emit_call_ref {
            let disp = r.dispatch.as_ref().map(enum_snake_name);
            let disp_str = disp.as_ref().map_or("none", EnumName::as_str);
            let status = enum_snake_name(&r.status);
            let cb_flag = r.calls_back.as_ref().is_some_and(|cb| cb.value);
            emitter.row(
                Rel::CallRef,
                &[
                    Arg::Str(ctx.fn_id),
                    Arg::Str(&r.node),
                    Arg::Str(target_str),
                    Arg::Str(disp_str),
                    Arg::Str(status.as_str()),
                    Arg::Bool(cb_flag),
                    Arg::Int(line),
                ],
            );
        }
        if emit_callbacks {
            emit_callback_edges(
                emitter,
                ctx,
                target_str,
                r.calls_back.as_ref().zip(Some(line)),
            );
        }
    }
}

fn emit_callback_edges(
    emitter: &mut Emitter,
    ctx: &FnCtx<'_>,
    target: &str,
    callback: Option<(&rstyle_core::cpg::model::CallsBack, i64)>,
) {
    let Some((cb, line)) = callback else {
        return;
    };
    let Some(runs) = cb.runs.as_deref() else {
        return;
    };
    for ran in runs {
        if let Ran::Definition { id } = ran {
            let ran_identity = ctx
                .defs
                .get(id.as_str())
                .map_or(id.as_str(), |d| d.stable_identity.as_str());
            emitter.row(
                Rel::CallbackEdge,
                &[
                    Arg::Str(ctx.fn_id),
                    Arg::Str(target),
                    Arg::Str(ran_identity),
                    Arg::Int(line),
                ],
            );
        }
    }
}

fn resolve_ref_target<'a>(
    target: Option<&'a RefTarget>,
    defs: &HashMap<&str, &'a Definition>,
    symbols: &HashMap<&str, &'a str>,
) -> &'a str {
    let Some(target) = target else {
        return "";
    };
    let id = target.id.as_deref();
    match target.kind {
        TargetKind::Definition => id
            .and_then(|k| defs.get(k).map(|d| d.stable_identity.as_str()))
            .or(id)
            .unwrap_or(""),
        TargetKind::Symbol => id
            .and_then(|k| symbols.get(k).copied())
            .or(id)
            .unwrap_or(""),
        TargetKind::LibraryOperation => target.operation.as_deref().or(id).unwrap_or(""),
        _ => id.unwrap_or(""),
    }
}

fn step_label(step: &Step) -> &str {
    match step {
        Step::Field(f) => f.field.as_str(),
        Step::Index(_) => "[]",
        Step::Deref(_) => "*",
    }
}

fn format_place_path(steps: &[Step]) -> Cow<'_, str> {
    match steps {
        [] => Cow::Borrowed(""),
        [single] => Cow::Borrowed(step_label(single)),
        many => Cow::Owned(many.iter().map(step_label).collect::<Vec<_>>().join(".")),
    }
}

struct EnumName {
    buf: [u8; 64],
    len: usize,
}

impl EnumName {
    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len])
            .unwrap_or("")
            .trim_matches('"')
    }
}

fn enum_snake_name<T: Serialize>(value: &T) -> EnumName {
    let mut buf = [0u8; 64];
    let mut cursor = &mut buf[..];
    let _ = serde_json::to_writer(&mut cursor, value);
    let remaining = cursor.len();
    let len = buf.len() - remaining;
    EnumName { buf, len }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstyle_core::cpg::model::{CallsBack, FieldStep, IndexStep, PlaceRoot};
    use rstyle_core::facts::{EffectEvent, EffectKind, GuardClause};

    fn parse_fixture(name: &str) -> Document {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../rstyle-core/src/cpg/testdata")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn emit_document_rejects_missing_unit_and_handles_missing_file_span() {
        let mut doc = parse_fixture("callables-go.cpg.json");
        doc.unit = None;
        assert!(emit_documents_with_layers(&[doc.clone()], EmitLayers::empty()).is_err());
        assert!(emit_documents(&[doc]).is_err());

        let valid = parse_fixture("callables-go.cpg.json");
        let lines = LineTable::new(valid.unit.as_ref().unwrap());
        let missing = FileSpan {
            file: "missing-file-id".into(),
            start: 0,
            end: 1,
        };
        assert_eq!(lines.line_of(Some(&missing)), 0);
    }

    #[test]
    fn emit_fn_facts_covers_implements_effects_guards_and_no_pdg() {
        let doc = parse_fixture("callables-go.cpg.json");
        let base = rstyle_core::cpg::all_facts(&doc).unwrap().remove(0);
        let facts = FnFacts {
            implements: Some("demo::Iface".into()),
            pdg: None,
            effects: vec![EffectEvent {
                kind: EffectKind::Io,
                detail: "write".into(),
                line: 7,
            }],
            guard_clauses: vec![GuardClause {
                line: 3,
                statements: 2,
            }],
            ..base
        };
        let mut emitter = Emitter::new();
        emit_fn_facts(&mut emitter, &facts, None, EmitLayers::all());
        let emitted = emitter.finish(1, 1);
        assert!(
            emitted.counts.get("implements") == Some(&1)
                && emitted.counts.get("effect").copied().unwrap_or(0) >= 1
                && emitted.counts.get("guard_clause") == Some(&1)
        );
    }

    #[test]
    fn resolve_ref_target_and_place_paths_cover_all_variants() {
        let defs = HashMap::new();
        let symbols = HashMap::new();
        let mk = |kind, id: Option<&str>| RefTarget {
            kind,
            id: id.map(str::to_owned),
            operation: None,
        };
        assert_eq!(
            resolve_ref_target(
                Some(&mk(TargetKind::Definition, Some("d1"))),
                &defs,
                &symbols
            ),
            "d1"
        );
        assert_eq!(
            resolve_ref_target(Some(&mk(TargetKind::Symbol, Some("s1"))), &defs, &symbols),
            "s1"
        );
        assert_eq!(
            resolve_ref_target(
                Some(&mk(TargetKind::LibraryOperation, Some("op1"))),
                &defs,
                &symbols
            ),
            "op1"
        );
        assert_eq!(
            resolve_ref_target(Some(&mk(TargetKind::Field, Some("f1"))), &defs, &symbols),
            "f1"
        );
        assert_eq!(resolve_ref_target(None, &defs, &symbols), "");
        let steps = vec![
            Step::Field(FieldStep {
                field: "a".into(),
                definition: None,
            }),
            Step::Index(IndexStep { index: None }),
        ];
        assert_eq!(format_place_path(&steps), "a.[]");
    }

    #[test]
    fn emit_definition_rooted_place_and_callback_edges() {
        let mut doc = parse_fixture("callables-go.cpg.json");
        let unit = doc.unit.as_mut().unwrap();
        let def_id = unit.definitions[0].id.clone();
        let mut func = unit
            .functions
            .as_ref()
            .unwrap()
            .iter()
            .find(|f| !f.places.is_empty())
            .unwrap()
            .clone();
        func.places[0].root = PlaceRoot {
            symbol: None,
            definition: Some(def_id.clone()),
        };
        let lines = LineTable::new(unit);
        let def_map: HashMap<&str, &Definition> = unit
            .definitions
            .iter()
            .map(|d| (d.id.as_str(), d))
            .collect();
        let ctx = FnCtx {
            fn_id: "demo::f",
            defs: &def_map,
            symbols: HashMap::new(),
            nodes: HashMap::new(),
            lines: &lines,
        };
        let mut emitter = Emitter::new();
        emit_function_places(&mut emitter, &ctx, &func);
        let cb = CallsBack {
            value: true,
            reason: "test".into(),
            runs: Some(vec![
                Ran::Definition { id: def_id },
                Ran::Closure { id: "c1".into() },
            ]),
        };
        emit_callback_edges(&mut emitter, &ctx, "demo::cb", Some((&cb, 9)));
        let emitted = emitter.finish(1, 1);
        assert_eq!(emitted.counts.get("callback_edge"), Some(&1));
    }

    #[test]
    fn classify_call_effect_handles_rust_paths_and_dynamic_unknowns() {
        let mk = |callee: &str, dynamic: bool, library: Option<LibraryClass>| CallEvent {
            callee: callee.into(),
            line: 1,
            dynamic,
            library,
            library_callee: None,
        };
        let io = classify_call_effect(&mk("std::fs::read_to_string", false, None));
        let time = classify_call_effect(&mk("std::time::Instant::now", false, None));
        let dyn_unk = classify_call_effect(&mk("cb", true, None));
        let pure = classify_call_effect(&mk("core::str::len", false, Some(LibraryClass::Pure)));
        let unclass = classify_call_effect(&mk("foo::bar", false, None));
        assert!(
            io == (Some(EffectKind::Io), "io")
                && time == (Some(EffectKind::Time), "time")
                && dyn_unk == (Some(EffectKind::Unknown), "unknown")
                && pure == (None, "pure")
                && unclass == (None, "unclassified")
        );
    }
}
