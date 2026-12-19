//! Value provenance uses the original node IDs and the core's reaching definitions.
//! It is independent of the text propagation policy used for taint queries.

use std::collections::{BTreeMap, HashMap, HashSet};

use rstyle_core::cpg::flow::{Flow, Reaching};
use rstyle_core::cpg::model::{Dispatch, Node, NodeKind, Unit};
use rstyle_core::cpg::tree::{Body, Tables};

use crate::emit::{Arg, Emitter, Rel};
use crate::emit_value_fields::Fields;

pub(crate) fn emit_values(
    emitter: &mut Emitter,
    unit: &Unit,
    tables: &Tables<'_>,
) -> Result<(), String> {
    for function in unit.functions.iter().flatten() {
        let definition = tables.definition(&function.definition)?;
        let owner = Arg::Str(&definition.stable_identity);
        let body = Body::new(function)?;
        crate::emit_value_sites::emit_sites(emitter, owner, &body, tables)?;
        let mut values = Values { emitter, owner };
        values.emit_tree(&body, tables)?;
        values.emit_bindings(&body, tables);
    }
    Ok(())
}

struct Values<'a> {
    emitter: &'a mut Emitter,
    owner: Arg<'a>,
}

impl Values<'_> {
    fn seed(&mut self, kind: &str, origin: &str, at: &str) {
        self.emitter.row(
            Rel::ValueSeed,
            &[self.owner, Arg::Str(kind), Arg::Str(origin), Arg::Str(at)],
        );
    }

    fn step(&mut self, from: &str, to: &str, kind: &str) {
        self.emitter.row(
            Rel::ValueStep,
            &[self.owner, Arg::Str(from), Arg::Str(to), Arg::Str(kind)],
        );
    }

    fn emit_tree(&mut self, body: &Body<'_>, tables: &Tables<'_>) -> Result<(), String> {
        Fields::emit(self.emitter, self.owner, body.function, tables);
        for node in &body.function.nodes {
            if let Some(kind) = origin_kind(node) {
                self.seed(kind, &node.id, &node.id);
            }
            self.emit_expression(body, node)?;
        }
        Ok(())
    }

    fn emit_expression(&mut self, body: &Body<'_>, node: &Node) -> Result<(), String> {
        use NodeKind::*;
        match node.kind {
            LocalDeclaration
            | Assignment
            | DestructuringAssignment
            | PatternCondition
            | CompoundAssignment => {
                self.emit_store(body, node)?;
            }
            Propagate => {
                let Some(first) = node.children.first() else {
                    return Ok(());
                };
                let source = body.node(first)?;
                // A lowering can put the tested expression under a synthetic
                // branch call and append the success and residual arms.
                let operand = if source.synthetic && source.kind == Call {
                    body.source_children(source)?
                        .last()
                        .copied()
                        .unwrap_or(source)
                } else {
                    source
                };
                self.step(&operand.id, &node.id, "propagate");
            }
            _ => self.emit_result(node),
        }
        Ok(())
    }

    fn emit_store(&mut self, body: &Body<'_>, node: &Node) -> Result<(), String> {
        let children = body.children(node)?;
        let Some((target, rest)) = children.split_first() else {
            return Ok(());
        };
        if node.kind == NodeKind::CompoundAssignment {
            if target.kind == NodeKind::FieldAccess {
                self.step(&node.id, &target.id, "store");
            }
            return Ok(());
        }
        let rhs = rest.iter().find(|n| n.kind != NodeKind::TypeAnnotation);
        match rhs {
            Some(value) => self.store(body, target, value)?,
            None => self.seed("local", &target.id, &target.id),
        }
        Ok(())
    }

    fn emit_result(&mut self, node: &Node) {
        use NodeKind::*;
        match node.kind {
            If | Match => {
                for branch in node.children.iter().skip(1) {
                    self.step(branch, &node.id, "branch");
                }
            }
            Block | MatchArm => {
                if let Some(tail) = node.children.last() {
                    self.step(tail, &node.id, "tail");
                }
            }
            _ => {
                if let (Some(kind), [source]) = (wrapper(node), node.children.as_slice()) {
                    self.step(source, &node.id, kind);
                }
            }
        }
    }

    // Pair an explicit tuple assignment positionally. When the producer supplies
    // just one opaque multi-result call, keep the component selectors separate.
    fn store(&mut self, body: &Body<'_>, target: &Node, value: &Node) -> Result<(), String> {
        let mut pending = vec![(target, value)];
        while let Some((to, from)) = pending.pop() {
            if tuple_pattern(to)
                && from.kind == NodeKind::Tuple
                && to.children.len() == from.children.len()
            {
                pending.extend(body.children(to)?.into_iter().zip(body.children(from)?));
            } else if tuple_pattern(to) {
                for (position, slot) in to.children.iter().enumerate() {
                    self.emitter.row(
                        Rel::ValueComponent,
                        &[
                            self.owner,
                            Arg::Str(&from.id),
                            Arg::Int(position as i64),
                            Arg::Str(slot),
                        ],
                    );
                }
            } else if to.kind != NodeKind::PatternWildcard {
                self.step(&from.id, &to.id, "store");
            }
        }
        Ok(())
    }
}

fn tuple_pattern(node: &Node) -> bool {
    matches!(
        node.kind,
        NodeKind::Tuple | NodeKind::PatternTuple | NodeKind::PatternSequence
    )
}

fn origin_kind(node: &Node) -> Option<&'static str> {
    use NodeKind::*;
    match node.kind {
        Call => Some("call"),
        RecordConstruction => Some("record"),
        Tuple => Some("tuple"),
        Array => Some("array"),
        Literal => Some("literal"),
        Closure => Some("closure"),
        CompoundAssignment => Some("computed"),
        Operator if node.operator.as_deref() != Some("deref") => Some("computed"),
        _ => None,
    }
}

fn wrapper(node: &Node) -> Option<&'static str> {
    match node.kind {
        NodeKind::Reference => Some("reference"),
        NodeKind::Operator if node.operator.as_deref() == Some("deref") => Some("deref"),
        NodeKind::Cast => Some("cast"),
        _ => None,
    }
}

// Identify each captured binding separately. Routing all definitions through the
// closure creation node would give every capture the origins of every other one.
type Inputs<'a> = BTreeMap<(&'a str, &'a str), Vec<&'a str>>;

impl Values<'_> {
    fn emit_bindings(&mut self, body: &Body<'_>, tables: &Tables<'_>) {
        let function = body.function;
        let params = &function.signature;
        let parameters: HashSet<_> = params
            .receiver
            .iter()
            .map(|r| r.symbol.as_str())
            .chain(params.parameters.iter().map(|p| p.symbol.as_str()))
            .collect();
        let inputs = reaching_inputs(body, tables);
        let captures: HashMap<_, _> = function
            .cfg
            .closures
            .iter()
            .map(|c| (c.entry.as_str(), c.node.as_str()))
            .collect();
        let closure_nodes: HashSet<_> = function
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Closure)
            .map(|n| n.id.as_str())
            .collect();
        let bindings = Bindings {
            entry: &function.cfg.entry,
            parameters,
            captures,
            inputs,
        };
        for (&(read, symbol), writes) in &bindings.inputs {
            if !closure_nodes.contains(read) {
                bindings.link(self, (read, symbol), writes);
            }
        }
    }
}

fn reaching_inputs<'a>(body: &Body<'a>, tables: &Tables<'_>) -> Inputs<'a> {
    let function = body.function;
    let closures = function.cfg.closures.iter().filter_map(Flow::of_closure);
    // A compound assignment reads the old value at its target and writes
    // a new value at completion. Do not propagate the old identity past it.
    let updates: HashMap<_, _> = function
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::CompoundAssignment)
        .filter_map(|n| Some((n.children.first()?.as_str(), n.id.as_str())))
        .collect();
    let mut inputs = Inputs::new();
    for flow in Flow::of(function).into_iter().chain(closures) {
        let reaching = Reaching::of(function, &flow, tables);
        for (write, read, symbol) in reaching.data_dependence() {
            let source = flow.id(write);
            let source = updates.get(source).copied().unwrap_or(source);
            inputs
                .entry((flow.id(read), symbol))
                .or_default()
                .push(source);
        }
        if !function.cfg.closures.is_empty() {
            let invoked = borrowed_inputs(body, (&flow, &reaching), &inputs);
            inputs.extend(invoked);
        }
    }
    inputs
}

// A borrowed binding is read at invocation. Use the definitions reaching
// identifiable local calls, retaining creation-time inputs for value captures
// and for closures for which the producer provides no usable invocation.
fn borrowed_inputs<'a>(
    body: &Body<'a>,
    (flow, reaching): (&Flow<'a>, &Reaching<'a>),
    inputs: &Inputs<'a>,
) -> Inputs<'a> {
    let mut invoked = Inputs::new();
    let definitions = closure_stores(body);
    for reference in &body.function.refs {
        let Some(site) = flow.vertex(&reference.node) else {
            continue;
        };
        let closure = reference.closure.as_deref().or_else(|| {
            if reference.dispatch != Some(Dispatch::FunctionValue) {
                return None;
            }
            let head = body.node(&reference.node).ok()?.children.first()?;
            let symbol = body.reference(head)?.target.as_ref()?.id.as_deref()?;
            let [write] = inputs.get(&(head, symbol))?.as_slice() else {
                return None;
            };
            definitions.get(write).copied()
        });
        let Some(node) = closure.and_then(|id| body.node(id).ok()) else {
            continue;
        };
        for capture in node.captures.iter().flatten().filter(|c| c.mode != "value") {
            for (idx, def) in reaching.definitions.iter().enumerate() {
                if def.symbol == capture.symbol && reaching.reaches(idx, site) {
                    invoked
                        .entry((&node.id, &capture.symbol))
                        .or_default()
                        .push(flow.id(def.vertex));
                }
            }
        }
    }
    invoked
}

fn closure_stores<'a>(body: &Body<'a>) -> HashMap<&'a str, &'a str> {
    let mut stores = HashMap::new();
    for node in &body.function.nodes {
        if matches!(node.kind, NodeKind::LocalDeclaration | NodeKind::Assignment)
            && let [target, .., value] = node.children.as_slice()
            && body.node(value).is_ok_and(|n| n.kind == NodeKind::Closure)
        {
            stores.insert(target.as_str(), value.as_str());
        }
    }
    stores
}

struct Bindings<'a> {
    entry: &'a str,
    parameters: HashSet<&'a str>,
    captures: HashMap<&'a str, &'a str>,
    inputs: Inputs<'a>,
}

impl<'a> Bindings<'a> {
    fn link(&self, values: &mut Values<'_>, (read, symbol): (&str, &str), writes: &[&str]) {
        let mut pending = writes.to_vec();
        let mut seen = HashSet::new();
        while let Some(source) = pending.pop() {
            if !seen.insert(source) {
                continue;
            }
            if let Some(&closure) = self.captures.get(source) {
                if let Some(outer) = self.inputs.get(&(closure, symbol)) {
                    pending.extend(outer);
                } else {
                    values.seed("capture", symbol, read);
                }
            } else if source == self.entry {
                if self.parameters.contains(symbol) {
                    values.seed("param", symbol, read);
                }
            } else {
                values.step(source, read, "definition");
            }
        }
    }
}
