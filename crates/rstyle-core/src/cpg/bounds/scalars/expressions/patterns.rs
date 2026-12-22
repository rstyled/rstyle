//! Ordered scalar matches. A pattern with insufficient evidence blocks every
//! later arm. A wildcard can only follow a proven mismatch.

use super::{Evaluator, Kind, Node, NodeKind, Scalar, TypeKind, fits};

enum Scrutinee<'a> {
    Value(Scalar),
    LocalTuple,
    Unit(&'a str),
    Product(super::destructure::Payload<'a>),
    Nested(super::constructors::Nested<'a>),
}

impl<'a> Evaluator<'_, '_, 'a> {
    fn match_subject(&self, subject: &Node, depth: usize) -> Option<Scrutinee<'a>> {
        match (subject.kind, self.facts.ty(subject)?.kind) {
            (NodeKind::Identifier, TypeKind::Tuple | TypeKind::Unit) => {
                self.tuple_local(subject)?;
                Some(Scrutinee::LocalTuple)
            }
            (NodeKind::RecordConstruction, _) => {
                self.record_subject(subject, depth).map(Scrutinee::Value)
            }
            (_, TypeKind::Sum) if self.standard_tuple(subject) => {
                self.nested_subject(subject, depth).map(Scrutinee::Nested)
            }
            (NodeKind::Call, TypeKind::Record | TypeKind::Sum) => {
                self.closed_product(subject, depth).map(Scrutinee::Product)
            }
            (_, TypeKind::Sum) => self
                .unit_variant(subject, NodeKind::Identifier)
                .map(Scrutinee::Unit),
            _ => self.scrutinee(subject, depth).map(Scrutinee::Value),
        }
    }

    pub(super) fn match_value(&self, node: &Node, depth: usize) -> Option<Scalar> {
        if !self.profile.ordered_patterns || !node.modifiers.is_empty() {
            return None;
        }
        let (subject, arms) = node.children.split_first()?;
        let subject = self.facts.body.node(subject).ok()?;
        let value = self.match_subject(subject, depth)?;
        for id in arms {
            let arm = self.facts.body.node(id).ok()?;
            let [pattern, body] = arm.children.as_slice() else {
                return None;
            };
            if arm.kind != NodeKind::MatchArm
                || arm.synthetic
                || !arm.modifiers.is_empty()
                || self.facts.adjusted_of(arm)
                || self.facts.reference(arm).is_some()
            {
                return None;
            }
            let pattern = self.facts.body.node(pattern).ok()?;
            let mut scope = self.clone();
            let matched = match &value {
                Scrutinee::Value(value) => scope.select_pattern(pattern, subject, value)?,
                Scrutinee::LocalTuple => scope.entire_tuple(pattern, subject)?,
                Scrutinee::Product(payload) => scope.match_product(pattern, subject, payload)?,
                Scrutinee::Nested(payload) => scope.match_nested(pattern, subject, payload)?,
                Scrutinee::Unit(tag) if pattern.ty == subject.ty => {
                    self.unit_variant(pattern, NodeKind::PatternConstructor)? == *tag
                }
                _ => return None,
            };
            if !matched {
                continue;
            }
            let body = self.facts.body.node(body).ok()?;
            if body.ty != node.ty {
                return None;
            }
            return scope.value(body, depth);
        }
        None
    }

    // A childless pattern alone does not prove a gap. The producer must
    // explicitly observe a single rest at the beginning, including at width zero.
    fn entire_tuple(&self, pattern: &Node, subject: &Node) -> Option<bool> {
        let fields = self.field_observation(pattern)?;
        (pattern.kind == NodeKind::PatternTuple
            && pattern.ty == subject.ty
            && pattern.children.is_empty()
            && pattern.members.is_none()
            && self.plain(pattern)
            && fields.len() == 1
            && fields.get("rest_index")?.as_u64()? == 0)
            .then_some(true)
    }

    fn select_pattern(&mut self, pattern: &Node, subject: &Node, value: &Scalar) -> Option<bool> {
        if let Scalar::Record(items) = value {
            return self.match_record(pattern, subject, items);
        }
        if let Scalar::Tuple(items) = value {
            return self.match_tuple(pattern, subject, items);
        }
        let matched = self.accepts(pattern, subject, value)?;
        if matched && pattern.kind == NodeKind::PatternBinding {
            self.bind(pattern, value.clone())?;
        }
        Some(matched)
    }

    pub(super) fn accepts(&self, pattern: &Node, subject: &Node, value: &Scalar) -> Option<bool> {
        let test = match (pattern.kind, pattern.children.as_slice()) {
            (NodeKind::PatternBinding, [inner])
                if self.profile.local_bindings
                    && pattern.binding_mode.as_deref() == Some("value")
                    && pattern.modifiers.is_empty()
                    && pattern.ty == subject.ty =>
            {
                self.kind(pattern)?;
                self.facts.body.node(inner).ok()?
            }
            _ => pattern,
        };
        if test.ty != subject.ty {
            return None;
        }
        let kind = self.kind(test)?;
        match test.kind {
            NodeKind::PatternWildcard if test.children.is_empty() && test.modifiers.is_empty() => {
                Some(true)
            }
            NodeKind::PatternLiteral => Some(self.pattern_literal(test, subject)? == *value),
            NodeKind::PatternRange if matches!(kind, Kind::Int(_) | Kind::Char) => {
                let Scalar::Int(n) = value else { return None };
                self.in_range(test, subject, *n)
            }
            _ => None,
        }
    }

    fn pattern_literal(&self, node: &Node, subject: &Node) -> Option<Scalar> {
        if node.kind != NodeKind::PatternLiteral
            || !node.children.is_empty()
            || !node.modifiers.is_empty()
            || node.ty != subject.ty
        {
            return None;
        }
        let kind = self.kind(node)?;
        let value = self.pattern_constant(node, kind)?;
        fits(&value, kind).then_some(value)
    }

    fn in_range(&self, range: &Node, subject: &Node, n: i128) -> Option<bool> {
        let bound = |id: &str| {
            let node = self.facts.body.node(id).ok()?;
            match self.pattern_literal(node, subject)? {
                Scalar::Int(x) => Some(x),
                _ => None,
            }
        };
        let flags = range.modifiers.as_slice();
        match (range.children.as_slice(), flags) {
            ([low, high], []) => Some((bound(low)?..bound(high)?).contains(&n)),
            ([low, high], [end]) if end == "inclusive" => {
                Some((bound(low)?..=bound(high)?).contains(&n))
            }
            ([low], [side]) if side == "lower_only" => Some(n >= bound(low)?),
            ([high], [side]) if side == "upper_only" => Some(n < bound(high)?),
            ([high], [side, end]) if side == "upper_only" && end == "inclusive" => {
                Some(n <= bound(high)?)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{expression, profile};
    use super::super::{ExactValue, result};
    use crate::cpg::bounds::scalars::test_support::with_facts;
    use crate::cpg::model::Document;
    use serde_json::{Value, json};

    fn node(id: &str, kind: &str, children: &[&str]) -> Value {
        json!({"id":id,"kind":kind,"children":children,"type":"type:u32",
               "original_kind":kind,"provenance":{"origin":"source"}})
    }

    fn number(id: &str, kind: &str, n: i32) -> Value {
        let mut part = node(id, kind, &[]);
        part["value"] = json!({"kind":"integer","value":n.to_string()});
        part
    }

    fn case(n: i32, bounds: &[&str], flags: &[&str]) -> Value {
        let mut doc = expression("add", 7, 9);
        let mut range = node("range", "pattern_range", bounds);
        range["modifiers"] = json!(flags);
        doc["unit"]["functions"][1]["nodes"] = json!([
            node("top.block", "block", &["choice"]),
            node("choice", "match", &["n", "first", "last"]),
            number("n", "literal", n),
            node("first", "match_arm", &["range", "hit"]),
            range,
            number("hit", "literal", 7),
            node("last", "match_arm", &["any", "miss"]),
            node("any", "pattern_wildcard", &[]),
            number("miss", "literal", 9),
            number("low", "pattern_literal", -5),
            number("high", "pattern_literal", 2)
        ]);
        doc
    }

    fn check(doc: Value, enabled: bool, expected: Option<i32>) {
        let parsed: Document = serde_json::from_value(doc).unwrap();
        let mut contract = profile();
        contract.ordered_patterns = enabled;
        contract.node_observations = Some(super::super::observations::roles());
        contract.local_bindings = true;
        with_facts(&parsed, "top", |facts| {
            let want =
                expected.map(|v| ("top.block".to_owned(), ExactValue::Integer(v.to_string())));
            assert_eq!(result(facts, &contract), want);
        });
    }

    #[test]
    fn observed_endpoints_must_be_unique_and_in_the_correct_role() {
        let mut doc = case(-5, &["low"], &["lower_only"]);
        let f = &mut doc["unit"]["functions"][1];
        f["extensions"] =
            json!({"example:node-data":{"low":{"value":{"kind":"integer","value":"-5"}}}});
        check(doc.clone(), true, None);
        let nodes = &mut doc["unit"]["functions"][1]["nodes"];
        let low = nodes
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|n| n["id"] == "low")
            .unwrap();
        low.as_object_mut().unwrap().remove("value");
        check(doc.clone(), true, Some(7));
        doc["unit"]["functions"][1]["extensions"]["example:node-data"]["low"] =
            json!({"binary": {"kind":"integer","value":"-5"}});
        check(doc, true, None);
    }

    #[test]
    fn endpoints_and_roles_change_the_selected_arm() {
        let both = &["low", "high"];
        check(case(-5, both, &[]), true, Some(7));
        check(case(-6, both, &[]), true, Some(9));
        check(case(2, both, &[]), true, Some(9));
        check(case(2, both, &["inclusive"]), true, Some(7));
        check(case(2, &["high"], &["upper_only"]), true, Some(9));
        check(
            case(2, &["high"], &["upper_only", "inclusive"]),
            true,
            Some(7),
        );
        check(case(3, &["high"], &["lower_only"]), true, Some(7));
        check(case(3, &["high"], &["upper_only"]), true, Some(9));
    }

    #[test]
    fn a_wildcard_cannot_resolve_missing_evidence_in_an_earlier_arm() {
        let both = &["low", "high"];
        check(case(0, both, &[]), false, None);
        check(case(0, &["high"], &[]), true, None);
        check(case(0, &["high"], &["lower_only", "inclusive"]), true, None);
        let base = case(0, both, &[]);
        for (i, key, bad) in [
            (3, "children", json!(["range", "guard", "hit"])),
            (4, "kind", json!("pattern_tuple")),
            (9, "value", Value::Null),
            (9, "value", json!({"kind":"integer","value":"-129"})),
            (10, "type", json!("other")),
        ] {
            let mut doc = base.clone();
            let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
            nodes.push(node("guard", "match_guard", &[]));
            nodes[i][key] = bad;
            check(doc, true, None);
        }
    }

    #[test]
    fn first_match_wins_without_evaluating_an_unselected_body() {
        let mut doc = case(-5, &["low", "high"], &[]);
        let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
        nodes[4] = number("range", "pattern_literal", -5);
        nodes[8]["value"] = Value::Null;
        check(doc.clone(), true, Some(7));
        doc["unit"]["functions"][1]["nodes"][1]["children"] = json!(["n", "last", "first"]);
        check(doc, true, None);
    }

    #[test]
    fn an_arm_binding_requires_the_resolved_symbol_for_the_selected_subject() {
        let mut doc = case(-2, &["low", "high"], &[]);
        let f = &mut doc["unit"]["functions"][1];
        let mut binding = node("binding", "pattern_binding", &["range"]);
        binding["binding_mode"] = json!("value");
        f["nodes"].as_array_mut().unwrap().push(binding);
        f["nodes"][3]["children"] = json!(["binding", "hit"]);
        f["nodes"][5] = node("hit", "identifier", &[]);
        f["symbols"] = json!([
            {"id":"s","name":"v","kind":"local","scope":"first","node":"binding","mutable":false,"type":"type:u32"}
        ]);
        f["refs"] = json!([{"node":"hit","status":"resolved","target":{"kind":"symbol","id":"s"}}]);
        f["accesses"] = json!([{"node":"binding","symbol":"s","mode":"write"},{"node":"hit","symbol":"s","mode":"read"}]);
        check(doc.clone(), true, Some(-2));
        doc["unit"]["functions"][1]["refs"][0]["target"]["id"] = json!("other");
        check(doc, true, None);
    }

    #[test]
    fn an_invalid_arm_or_an_unmatched_subject_does_not_choose_a_default_value() {
        for (index, key, bad) in [
            (3, "synthetic", json!(true)),
            (3, "modifiers", json!(["guarded"])),
            (4, "type", json!("different")),
            (5, "type", json!("different")),
        ] {
            let mut doc = case(0, &["low", "high"], &[]);
            doc["unit"]["functions"][1]["nodes"][index][key] = bad;
            check(doc, true, None);
        }
        let mut doc = case(3, &["low", "high"], &[]);
        let nodes = &mut doc["unit"]["functions"][1]["nodes"];
        nodes[7] = number("any", "pattern_literal", 4);
        check(doc, true, None);
    }
}
