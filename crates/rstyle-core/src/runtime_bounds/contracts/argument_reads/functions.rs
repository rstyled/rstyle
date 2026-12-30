//! Pointers to functions, which an argument reader may compare but never call.
//! The keys come from the producer. What each key stands for, and which of them
//! agree, is a promise of the language profile.

use super::{ArgumentPointers, ArgumentReads, PureExpressions, qualified};
use crate::cpg::model::TypeKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FunctionPointer {
    pub parameters: Vec<UnnamedType>,
    pub result: UnnamedType,
    /// Every key a request may name for an argument with this key.
    pub readable_as: Vec<String>,
    /// Whether a parameter's type may change its ID between the signature and
    /// the body. Both must still point to one and the same function type.
    pub erased_in_bodies: bool,
}

/// A type without a declaration or a key of its own: the unit type, or a
/// reference or raw pointer to another such type.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UnnamedType {
    pub kind: TypeKind,
    pub mode: Option<String>,
    pub target: Option<Box<UnnamedType>>,
}

impl UnnamedType {
    fn valid(&self, raw: &str) -> bool {
        match (self.kind, self.mode.as_deref(), &self.target) {
            (TypeKind::Unit, None, None) => true,
            (TypeKind::Reference, Some("shared" | "exclusive"), Some(target)) => target.valid(raw),
            (TypeKind::Pointer, Some(mode), Some(target)) => mode == raw && target.valid(raw),
            _ => false,
        }
    }
}

impl ArgumentPointers {
    fn validates(&self, function: &FunctionPointer) -> bool {
        let mut seen = BTreeSet::new();
        function
            .parameters
            .iter()
            .chain([&function.result])
            .all(|ty| ty.valid(&self.raw))
            && function
                .readable_as
                .iter()
                .all(|key| self.functions.contains_key(key) && seen.insert(key))
    }
}

impl ArgumentReads {
    pub(super) fn validate_functions(
        &self,
        pointers: &ArgumentPointers,
        profile: &PureExpressions,
        namespace: &str,
    ) -> Result<(), String> {
        for (key, function) in &pointers.functions {
            if !qualified(namespace, key)
                || key.contains(char::is_whitespace)
                || profile.types.contains(key)
                || [&self.stream, &self.operation, &pointers.opaque].contains(&key)
                || !pointers.validates(function)
            {
                return Err(format!("Invalid function pointer {key}"));
            }
        }
        Ok(())
    }
}
