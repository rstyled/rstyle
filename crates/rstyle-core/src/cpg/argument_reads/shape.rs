//! Match the entire source tree and CFG of both bodies, including every stream use.

use super::{Argument, Contract, Domain, Query, Requests, evidence, literal};
use crate::cpg::model::{
    AccessMode, Definition, DefinitionKind, Dispatch, Function, Node, NodeKind, Parameter,
    PlaceMode, Ref, RefStatus, Scope, Symbol, TargetKind, TypeKind,
};
use crate::cpg::tree::{Body, Tables};
use std::collections::BTreeMap;
use std::slice;

mod pairs;

// The reviewed grammar admits one fixed parameter and up to two extras or reads.
const LIMIT: usize = 2;

pub(super) struct Frame<'q, 'a> {
    pub reader: &'a str,
    pub call: &'a str,
    pub callee: &'a str,
    pub extras: Vec<Argument<'a>>,
    pub requests: &'q [(&'a Node, Domain<'a>)],
}

struct Invocation<'s, 'a> {
    definition: &'a Definition,
    callee: &'a Function,
    call: &'a Node,
    arguments: &'s [&'a Node],
}

struct Method<'a> {
    definition: &'a str,
    library: &'a str,
    may_call_back: bool,
}

struct Site<'t, 'a> {
    tables: &'t Tables<'a>,
    contract: &'t Contract,
}

fn bounded(f: &Function) -> bool {
    let sig = &f.signature;
    !f.id.is_empty()
        && !f.definition.is_empty()
        && f.nodes.len() <= 5 * LIMIT + 1
        && f.refs.len() <= 2 * LIMIT
        && f.symbols.len() <= LIMIT
        && f.places.len() <= LIMIT
        && f.accesses.len() <= LIMIT
        && f.values.is_empty()
        && f.implements.is_none()
        && sig.parameters.len() <= LIMIT
        && sig.owner_type.is_none()
        && sig.provenance.is_none()
        && sig.generics.is_empty()
        && sig.constants.is_empty()
        && sig.outlives.is_empty()
        && sig.lifetimes.len() <= 1
}

fn ordered<'a>(body: &Body<'a>, contract: &Contract) -> Option<Vec<&'a Node>> {
    let f = body.function;
    let cfg = &f.cfg;
    let [exit] = cfg.exits.as_slice() else {
        return None;
    };
    if f.coverage.is_some()
        || exit.kind != "normal"
        || !cfg.closures.is_empty()
        || cfg.entry.is_empty()
        || exit.id.is_empty()
        || body.node(&cfg.entry).is_ok()
        || body.node(&exit.id).is_ok()
        || cfg.edges.len() != f.nodes.len() + 1
    {
        return None;
    }
    evidence::source_order(body)?;
    let mut next = BTreeMap::new();
    for edge in &cfg.edges {
        if edge.kind != "normal"
            || edge.loop_role.is_some()
            || next.insert(&edge.source, &edge.target).is_some()
        {
            return None;
        }
    }
    let mut current = &cfg.entry;
    let mut nodes = Vec::new();
    while current != &exit.id {
        current = next.remove(current)?;
        if current != &exit.id {
            let n = body.node(current).ok()?;
            if !evidence::source_node(n, contract, f) {
                return None;
            }
            nodes.push(n);
        }
    }
    (next.is_empty() && nodes.len() == f.nodes.len() && nodes.last()?.id == f.root).then_some(nodes)
}

fn target(reference: &Ref, kind: TargetKind, dispatch: Option<Dispatch>) -> Option<&str> {
    let target = reference.target.as_ref()?;
    if dispatch != Some(Dispatch::Method)
        && (reference.calls_back.is_some()
            || reference.signature.is_some()
            || reference.instance_arguments.is_some())
    {
        return None;
    }
    (target.operation.is_none()
        && reference.instance.is_none()
        && reference.selected_arguments.is_none()
        && reference.bounds.is_none()
        && reference.item.is_none()
        && reference.reason.is_none()
        && reference.status == RefStatus::Resolved
        && reference.dispatch == dispatch
        && target.kind == kind
        && reference.selected.is_none()
        && reference.drives.is_none()
        && reference.closure.is_none()
        && reference.via.is_none()
        && reference.arguments.is_none())
    .then_some(target.id.as_deref()?)
}

fn binding<'a>(body: &Body<'a>, p: &Parameter, ty: &str) -> Option<&'a Symbol> {
    let s = body.symbol(&p.symbol).ok()?;
    (!s.id.is_empty()
        && !s.scope.is_empty()
        && p.pattern
            .as_ref()
            .is_none_or(|id| !id.is_empty() && body.node(id).is_err())
        && p.provenance.is_none()
        && s.node.is_none()
        && s.kind == "parameter"
        && s.ty.as_deref()? == ty
        && p.bindings.as_deref()? == slice::from_ref(&s.id))
    .then_some(s)
}

fn wraps(parent: &Node, child: &Node, kind: NodeKind) -> bool {
    parent.kind == kind
        && parent.children == slice::from_ref(&child.id)
        && parent.adjustments.is_none()
}

fn dynamic<'a>(body: &Body<'a>, n: &Node) -> Option<(&'a Parameter, &'a Symbol)> {
    let [p] = body.function.signature.parameters.as_slice() else {
        return None;
    };
    let [access] = body.function.accesses.as_slice() else {
        return None;
    };
    let s = binding(body, p, n.ty.as_deref()?)?;
    let token = target(body.reference(&n.id)?, TargetKind::Symbol, None)?;
    (!s.mutable
        && p.position == 0
        && s.id == token
        && n.ty == s.ty
        && n.children.is_empty()
        && access.node == n.id
        && access.symbol == s.id
        && access.mode == AccessMode::Read)
        .then_some((p, s))
}

/// Every caller binding must account for exactly one operand use.
fn caller_bindings(f: &Function, variables: usize) -> bool {
    variables <= 1
        && f.signature.lifetimes.len() <= variables
        && f.accesses.len() == variables
        && f.refs.len() == 2 + variables
        && f.signature.parameters.len() == variables
        && f.symbols.len() == variables
        && f.places.is_empty()
}

impl<'a> Site<'_, 'a> {
    fn arguments(
        &self,
        body: &Body<'a>,
        call: &Node,
        path: &[&'a Node],
    ) -> Option<Vec<Argument<'a>>> {
        let f = body.function;
        let mut sequence = path.iter().copied();
        let mut args = Vec::new();
        let mut variables = 0;
        for id in call.children.get(1..)? {
            let node = body.node(id).ok()?;
            let ty = node.ty.as_deref()?;
            let domain = self.contract.domain(self.tables, ty)?;
            let integer = match (node.kind, domain) {
                (NodeKind::Identifier, _) => {
                    let binding = dynamic(body, node)?;
                    self.contract
                        .parameter_type(self.tables, &f.signature, binding)?;
                    variables += 1;
                    None
                }
                (NodeKind::Operator, Domain::Scalar(scalar))
                    if node.operator.as_deref()? == "neg" =>
                {
                    let child = sequence.next()?;
                    if child.ty != node.ty || !wraps(node, child, NodeKind::Operator) {
                        return None;
                    }
                    literal(child, scalar, true)?
                }
                (NodeKind::Literal, Domain::Scalar(scalar)) => literal(node, scalar, false)?,
                _ => return None,
            };
            if sequence.next()?.id != node.id || node.adjustments.is_some() {
                return None;
            }
            args.push(Argument {
                node,
                domain,
                integer,
            });
        }
        (sequence.next().is_none() && caller_bindings(f, variables)).then_some(args)
    }

    fn stream_binding(&self, def: &Definition, body: &Body<'a>) -> Option<&'a Symbol> {
        let f = body.function;
        let sig = &f.signature;
        let shape = def.callable.as_ref()?;
        let (tail, prefix) = sig.parameters.split_last()?;
        let symbol = binding(body, tail, &tail.ty)?;
        let result = self.tables.ty(&sig.result).ok()?;
        if !sig.lifetimes.is_empty()
            || def.modifiers != self.contract.declaration
            || shape.generics != 0
            || shape.receiver.is_some()
            || sig.receiver.is_some()
            || sig.modifiers != self.contract.modifiers
            || shape.modifiers != sig.modifiers
            || shape.result != sig.result
            || result.kind != TypeKind::Unit
            || !evidence::primitive(result)
            || !prefix.iter().map(|p| &p.ty).eq(&shape.parameters)
            || sig
                .parameters
                .iter()
                .enumerate()
                .any(|(i, p)| i != p.position)
            || f.symbols.len() != sig.parameters.len()
            || !symbol.mutable
            || shape.owner_type.is_some()
        {
            return None;
        }
        for p in prefix {
            let fixed = binding(body, p, &p.ty)?;
            if fixed.id == symbol.id
                || fixed.mutable
                || fixed.scope != symbol.scope
                || p.pattern.is_some() && p.pattern == tail.pattern
            {
                return None;
            }
        }
        Some(symbol)
    }

    fn reader(&self, def: &Definition, body: &Body<'a>) -> Option<Requests<'a>> {
        let f = body.function;
        let symbol = self.stream_binding(def, body)?;
        let order = ordered(body, self.contract)?;
        let (root, steps) = order.split_last()?;
        let requests = request_steps(f, root, steps)?;
        let mut reads = Vec::with_capacity(requests.len());
        let mut operation = None;
        for (i, step) in requests.iter().enumerate() {
            let (recv, call) = discarded_read(step, &root.children[i])?;
            exclusive(body, i, recv, symbol)?;
            let method = self.method(body, recv, call)?;
            if operation.replace(method).is_some_and(|old| old != method) {
                return None;
            }
            let requested = self.contract.domain(self.tables, call.ty.as_deref()?)?;
            reads.push((call, requested));
        }
        let (_, library) = operation?;
        Some(Requests { library, reads })
    }

    fn method(&self, body: &Body<'_>, recv: &Node, call: &Node) -> Option<(&'a str, &'a str)> {
        let method = self.resolved_method(body, recv, call)?;
        (!method.may_call_back).then_some((method.definition, method.library))
    }

    fn resolved_method(&self, body: &Body<'_>, recv: &Node, call: &Node) -> Option<Method<'a>> {
        let method = body.reference(&call.id)?;
        let id = target(method, TargetKind::Definition, Some(Dispatch::Method))?;
        let def = self.tables.definition(id).ok()?;
        let library = self
            .contract
            .declaration(self.tables, def, recv.ty.as_deref()?)?;
        let sig = method.signature.as_ref()?;
        let [Some(loan)] = sig.parameters.as_slice() else {
            return None;
        };
        let [borrow] = recv.adjustments.as_deref()? else {
            return None;
        };
        let ty = self.tables.ty(loan).ok()?;
        let callbacks = method.calls_back.as_ref()?;
        (recv.kind == NodeKind::Identifier
            && recv.children.is_empty()
            && borrow.kind == "auto_ref"
            && borrow.mode.as_deref()? == "exclusive"
            && borrow.target.as_ref()? == loan
            && ty.kind == TypeKind::Reference
            && ty.mode == borrow.mode
            && ty.target == recv.ty
            && ty.normalized.is_none()
            && !def.id.is_empty()
            && def.standard
            && def.scope == Scope::Library
            && def.kind == DefinitionKind::Method
            && def.operation.as_ref()? == &self.contract.operation
            && callbacks.runs.is_none()
            && sig.result == call.ty
            && method.instance_arguments.as_deref()? == slice::from_ref(call.ty.as_ref()?))
        .then_some(Method {
            definition: def.id.as_str(),
            library,
            may_call_back: callbacks.value,
        })
    }
}

fn request_steps<'s, 'a>(
    f: &Function,
    root: &Node,
    steps: &'s [&'a Node],
) -> Option<&'s [[&'a Node; 5]]> {
    let (requests, remainder) = steps.as_chunks::<5>();
    let count = root.children.len();
    if root.kind != NodeKind::Block
        || root.ty.as_ref()? != &f.signature.result
        || root.adjustments.is_some()
        || !(1..=LIMIT).contains(&count)
        || !remainder.is_empty()
        || requests.len() != count
        || f.places.len() != count
        || f.accesses.len() != count
        || f.refs.len() != 2 * count
    {
        return None;
    }
    Some(requests)
}

fn discarded_read<'a>(step: &[&'a Node; 5], child: &str) -> Option<(&'a Node, &'a Node)> {
    let [recv, call, block, decl, wild] = step;
    let [pattern, value] = decl.children.as_slice() else {
        return None;
    };
    if decl.id != child
        || decl.kind != NodeKind::LocalDeclaration
        || wild.kind != NodeKind::PatternWildcard
        || !wild.children.is_empty()
        || wild.id != *pattern
        || block.id != *value
        || block.ty != call.ty
        || wild.ty != call.ty
        || decl.ty != call.ty
        || decl.adjustments.is_some()
        || wild.adjustments.is_some()
        || !wraps(block, call, NodeKind::Block)
        || !wraps(call, recv, NodeKind::Call)
    {
        return None;
    }

    Some((*recv, *call))
}

fn exclusive(body: &Body<'_>, i: usize, recv: &Node, symbol: &Symbol) -> Option<()> {
    let f = body.function;
    let source = target(body.reference(&recv.id)?, TargetKind::Symbol, None)?;
    let p = f.places.get(i)?;
    let a = f.accesses.get(i)?;
    (source == symbol.id
        && recv.ty == symbol.ty
        && p.node == recv.id
        && a.node == recv.id
        && a.symbol == symbol.id
        && a.mode == AccessMode::ReadWrite
        && p.root.symbol.as_ref()? == &symbol.id
        && p.root.definition.is_none()
        && p.region.is_none()
        && p.path.is_empty()
        && p.ty == symbol.ty
        && p.mode == PlaceMode::Exclusive
        && p.access == AccessMode::Read
        && p.escapes == Some(false)
        && p.adjustments.is_none())
    .then_some(())
}

impl<'a> Site<'_, 'a> {
    fn owner(&self, f: &Function) -> Option<&'a Definition> {
        let local = self.tables.definition(&f.definition).ok()?;
        let owner = local.callable.as_ref()?;
        (local.modifiers == self.contract.caller
            && owner.owner_type.is_none()
            && local.implements.is_none()
            && local.operation.is_none()
            && !local.iteration
            && !local.compilation.as_ref()?.is_empty()
            && local.scope == Scope::Unit
            && local.kind == DefinitionKind::Function
            && !local.standard
            && owner.generics == 0
            && owner.receiver.is_none()
            && f.signature.receiver.is_none()
            && owner.modifiers == f.signature.modifiers
            && owner.result == f.signature.result
            && f.signature
                .parameters
                .iter()
                .map(|p| &p.ty)
                .eq(&owner.parameters))
        .then_some(local)
    }

    fn invocation<'s>(&self, body: &Body<'a>, path: &'s [&'a Node]) -> Option<Invocation<'s, 'a>> {
        let f = body.function;
        let [name, args @ .., call, block, root] = path else {
            return None;
        };
        let local = self.owner(f)?;
        let def = self.destination(body, name, call)?;
        let callee = self.tables.function(&def.id)?;
        if !wraps(root, block, NodeKind::Block)
            || !wraps(block, call, NodeKind::Block)
            || root.ty.as_ref()? != &f.signature.result
            || block.ty != call.ty
            || root.ty != block.ty
            || local.compilation.as_ref()? != def.compilation.as_ref()?
            || f.id == callee.id
        {
            return None;
        }
        Some(Invocation {
            definition: def,
            callee,
            call,
            arguments: args,
        })
    }

    fn destination(&self, body: &Body<'_>, name: &Node, call: &Node) -> Option<&'a Definition> {
        let reference = body.reference(&call.id)?;
        let definition = target(reference, TargetKind::Definition, Some(Dispatch::Static))?;
        let def = self.tables.resolved_function(reference, Dispatch::Static)?;
        let item = self.tables.ty(name.ty.as_deref()?).ok()?;
        let signature = def.callable.as_ref()?;
        (call.kind == NodeKind::Call
            && call.children.first()? == &name.id
            && name.kind == NodeKind::Identifier
            && name.children.is_empty()
            && name.adjustments.is_none()
            && target(body.reference(&name.id)?, TargetKind::Definition, None)? == definition
            && call.adjustments.is_none()
            && def.implements.is_none()
            && def.operation.is_none()
            && !def.iteration
            && item.normalized.is_none()
            && item.arguments.as_ref().is_none_or(Vec::is_empty)
            && def.scope == Scope::Unit
            && !def.standard
            && item.kind == TypeKind::Function
            && item.definition.as_ref()? == &def.id
            && item.parameters.as_ref()? == &signature.parameters
            && item.modifiers == signature.modifiers
            && item.result.as_ref()? == &signature.result
            && call.ty == item.result)
            .then_some(def)
    }
}

fn extras<'a>(
    mut arguments: Vec<Argument<'a>>,
    parameters: &[String],
    requests: &Requests<'_>,
) -> Option<Vec<Argument<'a>>> {
    let fixed = arguments.get(..parameters.len())?;
    if !fixed
        .iter()
        .map(|a| a.node.ty.as_ref())
        .eq(parameters.iter().map(Some))
        || arguments.len() - fixed.len() > LIMIT
    {
        return None;
    }
    requests.validate_pointers(fixed, arguments.get(parameters.len()..)?)?;
    Some(arguments.split_off(parameters.len()))
}

impl<'a> Query<'_, 'a> {
    pub(super) fn frame(&mut self, caller: &str) -> Option<Frame<'_, 'a>> {
        let tables = self.tables;
        let site = Site {
            tables,
            contract: self.contract,
        };
        let f = tables.function(caller)?;
        if !bounded(f) {
            return None;
        }
        let body = Body::new(f).ok()?;
        let path = ordered(&body, self.contract)?;
        let invocation = site.invocation(&body, &path)?;
        let Invocation {
            definition: def,
            callee,
            call,
            arguments: args,
        } = invocation;
        let signature = def.callable.as_ref()?;
        let arguments = site.arguments(&body, call, args)?;
        if !bounded(callee) {
            return None;
        }
        let reads = self
            .readers
            .entry(&def.id)
            .or_insert_with(|| site.reader(def, &Body::new(callee).ok()?))
            .as_ref()?;
        Some(Frame {
            reader: &callee.id,
            call: &call.id,
            callee: &def.id,
            extras: extras(arguments, &signature.parameters, reads)?,
            requests: &reads.reads,
        })
    }
}
