//! Emits `flow_write` (value-storing source writes on the CFG) and `flow_unreliable_sym`
//! (symbols whose stores cannot be judged dead by reaching definitions alone).

use std::collections::{BTreeSet, HashMap, HashSet};

use rstyle_core::cpg::flow::{Derived, whole_updates};
use rstyle_core::cpg::model::{
    AccessMode, Definition, Function, Node, NodeKind, Origin, PlaceMode, Symbol, Type, TypeKind,
    Unit,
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
    (function, flow): (&Function, &Derived),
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
    emit_flow_writes(emitter, fn_id, (function, flow), (&lookup, tables));
}

fn emit_flow_writes(
    emitter: &mut Emitter,
    fn_id: &str,
    (function, flow): (&Function, &Derived),
    (lookup, tables): (&FnLookup<'_>, &UnitTables<'_>),
) {
    let vertices: HashSet<&str> = flow.dominators.keys().map(String::as_str).collect();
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
        for sym in unreliable_symbols(function, &vertices, tables) {
            if written_syms.contains(sym) {
                emitter.row(Rel::FlowUnreliableSym, &[Arg::Str(fn_id), Arg::Str(sym)]);
            }
        }
    }
    for closure in flow.closures.values() {
        emit_flow_writes(emitter, fn_id, (function, closure), (lookup, tables));
    }
}

fn unreliable_symbols<'f>(
    function: &'f Function,
    vertices: &HashSet<&str>,
    tables: &UnitTables<'_>,
) -> BTreeSet<&'f str> {
    let mut out = changed_elsewhere(function, vertices);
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

fn changed_elsewhere<'f>(function: &'f Function, vertices: &HashSet<&str>) -> BTreeSet<&'f str> {
    let strong = whole_updates(function);
    let written: HashSet<&str> = function
        .nodes
        .iter()
        .filter(|n| n.provenance.origin != Origin::Desugaring && vertices.contains(n.id.as_str()))
        .map(|n| n.id.as_str())
        .collect();
    let borrowed = function
        .places
        .iter()
        .filter(|p| matches!(p.mode, PlaceMode::Exclusive | PlaceMode::Raw))
        .filter(|p| written.contains(p.node.as_str()))
        .filter_map(|p| p.root.symbol.as_deref());
    let kept = function
        .accesses
        .iter()
        .filter(|a| a.mode == AccessMode::ReadWrite && written.contains(a.node.as_str()))
        .filter(|a| !strong.contains(a.node.as_str()))
        .map(|a| a.symbol.as_str());
    borrowed.chain(kept).collect()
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
    use rstyle_core::cpg::model::{Access, Document};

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
        let missing_ty = tables.type_does_more("missing-type-id", 2);

        let mut emitter = Emitter::new();
        emit_unit_writes(&mut emitter, unit, &HashMap::new(), (&defs, &lines));

        let mut func = unit.functions.as_ref().unwrap()[0].clone();
        func.accesses.push(Access {
            node: "missing-node".into(),
            symbol: "sym".into(),
            mode: AccessMode::Write,
        });
        let mut flow: Derived = serde_json::from_value(serde_json::json!({
            "standing": "known",
            "dominators": { "missing-node": "missing-node" },
            "post_dominators": {},
            "control": [],
            "execution": [],
            "loops": {}
        }))
        .unwrap();
        emit_function_writes(&mut emitter, "demo::f", (&func, &flow), &tables);

        flow.dominators.clear();
        let root_not_store = !stores_a_value(&func.nodes[0], &HashMap::new(), &HashMap::new());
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
        let desugared_not_store = !stores_a_value(&pat, &parents_map, &nodes_map);
        assert!(missing_ty && root_not_store && desugared_not_store);
    }
}
