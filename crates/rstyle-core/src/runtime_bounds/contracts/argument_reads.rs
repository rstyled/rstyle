//! A producer may expose a mutable argument stream with these exact scalar domains.

use super::PureExpressions;
use crate::cpg::model::TypeKind;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod functions;

pub(crate) use functions::{FunctionPointer, UnnamedType};

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArgumentReads {
    pub(crate) language_version: String,
    pub(crate) compiler: String,
    pub(crate) target: String,
    pub(crate) pointer_width: u32,
    pub(crate) modifiers: Vec<String>,
    pub(crate) declaration: Vec<String>,
    pub(crate) caller: Vec<String>,
    pub(crate) method: Vec<String>,
    pub(crate) method_declaration: Vec<String>,
    pub(crate) blocks: Vec<String>,
    pub(crate) stream_modifiers: Vec<String>,
    pub(crate) result_index: u32,
    pub(crate) stream: String,
    pub(crate) operation: String,
    pub(crate) scalars: BTreeMap<String, ArgumentScalar>,
    pub(crate) pointers: Option<ArgumentPointers>,
}

/// The narrow integers here can occur solely as pointees. The opaque
/// declaration can substitute for one of the two byte pointees.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArgumentPointers {
    pub raw: String,
    pub opaque: String,
    pub identity: String,
    pub modifiers: Vec<String>,
    pub narrow: BTreeMap<String, ArgumentScalar>,
    /// Function pointers by key, for comparing types only.
    #[serde(default)]
    pub functions: BTreeMap<String, FunctionPointer>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArgumentScalar {
    pub kind: TypeKind,
    pub bits: u32,
    pub signed: Option<bool>,
    #[serde(default)]
    pub pointer_sized: bool,
}

impl ArgumentReads {
    pub(super) fn validate(
        &self,
        profile: &PureExpressions,
        namespace: &str,
    ) -> Result<(), String> {
        let names = [
            &self.language_version,
            &self.compiler,
            &self.target,
            &self.stream,
            &self.operation,
        ];
        if names.iter().any(|s| s.trim().is_empty())
            || !matches!(self.pointer_width, 32 | 64)
            || !qualified(namespace, &self.stream)
            || !qualified(namespace, &self.operation)
            || !profile.operators.contains("neg")
            || self.stream == self.operation
            || self.modifiers.is_empty()
            || self.modifiers == self.caller
            || self.scalars.is_empty()
        {
            return Err("Incomplete ordered argument contract".into());
        }
        for group in [
            &self.modifiers,
            &self.declaration,
            &self.caller,
            &self.method,
            &self.method_declaration,
            &self.blocks,
            &self.stream_modifiers,
        ] {
            let mut seen = BTreeSet::new();
            if !group.iter().all(|s| !s.trim().is_empty() && seen.insert(s)) {
                return Err("Ambiguous argument stream modifiers".into());
            }
        }
        self.validate_scalars(profile, namespace)?;
        self.validate_pointers(profile, namespace)
    }

    fn validate_pointers(&self, profile: &PureExpressions, namespace: &str) -> Result<(), String> {
        let Some(pointers) = &self.pointers else {
            return Ok(());
        };
        let mut seen = BTreeSet::new();
        if pointers.raw.trim().is_empty()
            || matches!(pointers.raw.as_str(), "shared" | "exclusive")
            || !qualified(namespace, &pointers.opaque)
            || pointers.opaque == self.stream
            || pointers.opaque == self.operation
            || profile.types.contains(&pointers.opaque)
            || pointers.identity.trim().is_empty()
            || !pointers
                .modifiers
                .iter()
                .all(|m| !m.trim().is_empty() && seen.insert(m))
        {
            return Err("Invalid argument pointer role".into());
        }
        let mut widths = BTreeSet::new();
        for (key, scalar) in &pointers.narrow {
            if !qualified(namespace, key)
                || !profile.types.contains(key)
                || self.scalars.contains_key(key)
                || key == &self.stream
                || key == &self.operation
                || scalar.kind != TypeKind::Integer
                || !matches!(scalar.bits, 8 | 16)
                || scalar.signed.is_none()
                || scalar.pointer_sized
                || !widths.insert((scalar.bits, scalar.signed))
            {
                return Err(format!("Invalid argument pointee {key}"));
            }
        }
        if ![Some(false), Some(true)]
            .into_iter()
            .all(|sign| widths.contains(&(8, sign)))
        {
            return Err("Missing signed or unsigned byte pointee".into());
        }
        self.validate_functions(pointers, profile, namespace)
    }

    fn validate_scalars(&self, profile: &PureExpressions, namespace: &str) -> Result<(), String> {
        let mut float = false;
        for (key, scalar) in &self.scalars {
            let known = match scalar.kind {
                TypeKind::Integer => {
                    matches!(scalar.bits, 32 | 64)
                        && scalar.signed.is_some()
                        && (!scalar.pointer_sized || scalar.bits == self.pointer_width)
                }
                TypeKind::Float if !float => {
                    float = true;
                    scalar.bits == 64 && scalar.signed.is_none() && !scalar.pointer_sized
                }
                _ => false,
            };
            if !known
                || !qualified(namespace, key)
                || key == &self.stream
                || key == &self.operation
                || !profile.types.contains(key)
            {
                return Err(format!("Invalid argument scalar {key}"));
            }
        }
        Ok(())
    }
}

pub(super) fn qualified(namespace: &str, key: &str) -> bool {
    key.split_once(':')
        .is_some_and(|(prefix, name)| prefix == namespace && !name.trim().is_empty())
}
