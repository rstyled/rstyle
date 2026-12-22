//! Bounded tuple scrutinees. Every component is evaluated before matching,
//! including components discarded by a wildcard. Each candidate has at most
//! one direct by-value binding. Only the earliest match supplies its value.

use super::{Evaluator, Kind, Node, NodeKind, Scalar, TypeKind};

const MAX_PARTS: usize = 32;

struct Candidate<'a> {
    matched: bool,
    binding: Option<(&'a Node, Scalar)>,
}

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn scrutinee(&self, node: &Node, depth: usize) -> Option<Scalar> {
        if node.kind != NodeKind::Tuple {
            return self.value(node, depth);
        }
        let depth = depth.checked_sub(1)?;
        let ty = self.facts.ty(node)?;
        let items = ty.items.as_ref()?;
        if !self.profile.tuple_patterns
            || !self.plain(node)
            || ty.kind != TypeKind::Tuple
            || items.len() != node.children.len()
            || items.len() > MAX_PARTS
        {
            return None;
        }

        let mut values = Vec::new();
        for (id, expected) in node.children.iter().zip(items) {
            let part = self.facts.body.node(id).ok()?;
            if part.ty.as_ref()? != expected {
                return None;
            }
            values.push(self.scrutinee(part, depth)?);
        }
        Some(Scalar::Tuple(values))
    }

    pub(super) fn tuple_condition(
        &self,
        node: &Node,
        [condition, yes, no]: [&Node; 3],
        depth: usize,
    ) -> Option<Scalar> {
        let [pattern, subject] = condition.children.as_slice() else {
            return None;
        };
        if !self.profile.ordered_patterns
            || !self.profile.tuple_patterns
            || condition.kind != NodeKind::PatternCondition
            || self.kind(condition)? != Kind::Bool
            || !self.plain(condition)
            || !node.modifiers.is_empty()
            || yes.ty != node.ty
            || no.ty != node.ty
        {
            return None;
        }

        let pattern = self.facts.body.node(pattern).ok()?;
        let subject = self.facts.body.node(subject).ok()?;
        let Scalar::Tuple(items) = self.scrutinee(subject, depth)? else {
            return None;
        };
        let mut scope = self.clone();
        if scope.match_tuple(pattern, subject, &items)? {
            scope.value(yes, depth)
        } else {
            self.value(no, depth)
        }
    }

    pub(super) fn match_tuple(
        &mut self,
        pattern: &Node,
        subject: &Node,
        items: &[Scalar],
    ) -> Option<bool> {
        if pattern.kind == NodeKind::PatternLiteral {
            return self.named_tuple(pattern, subject, items);
        }
        if !self.plain(pattern) || pattern.ty != subject.ty {
            return None;
        }
        let forms = match pattern.kind {
            NodeKind::PatternWildcard if pattern.children.is_empty() => return Some(true),
            NodeKind::PatternTuple => std::slice::from_ref(&pattern.id),
            NodeKind::PatternOr if (2..=MAX_PARTS).contains(&pattern.children.len()) => {
                pattern.children.as_slice()
            }
            _ => return None,
        };

        // Check the whole set before publishing a binding, even when the
        // first candidate already matched.
        let trials = forms
            .iter()
            .map(|id| self.candidate(self.facts.body.node(id).ok()?, subject, items))
            .collect::<Option<Vec<_>>>()?;
        let first = trials.iter().find(|trial| trial.matched);
        let sites: Vec<_> = trials
            .iter()
            .filter_map(|trial| trial.binding.as_ref().map(|(node, _)| *node))
            .collect();
        if !sites.is_empty() {
            if sites.len() != forms.len() {
                return None;
            }
            let selected = first
                .and_then(|t| t.binding.as_ref())
                .map(|(_, v)| v.clone());
            self.bind_sites(&sites, selected)?;
        }
        Some(first.is_some())
    }

    /// A named tuple pattern compares every component of the one resolved
    /// constant. A mismatch cannot hide missing evidence on another field.
    fn named_tuple(&self, pattern: &Node, subject: &Node, items: &[Scalar]) -> Option<bool> {
        let literal = self.constant_literal(pattern)?;
        let fields = literal.items.as_deref()?;
        let table = self.profile.node_observations.as_ref().and_then(|roles| {
            self.facts
                .body
                .function
                .extensions
                .as_ref()?
                .get(&roles.extension)
        });
        if !self.profile.tuple_patterns
            || !self.profile.ordered_patterns
            || subject.kind != NodeKind::Tuple
            || pattern.ty != subject.ty
            || pattern.synthetic
            || self.facts.adjusted_of(pattern)
            || pattern.definition.is_some()
            || pattern.label.is_some()
            || !pattern.children.is_empty()
            || table.is_some_and(|t| !t.is_object() || t.get(&pattern.id).is_some())
            || literal.kind != "tuple"
            || literal.value.is_some()
            || literal.fields.is_some()
            || literal.variant.is_some()
            || !(2..=MAX_PARTS).contains(&items.len())
            || fields.len() != items.len()
            || subject.children.len() != items.len()
        {
            return None;
        }
        let mut matched = true;
        for ((id, field), value) in subject.children.iter().zip(fields).zip(items) {
            let part = self.facts.body.node(id).ok()?;
            if self.kind(part)? != Kind::Bool || !matches!(value, Scalar::Bool(_)) {
                return None;
            }
            matched &= super::decode(field, Kind::Bool)? == *value;
        }
        Some(matched)
    }

    fn candidate(&self, tuple: &Node, subject: &Node, items: &[Scalar]) -> Option<Candidate<'a>> {
        if !self.plain(tuple)
            || tuple.kind != NodeKind::PatternTuple
            || tuple.ty != subject.ty
            || tuple.children.len() != items.len()
        {
            return None;
        }

        let mut trial = Candidate {
            matched: true,
            binding: None,
        };
        for ((pat, arg), value) in tuple.children.iter().zip(&subject.children).zip(items) {
            let part = self.facts.body.node(pat).ok()?;
            let field = self.facts.body.node(arg).ok()?;
            if part.ty != field.ty {
                return None;
            }
            if part.kind == NodeKind::PatternBinding {
                if trial.binding.is_some()
                    || !part.children.is_empty()
                    || part.definition.is_some()
                    || part.label.is_some()
                    || part.value.is_some()
                {
                    return None;
                }
                self.kind(field)?;
                trial.binding = Some((part, value.clone()));
            } else {
                trial.matched &= self.slot(part, field, value)?;
            }
        }
        Some(trial)
    }

    pub(super) fn slot(&self, part: &Node, field: &Node, value: &Scalar) -> Option<bool> {
        if part.kind == NodeKind::PatternWildcard && part.children.is_empty() && self.plain(part) {
            return Some(true);
        }
        let options = match part.kind {
            NodeKind::PatternOr
                if self.plain(part) && (2..=MAX_PARTS).contains(&part.children.len()) =>
            {
                part.children.as_slice()
            }
            NodeKind::PatternLiteral | NodeKind::PatternRange => std::slice::from_ref(&part.id),
            _ => return None,
        };
        for id in options {
            let test = self.facts.body.node(id).ok()?;
            if !matches!(test.kind, NodeKind::PatternLiteral | NodeKind::PatternRange) {
                return None;
            }
            if self.accepts(test, field, value)? {
                return Some(true);
            }
        }
        Some(false)
    }

    pub(super) fn plain(&self, node: &Node) -> bool {
        !node.synthetic
            && node.value.is_none()
            && node.definition.is_none()
            && node.label.is_none()
            && node.modifiers.is_empty()
            && self.facts.reference(node).is_none()
            && !self.facts.adjusted_of(node)
    }
}

#[cfg(test)]
mod constants;

#[cfg(test)]
mod tests {
    use super::super::tests::{expression, profile};
    use super::super::{ExactValue, result};
    use crate::cpg::bounds::scalars::test_support::with_facts;
    use crate::cpg::model::Document;
    use serde_json::{Value, json};

    fn node(id: &str, kind: &str, children: &[&str]) -> Value {
        let ty = match kind {
            "tuple" | "pattern_tuple" => "pair",
            "pattern_or" if id == "forms" => "pair",
            "pattern_condition" => "truth",
            _ => "type:u32",
        };
        let mut node = json!({"id":id,"kind":kind,"type":ty,"children":children,
            "original_kind":kind,"provenance":{"origin":"source"}});
        if kind == "pattern_binding" {
            node["binding_mode"] = json!("value");
        }
        node
    }

    fn number(id: &str, kind: &str, n: i32) -> Value {
        let mut node = node(id, kind, &[]);
        node["value"] = json!({"kind":"integer","value":n.to_string()});
        node
    }

    fn branches(condition: bool) -> Vec<Value> {
        if condition {
            vec![
                node("choose", "if", &["test", "hit", "miss"]),
                node("test", "pattern_condition", &["forms", "input"]),
            ]
        } else {
            let mut fallback = node("default", "pattern_wildcard", &[]);
            fallback["type"] = json!("pair");
            vec![
                node("choose", "match", &["input", "arm", "else"]),
                node("arm", "match_arm", &["forms", "hit"]),
                node("else", "match_arm", &["default", "miss"]),
                fallback,
            ]
        }
    }

    fn bindings(body: &mut Value) {
        body["symbols"] = json!([{"id":"s","name":"v","kind":"local","scope":"arm",
            "node":"capture","mutable":false,"type":"type:u32"}]);
        body["refs"] = json!([
            {"node":"again","status":"resolved","target":{"kind":"symbol","id":"s"}},
            {"node":"hit","status":"resolved","target":{"kind":"symbol","id":"s"}}
        ]);
        body["accesses"] = json!([
            {"node":"capture","symbol":"s","mode":"write"},
            {"node":"again","symbol":"s","mode":"write"},
            {"node":"hit","symbol":"s","mode":"read"}
        ]);
    }

    fn fixture(condition: bool) -> Value {
        let mut doc = expression("add", 1, 2);
        let types = doc["unit"]["types"].as_array_mut().unwrap();
        types.push(json!({"id":"pair","spelling":"pair","kind":"tuple",
            "items":["type:u32","type:u32"]}));
        types.push(json!({"id":"truth","spelling":"truth","kind":"bool","key":"example:bool"}));
        let body = &mut doc["unit"]["functions"][1];
        let mut nodes = vec![
            node("top.block", "block", &["choose"]),
            node("input", "tuple", &["a", "b"]),
            number("a", "literal", 1),
            number("b", "literal", 2),
            node("forms", "pattern_or", &["first", "second"]),
            node("first", "pattern_tuple", &["capture", "right"]),
            node("second", "pattern_tuple", &["left", "again"]),
            node("capture", "pattern_binding", &[]),
            node("again", "pattern_binding", &[]),
            node("right", "pattern_wildcard", &[]),
            node("left", "pattern_wildcard", &[]),
            node("hit", "identifier", &[]),
            number("miss", "literal", 9),
        ];
        nodes.extend(branches(condition));
        body["nodes"] = Value::Array(nodes);
        bindings(body);
        doc
    }

    fn check(doc: Value, enabled: bool, expected: Option<i32>) {
        let mut contract = profile();
        contract.types.insert("example:bool".to_owned());
        let contract = super::super::PureExpressions {
            local_bindings: true,
            ordered_patterns: true,
            tuple_patterns: enabled,
            ..contract
        };
        let parsed: Document = serde_json::from_value(doc).unwrap();
        with_facts(&parsed, "top", |facts| {
            let want =
                expected.map(|n| ("top.block".to_owned(), ExactValue::Integer(n.to_string())));
            assert_eq!(result(facts, &contract), want);
        });
    }

    #[test]
    fn the_first_successful_alternative_owns_the_binding() {
        for conditional in [false, true] {
            check(fixture(conditional), false, None);
            check(fixture(conditional), true, Some(1));
            let mut reversed = fixture(conditional);
            let nodes = &mut reversed["unit"]["functions"][1]["nodes"];
            nodes[5]["children"] = json!(["right", "capture"]);
            nodes[6]["children"] = json!(["again", "left"]);
            check(reversed, true, Some(2));
        }
    }

    #[test]
    fn a_failed_alternative_cannot_leak_its_tentative_binding() {
        for conditional in [false, true] {
            let mut doc = fixture(conditional);
            doc["unit"]["functions"][1]["nodes"][9] = number("right", "pattern_literal", 7);
            check(doc.clone(), true, Some(2));
            doc["unit"]["functions"][1]["nodes"][10] = number("left", "pattern_literal", 8);
            check(doc, true, Some(9));
        }
    }

    #[test]
    fn unknown_input_tests_and_ambiguous_writes_block_fallback() {
        for (path, bad) in [
            ("/refs/0/target/id", json!("other")),
            ("/refs/0/status", json!("dependent")),
            ("/accesses/1/mode", json!("read")),
            ("/nodes/8/binding_mode", json!("ref")),
            ("/nodes/9/kind", json!("pattern_literal")),
            ("/nodes/3/value", Value::Null),
            ("/nodes/5/children", json!(["capture"])),
        ] {
            let mut doc = fixture(false);
            *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = bad;
            check(doc, true, None);
        }
        let mut doc = fixture(false);
        let accesses = doc["unit"]["functions"][1]["accesses"]
            .as_array_mut()
            .unwrap();
        accesses.push(json!({"node":"miss","symbol":"s","mode":"write"}));
        check(doc, true, None);
    }

    #[test]
    fn a_nested_literal_alternative_can_reject_the_first_value() {
        let mut doc = fixture(false);
        let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
        nodes[9] = node("right", "pattern_or", &["low", "high"]);
        nodes.push(number("low", "pattern_literal", 0));
        nodes.push(number("high", "pattern_literal", 2));
        check(doc.clone(), true, Some(1));
        let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
        *nodes.last_mut().unwrap() = number("high", "pattern_literal", 3);
        check(doc, true, Some(2));
    }

    #[test]
    fn a_single_tuple_pattern_matches_without_introducing_a_binding() {
        for conditional in [true, false] {
            let mut doc = fixture(conditional);
            let f = &mut doc["unit"]["functions"][1];
            f["symbols"] = json!([]);
            f["accesses"] = json!([]);
            f["refs"] = json!([]);
            let nodes = f["nodes"].as_array_mut().unwrap();
            nodes[4] = node("forms", "pattern_tuple", &["left", "right"]);
            nodes[10] = number("left", "pattern_literal", 1);
            nodes[11] = number("hit", "literal", 7);
            nodes.drain(5..9);
            check(doc.clone(), true, Some(7));
            doc["unit"]["functions"][1]["nodes"][6]["value"]["value"] = json!("3");
            check(doc, true, Some(9));
        }
    }

    #[test]
    fn every_alternative_must_agree_on_the_tuple_shape_and_binding_count() {
        for (i, key, bad) in [
            (3, "type", json!("truth")),
            (4, "type", json!("truth")),
            (4, "children", json!(["first"])),
            (9, "kind", json!("pattern_binding")),
            (9, "kind", json!("pattern_tuple")),
        ] {
            let mut doc = fixture(true);
            doc["unit"]["functions"][1]["nodes"][i][key] = bad;
            check(doc, true, None);
        }
        let mut partial = fixture(true);
        let f = &mut partial["unit"]["functions"][1];
        f["nodes"][8] = node("again", "pattern_wildcard", &[]);
        f["refs"].as_array_mut().unwrap().remove(0);
        f["accesses"].as_array_mut().unwrap().remove(1);
        check(partial, true, None);

        let mut doc = fixture(true);
        doc["unit"]["functions"][1]["nodes"][1] = number("input", "literal", 1);
        check(doc, true, None);
    }

    #[test]
    fn an_unsupported_nested_alternative_blocks_the_later_tuple() {
        let mut doc = fixture(false);
        let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
        nodes[9] = node("right", "pattern_or", &["low", "any"]);
        nodes.push(number("low", "pattern_literal", 0));
        nodes.push(node("any", "pattern_wildcard", &[]));
        check(doc, true, None);
    }
}
