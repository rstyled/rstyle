//! A closure's captured variables retain identity across calls. A returned closure can
//! carry a bounded set of private scalar locals from an activation that has finished.
use super::{Facts, Node, NodeKind, Scalar, TypeKind, Walk, frames::primitive};
use crate::cpg::tree::Body;
use std::collections::BTreeMap;

pub(super) type Environment = BTreeMap<String, Scalar>;

#[derive(Clone, Debug, PartialEq)]
pub(in crate::cpg::bounds) struct Closure {
    owner: String,
    node: String,
    environment: Option<usize>,
}

impl<'a> Walk<'_, '_, 'a> {
    pub(super) fn closure_value(&self, node: &Node) -> Scalar {
        Scalar::ClosureValue(Closure {
            owner: self.facts.body.function.definition.clone(),
            node: node.id.clone(),
            environment: None,
        })
    }

    pub(super) fn save_environment(
        &mut self,
        child: &Walk<'_, '_, '_>,
        mut c: Closure,
    ) -> Option<Scalar> {
        if c.environment.is_some()
            || c.owner != child.facts.body.function.definition
            || self.environments.len() >= super::storage::MAX_ITEMS
        {
            return None;
        }
        let node = child.facts.body.node(&c.node).ok()?;
        let mut env = Environment::new();
        for capture in node.captures.as_deref().unwrap_or_default() {
            let value = child.local_value(&capture.symbol)?;
            if !primitive(&value)
                || !capture.path.is_empty()
                || env.insert(capture.symbol.clone(), value).is_some()
            {
                return None;
            }
        }
        c.environment = Some(self.environments.len());
        self.environments.push(env);
        Some(Scalar::ClosureValue(c))
    }

    fn capture_input(&self, c: &Closure, symbol: &str) -> Option<Scalar> {
        match c.environment {
            Some(slot) => self.environments.get(slot)?.get(symbol).cloned(),
            None if c.owner == self.facts.body.function.definition => self.local_value(symbol),
            _ => None,
        }
    }

    fn start_literal(&mut self, literal: &'a Node) -> Option<()> {
        self.inside_literal = true;
        let Some(results) = self
            .facts
            .body
            .function
            .extensions
            .as_ref()
            .and_then(|ext| ext.get(&self.profile.named_results))
            .and_then(|by_closure| by_closure.get(&literal.id))
        else {
            return Some(());
        };
        let [id] = results.as_array()?.as_slice() else {
            return None;
        };
        let sym = self.facts.body.symbol(id.as_str()?).ok()?;
        if sym.ty != self.facts.ty(literal)?.result {
            return None;
        }
        self.named_return = Some(&sym.id);
        self.locals
            .insert(&sym.id, self.zero(self.facts.type_of(sym.ty.as_deref()?)?)?);
        Some(())
    }

    fn literal_locals<'n>(
        &mut self,
        (node, literal): (&'a Node, &'n Node),
        child: &mut Walk<'_, '_, 'n>,
        depth: usize,
    ) -> Option<()> {
        let shape = child.facts.ty(literal)?;
        let params = shape.parameters.as_deref()?;
        if shape.kind != TypeKind::Function
            || shape.result != node.ty
            || params.len() + 1 != node.children.len()
            || node.children.len() != literal.children.len()
        {
            return None;
        }
        for (i, expected) in params.iter().enumerate() {
            let bind = child.child(literal, i)?;
            let arg = self.child(node, i + 1)?;
            if bind.ty.as_ref() != Some(expected) || arg.ty != bind.ty {
                return None;
            }
            let v = self.value(arg, depth + 1)?;
            if !primitive(&v) {
                return None;
            }
            child.locals.insert(child.binding(bind)?, v);
        }
        Some(())
    }
    fn bind_captures<'n>(
        &self,
        (literal, c): (&'n Node, &Closure),
        child: &mut Walk<'_, '_, 'n>,
    ) -> Option<()> {
        for capture in literal.captures.as_deref().unwrap_or_default() {
            let sym = child.facts.body.symbol(&capture.symbol).ok()?;
            let v = self.capture_input(c, &sym.id)?;
            if sym.ty.as_ref() != Some(&capture.ty)
                || !capture.path.is_empty()
                || !primitive(&v)
                || child.locals.insert(&sym.id, v).is_some()
            {
                return None;
            }
        }
        child.remaining = self.remaining;
        Some(())
    }

    fn update_captures(
        &mut self,
        child: &Walk<'_, '_, '_>,
        (literal, c): (&Node, &Closure),
        writes: bool,
    ) -> Option<()> {
        for capture in literal.captures.as_deref().unwrap_or_default() {
            let current = self.capture_input(c, &capture.symbol)?;
            let value = child.local_value(&capture.symbol)?;
            if value != current {
                if !writes || !primitive(&value) || capture.mode != "exclusive" {
                    return None;
                }
                match c.environment {
                    Some(slot) => {
                        *self.environments.get_mut(slot)?.get_mut(&capture.symbol)? = value
                    }
                    None => {
                        let (&sym, _) = self.locals.get_key_value(capture.symbol.as_str())?;
                        self.store(sym, value)?;
                    }
                }
            }
        }
        Some(())
    }

    pub(super) fn invoke_literal(
        &mut self,
        node: &'a Node,
        c: &Closure,
        depth: usize,
    ) -> Option<Scalar> {
        let owner = self.facts.tables.function(&c.owner)?;
        if owner.nodes.len() > 256 || !owner.signature.generics.is_empty() || depth >= 30 {
            return None;
        }
        self.remaining = self.remaining.checked_sub(owner.nodes.len())?;
        let body = Body::new(owner).ok()?;
        let literal = body.node(&c.node).ok()?;
        let block = body.node(literal.children.last()?).ok()?;
        if literal.kind != NodeKind::Closure || block.kind != NodeKind::Block {
            return None;
        }
        let facts = Facts {
            body: &body,
            tables: self.facts.tables,
            sources: self.facts.sources,
            pointer_bits: self.facts.pointer_bits,
            destructors_are_calls: self.facts.destructors_are_calls,
        };
        let mut child = Walk::new(&facts, self.profile, self.remaining);
        self.literal_locals((node, literal), &mut child, depth)?;
        self.bind_captures((literal, c), &mut child)?;
        child.execute_literal(literal, block, depth)?;
        self.finish_literal(child, (literal, c), self.write_at == Some(&node.id))
    }

    fn execute_literal(&mut self, literal: &'a Node, block: &'a Node, depth: usize) -> Option<()> {
        self.start_literal(literal)?;
        self.statement(block, depth + 1);
        Some(())
    }

    fn finish_literal(
        &mut self,
        mut child: Walk<'_, '_, '_>,
        captures: (&Node, &Closure),
        writes: bool,
    ) -> Option<Scalar> {
        self.remaining = child.remaining;
        let result = self.frame_result(&mut child, (false, false, false))?;
        self.update_captures(&child, captures, writes)?;
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{node, with_walk};
    use super::{Closure, NodeKind, Scalar};
    use serde_json::Value;

    const SOURCE: &str = crate::cpg::test_captures::CLOSURE_FRAMES;

    #[test]
    fn a_closure_needs_its_own_frame_and_a_valid_literal_within_the_depth_limit() {
        with_walk(SOURCE, "late", |walk| {
            walk.statement(node(walk, NodeKind::LocalDeclaration, 0), 0)
                .unwrap();
            let literal = node(walk, NodeKind::Closure, 0);
            let call = node(walk, NodeKind::Call, 0);
            let mut closure = Closure {
                owner: walk.facts.body.function.definition.clone(),
                node: literal.id.clone(),
                environment: None,
            };
            assert_eq!(
                walk.closure_value(literal),
                Scalar::ClosureValue(closure.clone())
            );
            assert_eq!(
                walk.invoke_literal(call, &closure, 29),
                Some(Scalar::Int(2))
            );
            assert_eq!(walk.invoke_literal(call, &closure, 30), None);
            closure.node = node(walk, NodeKind::Return, 0).id.clone();
            assert_eq!(walk.invoke_literal(call, &closure, 0), None);
            let symbol = &literal.captures.as_ref().unwrap()[0].symbol;
            assert_eq!(walk.capture_input(&closure, symbol), Some(Scalar::Int(2)));
            closure.owner = "other".into();
            assert_eq!(walk.capture_input(&closure, symbol), None);
        });
    }

    #[test]
    fn a_named_result_cannot_be_bound_to_the_function_variable() {
        let mut doc: Value = serde_json::from_str(SOURCE).unwrap();
        let named = doc["unit"]["functions"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|f| f["name"] == "named")
            .unwrap();
        let wrong = named["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "f")
            .unwrap()["id"]
            .clone();
        let slots = named["extensions"][&crate::cpg::test_captures::scalars().named_results]
            .as_object_mut()
            .unwrap()
            .values_mut()
            .next()
            .unwrap();
        slots[0] = wrong;
        with_walk(&doc.to_string(), "named", |walk| {
            assert_eq!(walk.start_literal(node(walk, NodeKind::Closure, 0)), None);
            assert_eq!(walk.named_return, None);
            assert!(walk.locals.is_empty());
        });
    }
}
