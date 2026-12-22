//! Unary predicates whose truth follows from a stable formal or a constant.
//! Omit the predicate when the CPG cannot establish the binding or its domain.

use std::collections::{BTreeSet, HashMap, HashSet};

use rstyle_core::cpg::model::{
    AccessMode, Cfg, Definition, Function, Node, NodeKind, PlaceMode, RefStatus, Step, TargetKind,
    Type, TypeKind, Unit,
};
use rstyle_core::cpg::tree::{Body, Tables};

use crate::emit::{Arg, EmitLayers, Emitter, Rel};
use crate::emit_cfg::graphs;
use crate::emit_syntax::condition;

mod bindings;

// A stable identity can occur in several input documents. Never combine
// constraints from one revision with a control graph from another.
#[derive(Default)]
pub(crate) struct Index<'a> {
    owners: HashMap<&'a str, Snapshot<'a>>,
    bindings: bindings::Index<'a>,
}

#[derive(PartialEq, Eq)]
struct Snapshot<'a> {
    cfg: &'a Cfg,
    tests: Vec<(&'a str, Predicate<'a>)>,
}

impl<'a> Index<'a> {
    pub fn emit_layers(
        &mut self,
        emitter: &mut Emitter,
        (unit, tables): (&'a Unit, &Tables<'a>),
        layers: EmitLayers,
    ) -> Result<(), String> {
        if layers.has(EmitLayers::PATH_BINDINGS) {
            self.bindings.emit(emitter, unit, tables)?;
        }
        if layers.has(EmitLayers::PATH_TESTS) {
            self.emit(emitter, unit, tables)?;
        }
        Ok(())
    }

    fn emit(
        &mut self,
        emitter: &mut Emitter,
        unit: &'a Unit,
        tables: &Tables<'a>,
    ) -> Result<(), String> {
        use std::collections::hash_map::Entry;
        for function in unit.functions.iter().flatten() {
            let owner = tables
                .definition(&function.definition)?
                .stable_identity
                .as_str();
            let snapshot = Snapshot::new(function, tables)?;
            for (source, test) in &snapshot.tests {
                test.emit(emitter, owner, source);
            }
            match self.owners.entry(owner) {
                Entry::Occupied(previous) => {
                    if *previous.get() != snapshot {
                        emitter.row(Rel::PathConflict, &[Arg::Str(owner)]);
                    }
                }
                Entry::Vacant(slot) => {
                    slot.insert(snapshot);
                }
            }
        }
        Ok(())
    }
}

impl<'a> Snapshot<'a> {
    fn new(function: &'a Function, tables: &Tables<'a>) -> Result<Self, String> {
        let cfg = &function.cfg;
        let branches: BTreeSet<_> = graphs(cfg)
            .flat_map(|graph| graph.edges)
            .filter(|edge| matches!(edge.kind.as_str(), "true" | "false"))
            .map(|edge| edge.source.as_str())
            .collect();
        let mut tests = Vec::new();
        if !branches.is_empty() {
            let inputs = Tests::new(function, tables)?;
            for branch in branches {
                if let Some(test) = inputs.predicate(branch) {
                    tests.push((branch, test));
                }
            }
        }
        Ok(Self { cfg, tests })
    }
}

type Reads<'a> = HashMap<&'a str, (&'a str, &'a str)>;

// Writes to the pointee preserve the pointer's nullness. Require an
// explicit dereference before excluding a write from rebinding checks.
fn unstable(function: &Function) -> HashSet<&str> {
    let mut projected = HashSet::new();
    let mut changed = HashSet::new();
    for place in &function.places {
        if let Some(symbol) = place.root.symbol.as_deref() {
            if matches!(place.path.first(), Some(Step::Deref(d)) if d.deref) {
                projected.insert((place.node.as_str(), symbol));
            } else if place.access != AccessMode::Read || place.mode != PlaceMode::Value {
                changed.insert(symbol);
            }
        }
    }
    let mut borrowed = HashSet::new();
    for node in &function.nodes {
        if node.kind == NodeKind::Reference {
            borrowed.extend(&node.children);
        }
        if node.adjustments.as_ref().is_some_and(|a| !a.is_empty()) {
            borrowed.insert(&node.id);
        }
    }
    for a in &function.accesses {
        if borrowed.contains(&a.node)
            || (a.mode != AccessMode::Read
                && !projected.contains(&(a.node.as_str(), a.symbol.as_str())))
        {
            changed.insert(a.symbol.as_str());
        }
    }
    changed
}

fn formals(function: &Function) -> impl Iterator<Item = (&str, &str)> {
    let sig = &function.signature;
    let receiver = sig.receiver.iter().map(|p| (&p.symbol, &p.ty));
    let parameters = sig.parameters.iter().map(|p| (&p.symbol, &p.ty));
    receiver
        .chain(parameters)
        .filter(|(sym, _)| !sym.is_empty())
        .map(|(sym, ty)| (sym.as_str(), ty.as_str()))
}

fn stable_reads(function: &Function) -> Reads<'_> {
    let mut changed = unstable(function);
    let captures = function
        .nodes
        .iter()
        .flat_map(|node| node.captures.iter().flatten());
    changed.extend(
        captures
            .filter(|c| !matches!(c.mode.as_str(), "shared" | "value"))
            .map(|c| c.symbol.as_str()),
    );
    let types: HashMap<_, _> = formals(function)
        .filter(|(sym, _)| !changed.contains(sym))
        .collect();
    function
        .accesses
        .iter()
        .filter_map(|a| {
            let &ty = types.get(a.symbol.as_str())?;
            (a.mode == AccessMode::Read).then_some((a.node.as_str(), (a.symbol.as_str(), ty)))
        })
        .collect()
}

struct Tests<'a, 'f> {
    body: Body<'f>,
    reads: Reads<'f>,
    tables: &'a Tables<'f>,
}

#[derive(PartialEq, Eq)]
struct Predicate<'a> {
    symbol: &'a str,
    op: &'static str,
    value: i128,
    range: (i128, i128),
}

impl Predicate<'_> {
    fn emit(&self, emitter: &mut Emitter, owner: &str, branch: &str) {
        emitter.row(
            Rel::PathTest,
            &[
                Arg::Str(owner),
                Arg::Str(branch),
                Arg::Str(self.symbol),
                Arg::Str(self.op),
                Arg::Str(&self.value.to_string()),
                Arg::Str(&self.range.0.to_string()),
                Arg::Str(&self.range.1.to_string()),
            ],
        );
    }
}

impl<'a, 'f> Tests<'a, 'f> {
    fn new(function: &'f Function, tables: &'a Tables<'f>) -> Result<Self, String> {
        Ok(Self {
            body: Body::new(function)?,
            reads: stable_reads(function),
            tables,
        })
    }

    fn strip_not(&self, mut node: &'f Node) -> Option<(&'f Node, bool)> {
        let mut negated = false;
        for _ in 0..self.body.function.nodes.len() {
            if !self.builtin(node)
                || node.operator.as_deref() != Some("not")
                || node.children.len() != 1
            {
                break;
            }
            negated = !negated;
            node = self.body.child(node, 0).ok()?;
        }
        Some((node, negated))
    }

    fn predicate(&self, source: &str) -> Option<Predicate<'f>> {
        let source = self.body.node(source).ok()?;
        let (node, negated) = self.strip_not(self.body.node(condition(source)).ok()?)?;
        if self.builtin(node) {
            let [a, b] = node.children.as_slice() else {
                return None;
            };
            let (left, right) = (self.body.node(a).ok()?, self.body.node(b).ok()?);
            let op = node.operator.as_deref()?;
            return self
                .comparison(left, right, comparison(op, false, negated)?)
                .or_else(|| self.comparison(right, left, comparison(op, true, negated)?));
        }
        let (symbol, range) = if let Some((sym, ty)) = self.read(node) {
            (ty.kind == TypeKind::Bool).then_some((sym, (0, 1)))?
        } else {
            let value = i128::from(self.boolean(node)?);
            ("", (value, value))
        };
        Some(Predicate {
            symbol,
            op: if negated { "ne" } else { "eq" },
            value: 1,
            range,
        })
    }

    fn builtin(&self, node: &Node) -> bool {
        node.kind == NodeKind::Operator && self.body.reference(&node.id).is_none()
    }

    fn read(&self, node: &Node) -> Option<(&'f str, &'f Type)> {
        let &(symbol, ty) = self.reads.get(node.id.as_str())?;
        if node.kind != NodeKind::Identifier || node.ty.as_deref().is_some_and(|id| id != ty) {
            return None;
        }
        if let Some(reference) = self.body.reference(&node.id) {
            let target = reference.target.as_ref()?;
            if reference.status != RefStatus::Resolved
                || target.kind != TargetKind::Symbol
                || target.id.as_deref() != Some(symbol)
            {
                return None;
            }
        }
        Some((symbol, self.tables.ty(ty).ok()?))
    }

    fn comparison(&self, input: &Node, literal: &Node, op: &'static str) -> Option<Predicate<'f>> {
        let (symbol, ty) = self.read(input)?;
        let (value, range) = match ty.kind {
            TypeKind::Integer => (self.integer(literal)?, bounds(ty)?),
            TypeKind::Bool => (i128::from(self.boolean(literal)?), (0, 1)),
            _ if nullable(ty)
                && matches!(op, "eq" | "ne")
                && self.tables.nil_constant(self.definition(literal)?) =>
            {
                (0, (0, 1))
            }
            _ => return None,
        };
        (range.0..=range.1).contains(&value).then_some(Predicate {
            symbol,
            op,
            value,
            range,
        })
    }

    fn definition(&self, node: &Node) -> Option<&'f Definition> {
        let reference = self.body.reference(&node.id)?;
        let target = reference.target.as_ref()?;
        if node.kind != NodeKind::Identifier
            || reference.status != RefStatus::Resolved
            || target.kind != TargetKind::Definition
        {
            return None;
        }
        self.tables.named_definition(target.id.as_deref())
    }

    fn boolean(&self, node: &Node) -> Option<bool> {
        if node.kind == NodeKind::Literal {
            return literal(node, "bool")?.parse().ok();
        }
        self.tables.boolean_constant(self.definition(node)?)
    }

    fn integer(&self, node: &Node) -> Option<i128> {
        if self.builtin(node) && node.operator.as_deref() == Some("neg") && node.children.len() == 1
        {
            let operand = self.body.child(node, 0).ok()?;
            return literal(operand, "integer")?
                .parse::<i128>()
                .ok()?
                .checked_neg();
        }
        literal(node, "integer")?.parse().ok()
    }
}

fn literal<'a>(node: &'a Node, kind: &str) -> Option<&'a str> {
    let value = node.value.as_ref()?;
    (node.kind == NodeKind::Literal && value.kind == kind).then_some(value.value.as_deref()?)
}

fn nullable(ty: &Type) -> bool {
    matches!(
        ty.kind,
        TypeKind::Pointer
            | TypeKind::Reference
            | TypeKind::Interface
            | TypeKind::Map
            | TypeKind::Function
    ) || (ty.kind == TypeKind::Sequence && ty.fixed == Some(false))
}

fn bounds(ty: &Type) -> Option<(i128, i128)> {
    let bits = ty.bits.filter(|n| matches!(n, 8 | 16 | 32 | 64))?;
    let signed = ty.signed?;
    let end = 1_i128 << (bits - u32::from(signed));
    Some((if signed { -end } else { 0 }, end - 1))
}

fn comparison(op: &str, reversed: bool, negated: bool) -> Option<&'static str> {
    let (forward, reverse) = match op {
        "eq" => (("eq", "ne"), ("eq", "ne")),
        "ne" => (("ne", "eq"), ("ne", "eq")),
        "lt" => (("lt", "ge"), ("gt", "le")),
        "le" => (("le", "gt"), ("ge", "lt")),
        "gt" => (("gt", "le"), ("lt", "ge")),
        "ge" => (("ge", "lt"), ("le", "gt")),
        _ => return None,
    };
    let (normal, inverse) = if reversed { reverse } else { forward };
    Some(if negated { inverse } else { normal })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstyle_core::cpg::model::Document;
    use serde_json::json;

    pub(super) fn fixture(name: &str) -> (Document, Function) {
        let doc: Document =
            serde_json::from_str(include_str!("../tests/data/summary-go.cpg.json")).unwrap();
        let unit = doc.unit.as_ref().unwrap();
        let function = unit
            .functions
            .iter()
            .flatten()
            .find(|f| f.name == name)
            .unwrap()
            .clone();
        (doc, function)
    }

    fn test<'a>(doc: &'a Document, function: &'a Function, node: usize) -> Option<Predicate<'a>> {
        let tables = Tables::for_producer(doc.unit.as_ref().unwrap(), &doc.producer).unwrap();
        let tests = Tests::new(function, &tables).unwrap();
        tests.predicate(&function.nodes[node].id)
    }

    #[test]
    fn only_non_fixed_sequences_can_be_nil() {
        let mut ty: Type = serde_json::from_value(json!({
            "id":"s", "kind":"sequence", "spelling":"[]byte", "fixed":false
        }))
        .unwrap();
        assert!(nullable(&ty));
        ty.fixed = Some(true);
        assert!(!nullable(&ty));
        ty.fixed = None;
        assert!(!nullable(&ty));
    }

    #[test]
    fn null_requires_a_registered_standard_constant() {
        let (mut doc, f) = fixture("Write");
        assert_eq!(test(&doc, &f, 2).unwrap().value, 0);
        doc.producer.version = "unregistered".into();
        assert!(test(&doc, &f, 2).is_none());
    }

    #[test]
    fn a_formal_access_can_stand_alone_without_a_symbol_reference() {
        let (doc, mut f) = fixture("Maybe");
        f.refs.remove(0);
        assert_eq!(test(&doc, &f, 1).unwrap().symbol, "f44961c42.s1");
    }

    #[test]
    fn an_unrelated_place_without_a_symbol_does_not_rebind_the_pointer() {
        let (doc, mut f) = fixture("Write");
        let mut other = f.places[0].clone();
        other.root.symbol = None;
        f.places.push(other);
        assert_eq!(test(&doc, &f, 2).unwrap().value, 0);
    }

    #[test]
    fn mismatched_references_and_types_are_not_formal_reads() {
        let (doc, mut f) = fixture("Maybe");
        f.refs[0].status = RefStatus::Unresolved;
        assert!(test(&doc, &f, 1).is_none());
        f.refs[0].status = RefStatus::Resolved;
        f.nodes[0].ty = f.nodes[8].ty.clone();
        assert!(test(&doc, &f, 1).is_none());
    }

    #[test]
    fn borrowing_or_adjusting_the_parameter_invalidates_the_test() {
        let (doc, mut f) = fixture("Outer");
        f.nodes[0].adjustments = Some(serde_json::from_value(json!([{"kind":"autoref"}])).unwrap());
        assert!(test(&doc, &f, 0).is_none());
        f.nodes[5].kind = NodeKind::Reference;
        assert!(test(&doc, &f, 2).is_none());
    }

    #[test]
    fn unknown_operators_and_overloads_cannot_prune() {
        let (doc, mut f) = fixture("Maybe");
        f.nodes[1].operator = Some("neg".into());
        assert!(test(&doc, &f, 1).is_none());
        f.nodes[1].operator = Some("not".into());
        f.refs[1].node = f.nodes[1].id.clone();
        assert!(test(&doc, &f, 1).is_none());
    }

    #[test]
    fn primitive_boolean_literals_work_alone_or_in_comparisons() {
        let (doc, mut f) = fixture("Outer");
        let flag = &mut f.nodes[3];
        flag.value = Some(serde_json::from_value(json!({"kind":"bool","value":"false"})).unwrap());
        assert_eq!(test(&doc, &f, 3).unwrap().range, (0, 0));
        let tables = Tables::for_producer(doc.unit.as_ref().unwrap(), &doc.producer).unwrap();
        let tests = Tests::new(&f, &tables).unwrap();
        let cmp = tests.comparison(&f.nodes[2], &f.nodes[3], "ne").unwrap();
        assert_eq!((cmp.range, cmp.value), ((0, 1), 0));
    }

    #[test]
    fn negative_literals_keep_the_signed_bound() {
        let (doc, mut f) = fixture("Outer");
        f.nodes[5] = Node {
            kind: NodeKind::Operator,
            operator: Some("neg".into()),
            children: vec![f.nodes[3].id.clone()],
            ..f.nodes[5].clone()
        };
        f.refs.retain(|r| r.node != f.nodes[5].id);
        f.nodes[3].value.as_mut().unwrap().value = Some("23".into());
        let tables = Tables::for_producer(doc.unit.as_ref().unwrap(), &doc.producer).unwrap();
        let tests = Tests::new(&f, &tables).unwrap();
        let cmp = tests.comparison(&f.nodes[4], &f.nodes[5], "gt").unwrap();
        assert_eq!(cmp.value, -23);
        assert_eq!(cmp.range, (i128::from(i64::MIN), i128::from(i64::MAX)));
        check_unrepresentable_integer(f, &tables);
    }

    fn check_unrepresentable_integer(mut f: Function, tables: &Tables<'_>) {
        f.nodes[3].value.as_mut().unwrap().value = Some(u128::MAX.to_string());
        let tests = Tests::new(&f, tables).unwrap();
        assert!(tests.integer(&f.nodes[5]).is_none());
    }

    #[test]
    fn unsigned_and_unbounded_integers_do_not_inherit_signed_limits() {
        let unsigned: Type = serde_json::from_value(json!({
            "id":"byte", "kind":"integer", "spelling":"u64", "signed":false, "bits":64
        }))
        .unwrap();
        assert_eq!(bounds(&unsigned), Some((0, i128::from(u64::MAX))));
        assert_eq!(
            bounds(&Type {
                bits: None,
                ..unsigned
            }),
            None
        );
    }

    #[test]
    fn reversing_operands_and_negating_the_result_commute() {
        for (op, reversed, inverse) in [
            ("eq", "eq", "ne"),
            ("ne", "ne", "eq"),
            ("lt", "gt", "ge"),
            ("le", "ge", "gt"),
            ("gt", "lt", "le"),
            ("ge", "le", "lt"),
        ] {
            assert_eq!(comparison(op, true, false), Some(reversed));
            assert_eq!(comparison(op, false, true), Some(inverse));
            assert_eq!(comparison(reversed, true, true), Some(inverse));
        }
        assert_eq!(comparison("add", false, false), None);
    }
}
