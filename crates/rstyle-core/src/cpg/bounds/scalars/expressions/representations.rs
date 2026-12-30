//! The validity of a word at a bit-preserving call, conditional on reaching it.
//! This says nothing about reachability, the call's result or a later read.
use super::byte_states::Byte;
use super::{Facts, Node, NodeKind, TypeKind};
use crate::cpg::model::{
    Definition, DefinitionKind, Dispatch, Ref, RefStatus, Scope, TargetKind, Type,
};
use crate::runtime_bounds::contracts::{BitDomain, Reinterpretation};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Representation {
    pub argument: String,
    pub status: Validity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub word: Option<String>,
    /// The states of the bytes read, for a source that isn't a primitive word.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<Vec<Byte>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Validity {
    Valid,
    Invalid,
    Unknown,
}

/// Only recognized transfers have an entry. An unresolved input word stays unknown.
pub fn representations(facts: &Facts<'_, '_>) -> BTreeMap<String, Representation> {
    let Some(profile) = facts.tables.pure_expressions() else {
        return BTreeMap::new();
    };
    let Some(contract) = profile.reinterpretation.as_ref() else {
        return BTreeMap::new();
    };
    let reader = super::Evaluator {
        facts,
        profile,
        locals: Default::default(),
        parameters: Default::default(),
    };
    let read = |r: &Ref| {
        let call = facts.body.node(&r.node).ok()?;
        transfer(facts, contract, r).or_else(|| reader.byte_representation(call))
    };
    facts
        .body
        .function
        .refs
        .iter()
        .filter(|r| r.dispatch.is_some())
        .filter_map(|r| read(r).map(|value| (r.node.clone(), value)))
        .collect()
}

fn transfer(
    facts: &Facts<'_, '_>,
    contract: &Reinterpretation,
    call_ref: &Ref,
) -> Option<Representation> {
    let (arg, source, target) = reinterpreted(facts, contract, call_ref)?;
    if facts.adjusted_of(arg) {
        return None;
    }
    let input = domain(contract, source)?;
    let output = domain(contract, target)?;
    if source.kind != TypeKind::Integer || input.bits != output.bits {
        return None;
    }
    let word = literal_word(facts, arg).filter(|&n| input.contains(n));
    Some(classify(arg, output, word))
}

/// A call of the contracted conversion: its operand, and the types it converts between.
/// The operand's own adjustments are for the caller to check.
pub(super) fn reinterpreted<'a>(
    facts: &Facts<'_, 'a>,
    contract: &Reinterpretation,
    call_ref: &Ref,
) -> Option<(&'a Node, &'a Type, &'a Type)> {
    let call = facts.body.node(&call_ref.node).ok()?;
    let [callee, input] = call.children.as_slice() else {
        return None;
    };
    let name = facts.body.node(callee).ok()?;
    let arg = facts.body.node(input).ok()?;
    if call.kind != NodeKind::Call
        || name.kind != NodeKind::Identifier
        || !name.children.is_empty()
        || call_ref.dispatch != Some(Dispatch::Static)
        || !direct(call_ref)
        || [name, arg, call].iter().any(|node| node.synthetic)
        || [name, call].iter().any(|node| facts.adjusted_of(node))
    {
        return None;
    }
    let target = resolved(facts, call_ref)?;
    let named = facts.reference(name)?;
    if !direct(named)
        || named.instance_arguments.is_some()
        || named.dispatch.is_some()
        || target.id != resolved(facts, named)?.id
        || !operation(facts, target, contract)
    {
        return None;
    }
    let [from, to] = call_ref.instance_arguments.as_deref()? else {
        return None;
    };
    if arg.ty.as_ref()? != from
        || call.ty.as_ref()? != to
        || !instantiated(facts.ty(name)?, &target.id, from, to)
    {
        return None;
    }
    Some((arg, facts.ty(arg)?, facts.ty(call)?))
}

fn direct(reference: &Ref) -> bool {
    reference.arguments.is_none()
        && reference.closure.is_none()
        && reference.via.is_none()
        && reference.signature.is_none()
        && reference.selected_arguments.is_none()
        && reference.instance.is_none()
        && reference.drives.is_none()
        && reference.calls_back.as_ref().is_none_or(|c| !c.value)
}

fn resolved<'a>(facts: &Facts<'_, 'a>, reference: &Ref) -> Option<&'a Definition> {
    let target = reference.target.as_ref()?;
    if reference.status != RefStatus::Resolved
        || reference.selected.is_some()
        || target.kind != TargetKind::Definition
        || target.operation.is_some()
    {
        return None;
    }
    facts.tables.definition(target.id.as_deref()?).ok()
}

fn operation(facts: &Facts<'_, '_>, target: &Definition, contract: &Reinterpretation) -> bool {
    let Some(signature) = &target.callable else {
        return false;
    };
    let [input] = signature.parameters.as_slice() else {
        return false;
    };
    let parameter = |id, index| {
        facts
            .type_of(id)
            .is_some_and(|ty| ty.kind == TypeKind::Parameter && ty.index == Some(index))
    };
    target.kind == DefinitionKind::Function
        && target.scope == Scope::Library
        && target.standard
        && target.operation.as_ref() == Some(&contract.operation)
        && target.stable_identity == contract.identity
        && target.owner.is_none()
        && signature.receiver.is_none()
        && signature.owner_type.is_none()
        && signature.generics == 2
        && parameter(input, 0)
        && parameter(&signature.result, 1)
}

fn instantiated(ty: &Type, definition: &str, input: &str, output: &str) -> bool {
    ty.kind == TypeKind::Function
        && ty.definition.as_deref() == Some(definition)
        && matches!(ty.parameters.as_deref(), Some([p]) if p == input)
        && ty.result.as_deref() == Some(output)
}

fn domain<'a>(contract: &'a Reinterpretation, ty: &Type) -> Option<&'a BitDomain> {
    let domain = contract.domains.get(ty.key.as_ref()?)?;
    let primitive = ty.definition.is_none()
        && ty.normalized.is_none()
        && ty.modifiers.is_empty()
        && ty.pointer_sized != Some(true);
    let layout = if ty.kind == TypeKind::Integer {
        ty.bits == Some(domain.bits) && ty.signed == Some(false)
    } else {
        ty.bits.is_none_or(|bits| bits == domain.bits) && ty.signed.is_none()
    };
    (primitive && layout && domain.kind == ty.kind).then_some(domain)
}

fn literal_word(facts: &Facts<'_, '_>, argument: &Node) -> Option<u64> {
    if argument.kind != NodeKind::Literal
        || !argument.children.is_empty()
        || !argument.modifiers.is_empty()
        || argument.operator.is_some()
        || facts.reference(argument).is_some()
    {
        return None;
    }
    argument
        .value
        .as_ref()?
        .integer_magnitude()?
        .try_into()
        .ok()
}

fn classify(argument: &Node, domain: &BitDomain, word: Option<u64>) -> Representation {
    let status = match word {
        Some(n) if domain.contains(n) => Validity::Valid,
        Some(_) => Validity::Invalid,
        None => Validity::Unknown,
    };
    Representation {
        argument: argument.id.clone(),
        status,
        word: word.map(|n| n.to_string()),
        bytes: None,
    }
}

#[cfg(test)]
mod tests;
