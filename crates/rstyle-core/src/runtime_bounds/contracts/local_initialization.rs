//! Trusted scalar storage and declaration semantics, distinct from evaluation.

use super::PureExpressions;
use crate::cpg::model::{Type, TypeKind};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalInitialization {
    declaration: Declaration,
    types: BTreeMap<String, Primitive>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Declaration {
    /// Neither allocation nor a bare declaration creates a value. An explicit
    /// initializer runs before the binding, a whole assignment before its target.
    ExplicitValue,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Primitive {
    Bool {},
    Integer { bits: u32, signed: bool },
}

impl LocalInitialization {
    pub(super) fn validate(&self, profile: &PureExpressions) -> Result<(), String> {
        if !profile.local_bindings || self.types.is_empty() {
            return Err("Local initialization requires typed local bindings".into());
        }
        for (key, primitive) in &self.types {
            let valid = match primitive {
                Primitive::Bool {} => true,
                Primitive::Integer { bits, .. } => matches!(bits, 8 | 16 | 32 | 64 | 128),
            };
            if key.is_empty() || !profile.types.contains(key) || !valid {
                return Err(format!("Invalid local scalar type {key}"));
            }
        }
        Ok(())
    }

    pub(crate) fn accepts(&self, ty: &Type) -> bool {
        let Some(key) = ty.key.as_ref() else {
            return false;
        };
        if ty.pointer_sized.is_some() {
            return false;
        }
        match self.types.get(key) {
            Some(Primitive::Bool {}) => {
                ty.kind == TypeKind::Bool && ty.bits.is_none() && ty.signed.is_none()
            }
            Some(Primitive::Integer { bits, signed }) => {
                ty.kind == TypeKind::Integer && ty.bits == Some(*bits) && ty.signed == Some(*signed)
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn integer_keys_require_the_declared_sign_and_width() {
        let local: LocalInitialization = toml::from_str(
            r#"
            declaration = "explicit_value"
            types = { "example:int" = { kind = "integer", bits = 32, signed = true } }
        "#,
        )
        .unwrap();
        let mut ty: Type = serde_json::from_value(json!({
            "id":"word","kind":"integer","spelling":"word",
            "bits":32,"signed":true,"key":"example:int"
        }))
        .unwrap();
        assert!(local.accepts(&ty));
        ty.bits = Some(64);
        assert!(!local.accepts(&ty));
        ty.bits = Some(32);
        ty.signed = Some(false);
        assert!(!local.accepts(&ty));
        ty.signed = Some(true);
        ty.kind = TypeKind::Bool;
        assert!(!local.accepts(&ty));
    }
}
