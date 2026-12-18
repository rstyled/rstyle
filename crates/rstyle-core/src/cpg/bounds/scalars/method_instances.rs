//! Specialize a direct call of an explicitly instantiated method value.
//! Receiver and method parameters have separate numbering, so key the map by
//! the source parameter's type identity rather than its position alone.
use super::{Node, Scalar, TypeKind, Walk};
use crate::cpg::model::{FileSpan, Function, Ref, Type};
use crate::runtime_bounds::contracts::LexicalBindings;
use serde_json::Value;
use std::collections::BTreeMap;

type Substitutions = BTreeMap<String, String>;

fn parameter_type<'a>(
    declarations: &'a Value,
    span: &FileSpan,
    roles: &LexicalBindings,
) -> Option<&'a str> {
    let key = format!("{}{}{}", span.file, roles.key_separator, span.start);
    let declaration = declarations.get(key)?;
    if declaration.get(&roles.kind_field)?.as_str()? != roles.type_parameter {
        return None;
    }
    declaration.get(&roles.type_field)?.as_str()
}

fn receiver_args(formal: &Type, actual: &Type) -> Option<Substitutions> {
    if formal.definition.is_none() || formal.definition != actual.definition {
        return None;
    }
    let fs = formal.arguments.as_deref().unwrap_or_default();
    let xs = actual.arguments.as_deref().unwrap_or_default();
    if fs.len() != xs.len() {
        return None;
    }
    let mut map: Substitutions = fs.iter().cloned().zip(xs.iter().cloned()).collect();
    map.insert(formal.id.clone(), actual.id.clone());
    Some(map)
}

impl<'a> Walk<'_, '_, 'a> {
    fn method_args(&self, func: &Function, call: &Ref, subst: &mut Substitutions) -> Option<()> {
        let xs = call.instance_arguments.as_ref()?;
        if xs.len() != func.signature.generics.len() {
            return None;
        }
        let roles = &self.profile.lexical_bindings;
        let decls = self.facts.tables.extension(&roles.extension)?;
        for (i, (generic, actual)) in func.signature.generics.iter().zip(xs).enumerate() {
            let span = generic.span.as_ref()?;
            let ty = parameter_type(decls, span, roles)?;
            if generic.position != Some(i as u32)
                || self.facts.type_of(ty)?.kind != TypeKind::Parameter
                || subst.insert(ty.to_owned(), actual.clone()).is_some()
            {
                return None;
            }
        }
        Some(())
    }

    fn concrete_method(&mut self, func: &Function, call: &Ref, actual: &Type) -> Option<Function> {
        let sig = &func.signature;
        let recv = self.facts.type_of(&sig.receiver.as_ref()?.ty)?;
        if func.nodes.len() > 128 || sig.generics.is_empty() {
            return None;
        }
        self.remaining = self.remaining.checked_sub(func.nodes.len())?;
        let mut subst = receiver_args(recv, actual)?;
        self.method_args(func, call, &mut subst)?;
        let signature = call.signature.as_ref()?;
        let frame = self.substitute_types(self.method_frame(func, actual)?, &subst)?;
        let s = &frame.signature;
        if s.parameters.len() != signature.parameters.len() {
            return None;
        }
        if signature.result.as_ref() != Some(&s.result)
            || !s
                .parameters
                .iter()
                .zip(&signature.parameters)
                .all(|(p, t)| Some(&p.ty) == t.as_ref())
        {
            return None;
        }
        Some(frame)
    }

    fn method_frame(&self, func: &Function, actual: &Type) -> Option<Function> {
        let mut signature = func.signature.clone();
        signature.generics.clear();
        signature.receiver.as_mut()?.ty = actual.id.clone();
        signature.owner_type = Some(actual.id.clone());
        Some(Function {
            signature,
            values: Vec::new(),
            ..func.clone()
        })
    }

    fn substitute_types(&self, mut frame: Function, subst: &Substitutions) -> Option<Function> {
        let s = &mut frame.signature;
        let params = s
            .parameters
            .iter_mut()
            .map(|p| &mut p.ty)
            .chain(std::iter::once(&mut s.result));
        self.substitute(params, subst)?;
        self.substitute_body(&mut frame, subst)?;
        Some(frame)
    }

    fn substitute_body(&self, frame: &mut Function, subst: &Substitutions) -> Option<()> {
        let nodes = frame.nodes.iter_mut().filter_map(|n| n.ty.as_mut());
        let symbols = frame.symbols.iter_mut().filter_map(|s| s.ty.as_mut());
        self.substitute(nodes.chain(symbols), subst)
    }

    fn substitute<'t>(
        &self,
        types: impl Iterator<Item = &'t mut String>,
        subst: &Substitutions,
    ) -> Option<()> {
        for id in types {
            if let Some(value) = subst.get(id) {
                id.clone_from(value);
            } else if self.facts.type_of(id)?.kind == TypeKind::Parameter {
                return None;
            }
        }
        Some(())
    }

    pub(super) fn explicit_method(
        &mut self,
        node: &'a Node,
        sel: &'a Node,
        depth: usize,
    ) -> Option<Scalar> {
        let (_, def) = self.facts.resolved(node)?;
        let call = self.facts.reference(node)?;
        let (_, target) = self.facts.resolved(sel)?;
        let method = self.facts.reference(sel)?;
        if target.id != def.id
            || method.instance_arguments != call.instance_arguments
            || sel.children.len() != 1
        {
            return None;
        }
        let recv = self.child(sel, 0)?;
        let func = self.facts.tables.function(&def.id)?;
        let frame = self.concrete_method(func, call, self.facts.ty(recv)?)?;
        let value = self.value(recv, depth + 1)?;
        if !self.transferable(&value) {
            return None;
        }
        self.invoke_method((node, 1), (&frame, value), depth)
    }
}

#[cfg(test)]
mod tests {
    use super::{FileSpan, LexicalBindings, parameter_type};
    use serde_json::json;

    #[test]
    fn type_parameters_use_the_registered_location_and_declaration_fields() {
        let mut roles: LexicalBindings = toml::from_str(
            r#"
            extension = "stage:definitions"
            key_separator = "@"
            kind_field = "category"
            type_field = "identity"
            type_parameter = "generic"
            "#,
        )
        .unwrap();
        let span = FileSpan {
            file: "source".into(),
            start: 12,
            end: 15,
        };
        let mut bindings = json!({"source@12": {"category": "generic", "identity": "T"}});
        assert_eq!(parameter_type(&bindings, &span, &roles), Some("T"));
        roles.key_separator = "/".into();
        assert_eq!(parameter_type(&bindings, &span, &roles), None);
        roles.key_separator = "@".into();
        bindings["source@12"]["category"] = json!("local");
        assert_eq!(parameter_type(&bindings, &span, &roles), None);
    }
}
