//! Value sites use syntax node IDs, including calls without a known callee.

use rstyle_core::cpg::model::{
    AccessMode, Definition, DefinitionKind, Dispatch, Function, Node, NodeKind, Ref, RefStatus,
    RefTarget, TargetKind, TypeKind,
};
use rstyle_core::cpg::tree::{Body, Tables};

use crate::emit::{Arg, Emitter, Rel};

pub(crate) fn emit_sites(
    emitter: &mut Emitter,
    owner: Arg<'_>,
    body: &Body<'_>,
    tables: &Tables<'_>,
) -> Result<(), String> {
    let function = body.function;
    let sites = Sites {
        owner,
        body,
        tables,
    };
    emit_params(emitter, owner, function);
    for node in &function.nodes {
        if node.kind == NodeKind::Call {
            sites.emit_call(emitter, node)?;
        }
    }
    for_each_return(body, tables, |entry, node, _| {
        emitter.row(
            Rel::ValueReturn,
            &[owner, Arg::Str(entry), Arg::Str(&node.id)],
        );
    })
}

fn emit_params(emitter: &mut Emitter, owner: Arg<'_>, function: &Function) {
    emitter.row(Rel::ValueEntry, &[owner, Arg::Str(&function.cfg.entry)]);
    let signature = &function.signature;
    let receiver = signature.receiver.iter().map(|r| (&r.symbol, &r.ty));
    let params = signature.parameters.iter().map(|p| (&p.symbol, &p.ty));
    for (pos, (symbol, ty)) in receiver.chain(params).enumerate() {
        emitter.row(
            Rel::ValueParam,
            &[owner, Arg::Int(pos as i64), Arg::Str(symbol), Arg::Str(ty)],
        );
    }
}

fn definition<'a>(tables: &Tables<'a>, target: Option<&RefTarget>) -> Option<&'a Definition> {
    let target = target?;
    match target.kind {
        TargetKind::Definition | TargetKind::LibraryOperation => {
            tables.named_definition(target.id.as_deref())
        }
        _ => None,
    }
}

pub(crate) fn callee<'a>(tables: &Tables<'a>, reference: &Ref) -> Option<&'a Definition> {
    if reference.status != RefStatus::Resolved {
        return None;
    }
    let declared = definition(tables, reference.target.as_ref());
    match reference.dispatch {
        Some(Dispatch::Dynamic) => None,
        // Some producers name a closure, others supply only a placeholder for the value.
        Some(Dispatch::FunctionValue) => {
            declared.filter(|d| matches!(d.kind, DefinitionKind::Function | DefinitionKind::Method))
        }
        _ => definition(tables, reference.selected.as_ref()).or(declared),
    }
}

fn argument_mode<'a>(node: &'a Node, tables: &Tables<'a>) -> &'a str {
    let adjustment = node.adjustments.as_deref().and_then(|a| a.last());
    if let Some(mode) = adjustment.and_then(|a| a.mode.as_deref()) {
        return mode;
    }
    let ty = adjustment
        .and_then(|a| a.target.as_deref())
        .or(node.ty.as_deref());
    let Some(ty) = ty.and_then(|id| tables.ty(id).ok()) else {
        return "unknown";
    };
    match ty.kind {
        TypeKind::Reference | TypeKind::Pointer => ty.mode.as_deref().unwrap_or("unknown"),
        TypeKind::Opaque | TypeKind::Parameter => "unknown",
        _ => "value",
    }
}

struct Sites<'a, 'f> {
    owner: Arg<'a>,
    body: &'a Body<'f>,
    tables: &'a Tables<'f>,
}

impl<'f> Sites<'_, 'f> {
    fn emit_call(&self, emitter: &mut Emitter, node: &Node) -> Result<(), String> {
        let call = Arg::Str(&node.id);
        let reference = self.body.reference(&node.id);
        if reference.and_then(|r| r.dispatch) == Some(Dispatch::FunctionValue)
            && let Some(head) = node.children.first()
        {
            emitter.row(Rel::ValueCallee, &[self.owner, call, Arg::Str(head)]);
        }
        let target = reference.and_then(|r| callee(self.tables, r));
        let identity = target.map_or("", |d| d.stable_identity.as_str());
        emitter.row(Rel::ValueCall, &[self.owner, call, Arg::Str(identity)]);

        self.emit_arguments(emitter, node)
    }

    fn emit_arguments(&self, emitter: &mut Emitter, node: &Node) -> Result<(), String> {
        let call = Arg::Str(&node.id);
        for argument in self.body.arguments(node)? {
            let pos = Arg::Int(argument.position.map_or(-1, |p| p as i64));
            emitter.row(
                Rel::ValueArgument,
                &[self.owner, call, pos, Arg::Str(&argument.value.id)],
            );
            let mode = argument_mode(argument.value, self.tables);
            emitter.row(
                Rel::ValueMode,
                &[self.owner, Arg::Str(&argument.value.id), Arg::Str(mode)],
            );
        }
        Ok(())
    }
}

pub(crate) fn for_each_return<'f>(
    body: &Body<'f>,
    tables: &Tables<'f>,
    mut visit: impl FnMut(&str, &Node, Option<&str>),
) -> Result<(), String> {
    let returns = Returns { body, tables };
    let function = body.function;
    let cfg = &function.cfg;
    let result = Some(function.signature.result.as_str());
    returns.walk(body.root()?, result, |node| visit(&cfg.entry, node, result))?;

    // Closure children are the parameter patterns followed by the body.
    for graph in &cfg.closures {
        let closure = body.node(&graph.node)?;
        if let Some(root) = closure.children.last() {
            let ty = closure.ty.as_deref().and_then(|id| tables.ty(id).ok());
            let result = ty.and_then(|ty| ty.result.as_deref());
            returns.walk(body.node(root)?, result, |node| {
                visit(&graph.entry, node, result)
            })?;
        }
    }
    Ok(())
}

struct Returns<'a, 'f> {
    body: &'a Body<'f>,
    tables: &'a Tables<'f>,
}

impl<'f> Returns<'_, 'f> {
    fn walk(
        &self,
        root: &'f Node,
        result: Option<&str>,
        mut visit: impl FnMut(&Node),
    ) -> Result<(), String> {
        if self.has_value(result)
            && let Some(tail) = self.tail(root)?
        {
            visit(tail);
        }
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            // A closure without its own graph still delimits a separate body.
            if node.kind == NodeKind::Closure {
                continue;
            }
            if node.kind == NodeKind::Return {
                self.operands(node, &mut visit)?;
            }
            for id in &node.children {
                pending.push(self.body.node(id)?);
            }
        }
        Ok(())
    }

    fn operands(&self, node: &Node, visit: &mut impl FnMut(&Node)) -> Result<(), String> {
        let mut bare = true;
        for id in &node.children {
            let child = self.body.node(id)?;
            if self.body.return_operand(child)? {
                visit(child);
                bare = false;
            }
        }
        // A bare return can read named results directly. Its reads participate in def-use.
        if bare && self.reads_result(node) {
            visit(node);
        }
        Ok(())
    }

    fn reads_result(&self, node: &Node) -> bool {
        self.body
            .function
            .accesses
            .iter()
            .any(|a| a.node == node.id && a.mode == AccessMode::Read)
    }

    fn has_value(&self, ty: Option<&str>) -> bool {
        let known = ty.and_then(|id| self.tables.ty(id).ok());
        !matches!(
            known.map(|t| t.kind),
            Some(TypeKind::Unit | TypeKind::Bottom)
        )
    }

    fn tail(&self, root: &'f Node) -> Result<Option<&'f Node>, String> {
        let tail = if root.kind == NodeKind::Block {
            let Some(last) = root.children.last() else {
                return Ok(None);
            };
            self.body.node(last)?
        } else {
            root
        };
        let statement = matches!(
            tail.kind,
            NodeKind::ExpressionStatement
                | NodeKind::LocalDeclaration
                | NodeKind::ItemDeclaration
                | NodeKind::Return
                | NodeKind::Break
                | NodeKind::Continue
                | NodeKind::While
                | NodeKind::For
                | NodeKind::TypeAnnotation
        );
        Ok((!statement && self.has_value(tail.ty.as_deref())).then_some(tail))
    }
}
