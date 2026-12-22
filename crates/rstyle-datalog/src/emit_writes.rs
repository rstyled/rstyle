//! Emits `flow_write` (value-storing source writes on the CFG) and `flow_unreliable_sym`
//! (symbols whose stores cannot be judged dead by reaching definitions alone).

use std::collections::{BTreeSet, HashMap, HashSet};

use rstyle_core::cpg::flow::{Derived, Flow, changed_elsewhere, written_late};
use rstyle_core::cpg::model::{
    AccessMode, Definition, Function, Node, NodeKind, Origin, Symbol, Type, TypeKind, Unit,
};

use crate::emit::{Arg, Emitter, LineTable, Rel};

const TYPE_DEPTH: usize = 16;

struct UnitTables<'a> {
    defs: &'a HashMap<&'a str, &'a Definition>,
    types: HashMap<&'a str, &'a Type>,
    lines: &'a LineTable<'a>,
}

impl<'a> UnitTables<'a> {
    fn new(
        unit: &'a Unit,
        defs: &'a HashMap<&'a str, &'a Definition>,
        lines: &'a LineTable<'a>,
    ) -> Self {
        let types = unit.types.iter().map(|t| (t.id.as_str(), t)).collect();
        Self { defs, types, lines }
    }

    fn type_does_more(&self, id: &str, depth: usize) -> bool {
        let Some(ty) = self.types.get(id) else {
            return true;
        };
        let destructor = ty
            .definition
            .as_deref()
            .and_then(|did| self.defs.get(did))
            .is_some_and(|def| def.destructor);
        destructor
            || matches!(ty.kind, TypeKind::Opaque | TypeKind::Parameter)
            || (depth > 0
                && ty
                    .arguments
                    .iter()
                    .flatten()
                    .any(|arg| self.type_does_more(arg, depth - 1)))
    }
}

pub(crate) fn emit_unit_writes(
    emitter: &mut Emitter,
    unit: &Unit,
    flows_by_fn: &HashMap<&str, &Derived>,
    (defs, lines): (&HashMap<&str, &Definition>, &LineTable<'_>),
) {
    let tables = UnitTables::new(unit, defs, lines);
    for function in unit.functions.as_deref().unwrap_or_default() {
        let fn_id = tables
            .defs
            .get(function.definition.as_str())
            .map_or(function.name.as_str(), |d| d.stable_identity.as_str());
        let Some(flow) = flows_by_fn.get(function.id.as_str()).copied() else {
            continue;
        };
        emit_function_writes(emitter, fn_id, (function, flow), &tables);
    }
}

struct FnLookup<'a> {
    nodes: HashMap<&'a str, &'a Node>,
    parents: HashMap<&'a str, &'a Node>,
    symbols: HashMap<&'a str, &'a str>,
}

impl<'a> FnLookup<'a> {
    fn new(function: &'a Function) -> Self {
        Self {
            nodes: function.nodes.iter().map(|n| (n.id.as_str(), n)).collect(),
            parents: parent_map(function),
            symbols: function
                .symbols
                .iter()
                .map(|s| (s.id.as_str(), s.name.as_str()))
                .collect(),
        }
    }
}

fn emit_function_writes(
    emitter: &mut Emitter,
    fn_id: &str,
    (function, derived): (&Function, &Derived),
    tables: &UnitTables<'_>,
) {
    if !function
        .accesses
        .iter()
        .any(|a| a.mode == AccessMode::Write)
    {
        return;
    }
    let lookup = FnLookup::new(function);
    for (flow, derived) in flows(function, derived) {
        emit_flow_writes(
            emitter,
            fn_id,
            (function, &flow, derived),
            (&lookup, tables),
        );
    }
}

/// Each flow of a function with what core derived of it, as core reads their stores: the
/// function's own, then that of each closure the function records a flow of.
fn flows<'f, 'd>(
    function: &'f Function,
    derived: &'d Derived,
) -> impl Iterator<Item = (Flow<'f>, &'d Derived)> {
    let own = Flow::of(function).map(|flow| (flow, derived));
    let closures = derived.closures.iter().filter_map(move |(node, closure)| {
        let recorded = function.cfg.closures.iter().find(|it| it.node == *node)?;
        Some((Flow::of_closure(recorded)?, closure))
    });
    own.into_iter().chain(closures)
}

fn emit_flow_writes<'f>(
    emitter: &mut Emitter,
    fn_id: &str,
    (function, flow, derived): (&'f Function, &Flow<'f>, &Derived),
    (lookup, tables): (&FnLookup<'_>, &UnitTables<'_>),
) {
    let vertices: HashSet<&str> = derived.dominators.keys().map(String::as_str).collect();
    let mut written_syms: HashSet<&str> = HashSet::new();
    for access in &function.accesses {
        if access.mode != AccessMode::Write || !vertices.contains(access.node.as_str()) {
            continue;
        }
        let Some(&node) = lookup.nodes.get(access.node.as_str()) else {
            continue;
        };
        if node.provenance.origin != Origin::Source
            || !stores_a_value(node, &lookup.parents, &lookup.nodes)
        {
            continue;
        }
        written_syms.insert(access.symbol.as_str());
        let sym_name = lookup
            .symbols
            .get(access.symbol.as_str())
            .copied()
            .unwrap_or("");
        let line = tables.lines.line_of(node.span.as_ref());
        emitter.row(
            Rel::FlowWrite,
            &[
                Arg::Str(fn_id),
                Arg::Str(&access.node),
                Arg::Str(&access.symbol),
                Arg::Str(sym_name),
                Arg::Int(line),
            ],
        );
    }
    if !written_syms.is_empty() {
        for sym in unreliable_symbols((function, flow), &vertices, tables) {
            if written_syms.contains(sym) {
                emitter.row(Rel::FlowUnreliableSym, &[Arg::Str(fn_id), Arg::Str(sym)]);
            }
        }
    }
}

/// Symbols core's dead-store rule doesn't judge by the flow: what core says something other than
/// the name changes, or lazy code writes where its value is consumed, which no edge shows; what a
/// closure captures; what's read off the flow; and what isn't stored for its value.
fn unreliable_symbols<'f>(
    (function, flow): (&'f Function, &Flow<'f>),
    vertices: &HashSet<&str>,
    tables: &UnitTables<'_>,
) -> BTreeSet<&'f str> {
    let mut out = &changed_elsewhere(function, flow) | &written_late(function, flow);
    let sig = signature_symbols(function);
    for node in &function.nodes {
        for cap in node.captures.iter().flatten() {
            out.insert(cap.symbol.as_str());
        }
    }
    for access in &function.accesses {
        if access.mode != AccessMode::Write && !vertices.contains(access.node.as_str()) {
            out.insert(access.symbol.as_str());
        }
    }
    for sym in &function.symbols {
        if symbol_unreliable(sym, &sig, tables) {
            out.insert(sym.id.as_str());
        }
    }
    out
}

fn symbol_unreliable(sym: &Symbol, sig: &HashSet<&str>, tables: &UnitTables<'_>) -> bool {
    sym.name.starts_with('_')
        || (sym.node.is_none() && !sig.contains(sym.id.as_str()))
        || sym
            .ty
            .as_deref()
            .is_none_or(|ty| tables.type_does_more(ty, TYPE_DEPTH))
}

fn signature_symbols(function: &Function) -> HashSet<&str> {
    function
        .signature
        .parameters
        .iter()
        .map(|p| p.symbol.as_str())
        .chain(
            function
                .signature
                .receiver
                .iter()
                .map(|r| r.symbol.as_str()),
        )
        .collect()
}

fn parent_map(function: &Function) -> HashMap<&str, &Node> {
    let mut parents = HashMap::new();
    for node in &function.nodes {
        for child in &node.children {
            parents.insert(child.as_str(), node);
        }
    }
    parents
}

fn stores_a_value(
    node: &Node,
    parents: &HashMap<&str, &Node>,
    nodes: &HashMap<&str, &Node>,
) -> bool {
    let mut at = node;
    while let Some(&parent) = parents.get(at.id.as_str()) {
        match parent.kind {
            NodeKind::Assignment | NodeKind::DestructuringAssignment => {
                return parent.provenance.origin == Origin::Source
                    && parent.children.first() == Some(&at.id);
            }
            NodeKind::LocalDeclaration => {
                return parent.provenance.origin == Origin::Source
                    && computed_initializer(parent, nodes);
            }
            NodeKind::Tuple
            | NodeKind::Array
            | NodeKind::RecordConstruction
            | NodeKind::PatternTuple
            | NodeKind::PatternConstructor
            | NodeKind::PatternSequence
            | NodeKind::PatternAlias => at = parent,
            _ => return false,
        }
    }
    false
}

fn computed_initializer(decl: &Node, nodes: &HashMap<&str, &Node>) -> bool {
    decl.children
        .iter()
        .skip(1)
        .filter_map(|id| nodes.get(id.as_str()).copied())
        .find(|child| child.kind != NodeKind::TypeAnnotation)
        .is_some_and(|value| value.kind != NodeKind::Literal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cell, CpgEngine, DEAD_STORE_DL};
    use rstyle_core::cpg::defects::Examined;
    use rstyle_core::cpg::model::{Access, Cfg, CfgEdge, Document, Ref};
    use rstyle_core::cpg::records::{Demand, Record, records};

    const DEMAND: Demand = Demand {
        graphs: false,
        bounds: false,
        values: false,
        flow: true,
        defects: true,
    };

    fn parse_fixture(name: &str) -> Document {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../rstyle-core/src/cpg/testdata")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn unit_writes_and_helpers_handle_missing_entries() {
        let doc = parse_fixture("errors-go.cpg.json");
        let unit = doc.unit.as_ref().unwrap();
        let defs: HashMap<&str, &Definition> = unit
            .definitions
            .iter()
            .map(|d| (d.id.as_str(), d))
            .collect();
        let lines = LineTable::new(unit);
        let tables = UnitTables::new(unit, &defs, &lines);
        assert!(tables.type_does_more("missing-type-id", 2));

        let mut emitter = Emitter::new();
        emit_unit_writes(&mut emitter, unit, &HashMap::new(), (&defs, &lines));

        let mut func = unit.functions.as_ref().unwrap()[0].clone();
        func.accesses.push(Access {
            node: "missing-node".into(),
            symbol: "sym".into(),
            mode: AccessMode::Write,
        });
        let flow: Derived = serde_json::from_value(serde_json::json!({
            "standing": "known",
            "dominators": { "missing-node": "missing-node" },
            "post_dominators": {},
            "control": [],
            "execution": [],
            "loops": {}
        }))
        .unwrap();
        emit_function_writes(&mut emitter, "demo::f", (&func, &flow), &tables);
        assert_eq!(emitter.finish(1, 1).total_facts, 0);
        assert!(!stores_a_value(
            &func.nodes[0],
            &HashMap::new(),
            &HashMap::new()
        ));
    }

    #[test]
    fn desugared_declarations_do_not_store_values() {
        let desugared_decl: Node = serde_json::from_value(serde_json::json!({
            "id": "decl", "kind": "local_declaration", "original_kind": "stmt_let",
            "children": ["pat", "init"], "provenance": { "origin": "desugaring" }
        }))
        .unwrap();
        let pat: Node = serde_json::from_value(serde_json::json!({
            "id": "pat", "kind": "pattern_binding", "original_kind": "pat_binding",
            "children": [], "provenance": { "origin": "source" }
        }))
        .unwrap();
        let init: Node = serde_json::from_value(serde_json::json!({
            "id": "init", "kind": "identifier", "original_kind": "expr_path",
            "children": [], "provenance": { "origin": "source" }
        }))
        .unwrap();
        let nodes_map = HashMap::from([("decl", &desugared_decl), ("pat", &pat), ("init", &init)]);
        let parents_map = HashMap::from([("pat", &desugared_decl)]);
        assert!(!stores_a_value(&pat, &parents_map, &nodes_map));
    }

    /// `stored` from `testdata/comprehensions.py`, its generator rebinding the parameter as it
    /// runs: `pending = (xs := x for x in xs)`. The flow places that write where the generator is
    /// written, where nothing after it reads `xs`, though it runs where `sum` drains the generator.
    fn generator_walrus() -> Document {
        let document = parse_fixture("comprehensions-py.cpg.json");
        let unit = document.unit.as_ref().unwrap();
        let functions = unit.functions.iter().flatten();
        let functions = functions.map(|f| match f.name.as_str() {
            "stored" => rebound(f),
            _ => f.clone(),
        });
        let functions = Some(functions.collect());
        let unit = Some(Unit {
            functions,
            ..unit.clone()
        });
        Document { unit, ..document }
    }

    /// A node of the source that `stored`'s generator element is written at.
    fn element_node(id: &str, kind: &str, children: &[&str]) -> Node {
        serde_json::from_value(serde_json::json!({
            "id": id, "kind": kind, "original_kind": kind, "children": children,
            "type": "t3", // Both nodes take the type of the element expression f6.n3.
            "provenance": { "origin": "source" },
            "span": { "file": "file:comprehensions.py", "start": 865, "end": 866 }
        }))
        .unwrap()
    }

    /// `stored`, its generator's element `xs := x`: `x` is read, then the target written, then
    /// the assignment runs.
    fn rebound(stored: &Function) -> Function {
        let element = |it: &Node| match it.id.as_str() {
            "f6.n4" => Node {
                children: vec!["f6.walrus".into()],
                ..it.clone()
            },
            _ => it.clone(),
        };
        let walrus = [
            element_node("f6.target", "identifier", &[]),
            element_node("f6.walrus", "assignment", &["f6.target", "f6.n3"]),
        ];
        let write = Access {
            node: "f6.target".into(),
            symbol: "f6.s0".into(),
            mode: AccessMode::Write,
        };
        let names: Ref = serde_json::from_value(serde_json::json!({
            "node": "f6.target", "status": "resolved", "target": { "kind": "symbol", "id": "f6.s0" }
        }))
        .unwrap();
        let step = |it: &CfgEdge| match it.source.as_str() {
            "f6.n3" => CfgEdge {
                target: "f6.target".into(),
                ..it.clone()
            },
            _ => it.clone(),
        };
        let steps: Vec<CfgEdge> = serde_json::from_value(serde_json::json!([
            { "id": "f6.e3a", "source": "f6.target", "target": "f6.walrus", "kind": "normal" },
            { "id": "f6.e3b", "source": "f6.walrus", "target": "f6.n4", "kind": "normal" }
        ]))
        .unwrap();
        let edges = stored.cfg.edges.iter().map(step).chain(steps).collect();
        Function {
            nodes: stored.nodes.iter().map(element).chain(walrus).collect(),
            accesses: stored.accesses.iter().cloned().chain([write]).collect(),
            refs: stored.refs.iter().cloned().chain([names]).collect(),
            cfg: Cfg {
                edges,
                ..stored.cfg.clone()
            },
            ..stored.clone()
        }
    }

    fn record<'r>(records: &'r [Record], function: &Function) -> &'r Record {
        records.iter().find(|r| r.function == function.id).unwrap()
    }

    /// A binding a generator writes is written where the generator runs, not where the flow places
    /// the write, so neither core's rule nor the datalog one judges its stores: the walrus's store
    /// is dead to neither. Only that binding is set aside: `pending`'s store is still judged.
    #[test]
    fn a_binding_a_generator_writes_is_unreliable_as_core_says() {
        let document = generator_walrus();
        let records = records(&document, DEMAND).unwrap();
        let functions = document.unit.as_ref().unwrap().functions.as_deref();
        let stored = functions.unwrap().iter().find(|f| f.name == "stored");
        let examined = &record(&records, stored.unwrap()).defects;
        let core_keeps = matches!(examined, Some(Examined::Read { defects, .. })
            if defects.iter().all(|defect| defect.rule != "dead_store"));

        let engine = CpgEngine::from_documents(&[document]).unwrap();
        let rows = |query: &str| engine.run(query).unwrap().tables.remove(0).rows;
        let column = |query: &str| -> BTreeSet<Cell> {
            rows(query)
                .into_iter()
                .map(|mut row| row.swap_remove(1))
                .collect()
        };
        let written = column("flow_write(Fn, Node, Sym, Name, Line)");
        let unreliable = column("flow_unreliable_sym(Fn, Sym)");
        assert!(core_keeps && written.contains(&Cell::Str("f6.target".into())));
        assert_eq!(unreliable, BTreeSet::from([Cell::Str("f6.s0".into())]));
        assert!(rows(DEAD_STORE_DL).is_empty());
    }

    /// Each closure core derived the same of is read with the flow the function records for it;
    /// one the function records no flow of is left out, as core reads no stores there.
    #[test]
    fn each_closure_is_read_with_the_flow_the_function_records() {
        let document = parse_fixture("callables-go.cpg.json");
        let records = records(&document, DEMAND).unwrap();
        let functions = document.unit.as_ref().unwrap().functions.as_deref();
        let function = functions
            .unwrap()
            .iter()
            .find(|f| !f.cfg.closures.is_empty());
        let function = function.unwrap();
        let mut derived = record(&records, function).flow.clone().unwrap();
        let read = flows(function, &derived).count();
        let closures = derived.closures.len();
        let unrecorded = derived.clone();
        derived.closures.insert("unrecorded".into(), unrecorded);
        assert!(closures > 0 && read == 1 + closures);
        assert_eq!(flows(function, &derived).count(), read);
    }
}
