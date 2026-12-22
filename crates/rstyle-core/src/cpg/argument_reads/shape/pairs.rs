//! A static relation only. The possible callback at the request site
//! prevents establishing an ordered read, even when both types are known.

use super::super::{Compatibility, TypePair, pointers};
use super::{
    Body, Contract, Function, Invocation, Node, NodeKind, Query, Site, TypeKind, bounded,
    discarded_read, dynamic, evidence, exclusive, literal, ordered, request_steps,
};
use crate::cpg::model::{Parameter, Symbol, Type};
use crate::runtime_bounds::contracts::{FunctionPointer, UnnamedType};
use std::collections::BTreeMap;

/// The key of a registered function pointer and what the profile says about it.
#[derive(Clone, Copy)]
struct Class<'c> {
    key: &'c str,
    rule: &'c FunctionPointer,
}

impl Contract {
    fn class(&self, ty: &Type) -> Option<Class<'_>> {
        let registered = &self.pointers.as_ref()?.functions;
        let (key, rule) = registered.get_key_value(ty.key.as_ref()?)?;
        Some(Class { key, rule })
    }

    /// Two registered pointers to one function type must have the same key.
    pub(in crate::cpg::argument_reads) fn has_consistent_classes(&self, types: &[Type]) -> bool {
        let mut seen = BTreeMap::new();
        for ty in types {
            if let Some(Class { key, .. }) = self.class(ty) {
                let Some(target) = ty.target.as_deref() else {
                    return false;
                };
                if seen.insert(target, key).is_some_and(|old| old != key) {
                    return false;
                }
            }
        }
        !seen.is_empty()
    }
}

/// All non-signature fields of a plain function must be absent.
fn bare(t: &Type) -> bool {
    t.kind == TypeKind::Function
        && !t.id.is_empty()
        && t.key.is_none()
        && t.definition.is_none()
        && t.arguments.is_none()
        && t.modifiers.is_empty()
        && t.mode.is_none()
        && t.target.is_none()
        && t.items.is_none()
        && t.normalized.is_none()
        && t.bits.is_none()
        && t.signed.is_none()
        && t.pointer_sized.is_none()
        && evidence::no_components(t)
}

fn written(f: &Function, p: &Parameter, symbol: &Symbol) -> Option<()> {
    let sig = &f.signature.span;
    let name = p.span.as_ref()?;
    let annotation = p.annotation.as_ref()?;
    (symbol.declared.as_ref()? == name
        && sig.file == f.span.file
        && sig.file == name.file
        && sig.file == annotation.file
        && f.span.start <= sig.start
        && sig.start <= name.start
        && name.start < name.end
        && name.end <= annotation.start
        && annotation.start < annotation.end
        && annotation.end <= sig.end
        && sig.end <= f.span.end)
        .then_some(())
}

impl<'t, 'a> Site<'t, 'a> {
    fn unnamed(&self, id: &str, shape: &UnnamedType) -> bool {
        let Ok(ty) = self.tables.ty(id) else {
            return false;
        };
        ty.kind == shape.kind
            && ty.mode == shape.mode
            && ty.items.is_none()
            && pointers::anonymous(ty)
            && match (&ty.target, &shape.target) {
                (None, None) => true,
                (Some(id), Some(shape)) => self.unnamed(id, shape),
                _ => false,
            }
    }

    /// The registered class of a pointer whose function has the promised signature.
    fn function_class(&self, pointer: &Type) -> Option<Class<'t>> {
        let class = self.contract.class(pointer)?;
        if pointer.kind != TypeKind::Pointer
            || pointer.mode.as_ref()? != &self.contract.pointers.as_ref()?.raw
            || pointer.items.is_some()
            || pointer.definition.is_some()
            || pointer.arguments.is_some()
            || !pointer.modifiers.is_empty()
            || !pointers::structural(pointer)
        {
            return None;
        }
        let function = self.tables.ty(pointer.target.as_deref()?).ok()?;
        let inputs = function.parameters.as_deref()?;
        let FunctionPointer {
            parameters, result, ..
        } = class.rule;
        (bare(function)
            && inputs.len() == parameters.len()
            && inputs
                .iter()
                .zip(parameters)
                .all(|(id, shape)| self.unnamed(id, shape))
            && self.unnamed(function.result.as_deref()?, result))
        .then_some(class)
    }

    fn actual_type(
        &self,
        body: &Body<'a>,
        invocation: &Invocation<'_, 'a>,
    ) -> Option<(&'a Node, Class<'t>)> {
        let f = body.function;
        let &[prefix, operand] = invocation.arguments else {
            return None;
        };
        let [fixed] = invocation
            .definition
            .callable
            .as_ref()?
            .parameters
            .as_slice()
        else {
            return None;
        };
        let [_, first, second] = invocation.call.children.as_slice() else {
            return None;
        };
        if first != &prefix.id
            || second != &operand.id
            || prefix.ty.as_ref()? != fixed
            || operand.kind != NodeKind::Identifier
            || operand.adjustments.is_some()
            || !f.places.is_empty()
            || f.symbols.len() != 1
            || f.refs.len() != 3
        {
            return None;
        }
        let _ = literal(prefix, self.contract.scalar(self.tables, fixed)?, false)?;
        let (p, symbol) = dynamic(body, operand)?;
        written(f, p, symbol)?;
        let declared = self.tables.ty(&p.ty).ok()?;
        let used = self.tables.ty(operand.ty.as_deref()?).ok()?;
        let class = self.function_class(used)?;
        let same = declared.id == used.id;
        let erased = class.rule.erased_in_bodies && declared.target == used.target;
        (self.function_class(declared)?.key == class.key && (same || erased))
            .then_some((operand, class))
    }

    fn requested_type(
        &self,
        invocation: &Invocation<'_, 'a>,
    ) -> Option<(&'a Node, &'a str, Class<'t>)> {
        let f = invocation.callee;
        if !bounded(f) {
            return None;
        }
        let body = Body::new(f).ok()?;
        let stream = self.stream_binding(invocation.definition, &body)?;
        let order = ordered(&body, self.contract)?;
        let (root, steps) = order.split_last()?;
        let [only] = request_steps(f, root, steps)? else {
            return None;
        };
        let (recv, request) = discarded_read(only, root.children.first()?)?;
        exclusive(&body, 0, recv, stream)?;
        let method = self.resolved_method(&body, recv, request)?;
        let requested = self.tables.ty(request.ty.as_deref()?).ok()?;
        let class = self.function_class(requested)?;
        method
            .may_call_back
            .then_some((request, method.definition, class))
    }
}

impl Query<'_, '_> {
    pub(in crate::cpg) fn type_pair(&self, definition: &str) -> Option<Box<TypePair>> {
        if !self.function_types {
            return None;
        }
        let f = self.tables.function(definition)?;
        if f.signature.modifiers != self.contract.caller
            || !f.signature.lifetimes.is_empty()
            || !bounded(f)
        {
            return None;
        }
        let body = Body::new(f).ok()?;
        let order = ordered(&body, self.contract)?;
        let site = Site {
            tables: self.tables,
            contract: self.contract,
        };
        let invocation = site.invocation(&body, &order)?;
        let (operand, actual) = site.actual_type(&body, &invocation)?;
        let (request, operation, requested) = site.requested_type(&invocation)?;
        let accepted = &actual.rule.readable_as;
        let compatibility = if accepted.iter().any(|key| key == requested.key) {
            Compatibility::Compatible
        } else {
            Compatibility::Incompatible
        };
        Some(Box::new(TypePair {
            caller: f.id.clone(),
            call: invocation.call.id.clone(),
            callee: invocation.definition.id.clone(),
            body: invocation.callee.id.clone(),
            operand: operand.id.clone(),
            actual: operand.ty.clone()?,
            request_site: request.id.clone(),
            requested: request.ty.clone()?,
            operation: operation.to_owned(),
            compatibility,
        }))
    }
}
