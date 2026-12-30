//! A guarded candidate and its final unguarded fallback. Only an explicitly
//! verified dispatch may retry a candidate with a different binding.
use super::super::retry::Retry;
use super::{Action, Edge, Evaluator, Lowering, Node, NodeKind, Outcomes};

struct Arms<'a> {
    subject: &'a Node,
    pattern: &'a Node,
    test: &'a Node,
    guard: &'a Node,
    hit: &'a Node,
    wildcard: &'a Node,
    miss: &'a Node,
}

impl<'a> Evaluator<'_, '_, 'a> {
    pub(in super::super) fn guarded_match(
        &self,
        node: &'a Node,
        next: Edge<'a>,
        parent: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        let lower = &mut parent.descend(1)?;
        let arms = self.guarded_arms(node)?;
        let join = lower.plan.put(node, Action::Join, next)?;
        let outcomes = self.arm_outputs(&arms, Edge::normal(join), lower)?;
        self.arm_pattern(&arms, outcomes, lower)
    }

    fn guarded_arms(&self, node: &'a Node) -> Option<Arms<'a>> {
        let parts = self.facts.body.children(node).ok()?;
        let &[subject, candidate, fallback] = parts.as_slice() else {
            return None;
        };
        let case = self.facts.body.children(candidate).ok()?;
        let other = self.facts.body.children(fallback).ok()?;
        let &[pattern, guard, hit] = case.as_slice() else {
            return None;
        };
        let &[wildcard, miss] = other.as_slice() else {
            return None;
        };
        if !wrapper(candidate, NodeKind::MatchArm)
            || !wrapper(fallback, NodeKind::MatchArm)
            || !wrapper(guard, NodeKind::MatchGuard)
            || guard.children.len() != 1
            || hit.ty != node.ty
            || miss.ty != node.ty
            || pattern.ty != subject.ty
            || wildcard.kind != NodeKind::PatternWildcard
            || !wildcard.children.is_empty()
            || wildcard.ty != subject.ty
            || wildcard.synthetic
        {
            return None;
        }
        let test = self.facts.body.child(guard, 0).ok()?;
        Some(Arms {
            subject,
            pattern,
            guard,
            test,
            hit,
            wildcard,
            miss,
        })
    }

    pub(in super::super) fn retry_inputs(&self) -> Option<Retry<'a>> {
        if !self.guards_enabled()
            || !self.profile.tuple_patterns
            || !self
                .profile
                .structured_control
                .as_ref()?
                .tuple_guard_retries
        {
            return None;
        }
        let mut candidates = self
            .facts
            .body
            .function
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Match);
        let arms = self.guarded_arms(candidates.next()?)?;
        if candidates.next().is_some() {
            return None;
        }
        self.retry_pair(arms.subject, arms.pattern, arms.guard)
    }

    fn arm_outputs(
        &self,
        arms: &Arms<'a>,
        join: Edge<'a>,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<Outcomes<'a>> {
        let hit = self.eager(arms.hit, (Action::Output(arms.hit), join), lower)?;
        let miss = self.eager(arms.miss, (Action::Output(arms.miss), join), lower)?;
        let default = lower
            .plan
            .put(arms.wildcard, Action::Join, Edge::normal(miss))?;
        let yes = Edge {
            kind: "true",
            ..Edge::normal(hit)
        };
        let no = Edge {
            kind: "false",
            ..Edge::normal(default)
        };
        Some((yes, no))
    }

    fn arm_pattern(
        &self,
        arms: &Arms<'a>,
        outcomes: Outcomes<'a>,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        if arms.pattern.kind == NodeKind::PatternOr {
            self.retry_guard(arms.test, outcomes, lower)
        } else {
            self.single_candidate(arms, outcomes, lower)
        }
    }

    fn single_candidate(
        &self,
        arms: &Arms<'a>,
        (yes, no): Outcomes<'a>,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        // The two arm wrappers and guard wrapper have no CFG vertices.
        lower.plan.omitted += 3;
        let guard = self.guard_chain(arms.test, (yes, no), lower)?;
        let default = Edge {
            kind: "default",
            ..no
        };
        self.arm_subject(arms, (Edge::normal(guard), default), lower)
    }

    fn arm_subject(
        &self,
        arms: &Arms<'a>,
        (guard, default): Outcomes<'a>,
        lower: &mut Lowering<'_, 'a>,
    ) -> Option<&'a str> {
        let (binding, input) = match arms.pattern.kind {
            NodeKind::PatternConstructor => self.constructor_inputs(arms.pattern, arms.subject)?,
            NodeKind::PatternBinding => (arms.pattern, Some(arms.subject)),
            _ => return None,
        };
        let target = self.binding_entry((arms.pattern, binding), guard.target, lower.plan)?;
        let case = Edge {
            kind: "case",
            ..Edge::normal(target)
        };
        let choice = (Action::Pattern(binding, input, case), default);
        if arms.pattern.kind == NodeKind::PatternBinding {
            self.eager(arms.subject, choice, lower)
        } else {
            self.sum_input(arms.subject, choice, lower)
        }
    }
}

fn wrapper(node: &Node, kind: NodeKind) -> bool {
    node.kind == kind && !node.synthetic && node.ty.is_none()
}
