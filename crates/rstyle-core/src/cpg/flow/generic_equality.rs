//! Specialize direct parameter equality using the static instance and the
//! actual arguments' dynamic types at a resolved local call.
use super::{Derived, aggregate_equality::Equality};
use crate::cpg::model::{Dispatch, Function, Node, NodeKind, Ref, Type, TypeKind};
use crate::cpg::tree::{Body, Tables};
use crate::runtime_bounds::contracts::IterationRule;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Comparison {
    pub comparison: String,
    pub instance: String,
    pub operands: Vec<String>,
    pub dynamic_types: Vec<String>,
    pub outcome: String,
}

fn parameter<'a>(callee: &Body<'a>, node: &Node) -> Option<&'a crate::cpg::model::Parameter> {
    let sym = callee.reference(&node.id)?.target.as_ref()?.id.as_deref()?;
    callee
        .function
        .signature
        .parameters
        .iter()
        .find(|p| p.symbol == sym)
}

fn dynamic_result(x: &Type, y: &Type) -> Option<&'static str> {
    if x.id != y.id {
        // A defined slice or map and its unnamed underlying type can be assigned
        // to each other. Boxing preserves their different dynamic identities.
        // Aliases can give one type several row IDs.
        let container = |t: &Type| {
            t.kind == TypeKind::Map || (t.kind == TypeKind::Sequence && t.fixed == Some(false))
        };
        return (container(x)
            && container(y)
            && x.normalized.is_none()
            && y.normalized.is_none()
            && (x.kind != y.kind || x.definition != y.definition))
            .then_some("comparison_completes");
    }
    match x.kind {
        TypeKind::Sequence if x.fixed == Some(false) => Some("runtime_panic"),
        TypeKind::Map | TypeKind::Function => Some("runtime_panic"),
        TypeKind::Integer
        | TypeKind::Bool
        | TypeKind::String
        | TypeKind::Float
        | TypeKind::Pointer => Some("comparison_completes"),
        _ => None,
    }
}

impl<'a> Equality<'a> {
    fn operand(&self, body: &Body<'a>, node: &Node) -> Option<&'a Type> {
        let ty = self.tables.ty(node.ty.as_deref()?).ok()?;
        if ty.kind != TypeKind::Interface {
            return Some(ty);
        }
        if node.kind != NodeKind::Cast || node.original_kind != self.roles.conversion {
            return None;
        }
        let dynamic = self
            .tables
            .ty(body.child(node, 0).ok()?.ty.as_deref()?)
            .ok()?;
        (dynamic.kind != TypeKind::Interface && dynamic.kind != TypeKind::Parameter)
            .then_some(dynamic)
    }

    fn returned_comparison(&self, callee: &Body<'a>) -> Option<&'a Node> {
        let [stmt] = callee.root().ok()?.children.as_slice() else {
            return None;
        };
        let stmt = callee.node(stmt).ok()?;
        let ret = if stmt.kind == NodeKind::ExpressionStatement
            && stmt.original_kind == self.roles.statement_wrapper
        {
            callee.child(stmt, 0).ok()?
        } else {
            stmt
        };
        if ret.kind != NodeKind::Return {
            return None;
        }
        let op = callee.child(ret, 0).ok()?;
        self.inverted(op)?;
        Some(op)
    }

    fn compare(&self, caller: &Body<'a>, reference: &Ref, callee: &Body<'a>) -> Option<Comparison> {
        let op = self.returned_comparison(callee)?;
        let call = caller.node(&reference.node).ok()?;
        let mut values = vec![];
        let mut types = vec![];
        for id in &op.children {
            let p = parameter(callee, callee.node(id).ok()?)?;
            let arg = caller.child(call, p.position + 1).ok()?;
            types.push(self.operand(caller, arg)?);
            values.push(arg.id.clone());
        }
        let [x, y] = types.as_slice() else {
            return None;
        };
        let formal = self
            .tables
            .ty(callee.child(op, 0).ok()?.ty.as_deref()?)
            .ok()?;
        if formal.kind != TypeKind::Parameter
            || callee.child(op, 1).ok()?.ty.as_ref() != Some(&formal.id)
        {
            return None;
        }
        let inst = reference
            .instance_arguments
            .as_ref()?
            .get(formal.index? as usize)?;
        // For interface instances, equal dynamic types determine whether equality can panic.
        if self.tables.ty(inst).ok()?.kind != TypeKind::Interface {
            return None;
        }
        Some(Comparison {
            comparison: op.id.clone(),
            instance: inst.clone(),
            operands: values,
            dynamic_types: vec![x.id.clone(), y.id.clone()],
            outcome: dynamic_result(x, y)?.into(),
        })
    }
}

pub(crate) fn attach(tables: &Tables<'_>, f: &Function, derived: &mut Derived) {
    let Some(equality) = Equality::of(tables) else {
        return;
    };
    if !equality
        .roles
        .rules
        .contains(&IterationRule::BoxedTypeEquality)
        || !f.refs.iter().any(|r| r.instance_arguments.is_some())
    {
        return;
    }
    let Ok(caller) = Body::new(f) else { return };
    super::each_reached(f, derived, |_, reached, own| {
        for r in f.refs.iter().filter(|r| {
            r.dispatch == Some(Dispatch::Static)
                && r.instance_arguments.is_some()
                && reached.contains(r.node.as_str())
        }) {
            let Some(target) = r
                .target
                .as_ref()
                .and_then(|t| t.id.as_deref())
                .and_then(|id| tables.function(id))
            else {
                continue;
            };
            if let Ok(callee) = Body::new(target)
                && let Some(row) = equality.compare(&caller, r, &callee)
            {
                own.generic_comparisons.insert(r.node.clone(), row);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn boxed_slice_comparison_requires_proven_dynamic_identity() {
        let plain: Type = serde_json::from_value(json!({
            "id":"s", "kind":"sequence", "fixed":false, "element":"u8", "spelling":"Octets"
        }))
        .unwrap();
        let mut named = plain.clone();
        named.id = "list".into();
        named.definition = Some("decl_List".into());
        assert_eq!(dynamic_result(&named, &plain), Some("comparison_completes"));
        assert_eq!(dynamic_result(&plain, &named), Some("comparison_completes"));
        assert_eq!(dynamic_result(&named, &named), Some("runtime_panic"));
        let mut alias = plain.clone();
        alias.id = "other".into();
        alias.spelling = "Bytes".into();
        assert_eq!(dynamic_result(&plain, &alias), None);
    }
}
