//! A producer may expose a mutable argument stream with these exact scalar domains.

use super::PureExpressions;
use crate::cpg::model::TypeKind;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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
        self.validate_scalars(profile, namespace)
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

fn qualified(namespace: &str, key: &str) -> bool {
    key.split_once(':')
        .is_some_and(|(prefix, name)| prefix == namespace && !name.trim().is_empty())
}
