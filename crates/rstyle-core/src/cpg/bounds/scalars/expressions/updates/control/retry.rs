//! Two exhaustive alternatives share one guard expression. An explicit
//! dispatch follows a false outcome. Capture the scrutinee once so guard
//! writes cannot change the second candidate's input.

use super::{Action, Edge, Evaluator, Frame, Kind, Node, NodeKind, Program, Scalar, TypeKind};

#[derive(Clone, Copy)]
pub(super) struct Retry<'a> {
    pub(super) sites: [&'a Node; 2],
    slots: [usize; 2],
    subject: &'a Node,
    pattern: &'a Node,
    guard: &'a Node,
}

impl<'a> Evaluator<'_, '_, 'a> {
    pub(super) fn retry_pair(
        &self,
        subject: &'a Node,
        pattern: &'a Node,
        guard: &'a Node,
    ) -> Option<Retry<'a>> {
        // This proof has no rest, auxiliary lowering or hidden transfer.
        // A separate observation would need an explicit interpretation.
        if let Some(roles) = self.profile.node_observations.as_ref()
            && self
                .facts
                .body
                .function
                .extensions
                .as_ref()
                .is_some_and(|ext| ext.contains_key(&roles.extension))
        {
            return None;
        }
        let ty = self.facts.ty(subject)?;
        if subject.kind != NodeKind::Tuple
            || subject.children.len() != 2
            || !self.plain(subject)
            || ty.kind != TypeKind::Tuple
            || ty.definition.is_some()
            || !ty.modifiers.is_empty()
            || ty.items.as_ref()?.len() != 2
            || pattern.kind != NodeKind::PatternOr
            || pattern.children.len() != 2
            || !self.plain(pattern)
            || pattern.ty != subject.ty
        {
            return None;
        }
        let first = self.facts.body.child(pattern, 0).ok()?;
        let second = self.facts.body.child(pattern, 1).ok()?;
        let (primary, left) = self.retry_site(first, subject)?;
        let (alias, right) = self.retry_site(second, subject)?;
        let sites = [primary, alias];
        self.clone().bind_sites(&sites, None)?;
        Some(Retry {
            sites,
            slots: [left, right],
            subject,
            pattern,
            guard,
        })
    }

    fn retry_site(&self, form: &'a Node, subject: &'a Node) -> Option<(&'a Node, usize)> {
        if !self.plain(form)
            || form.kind != NodeKind::PatternTuple
            || form.ty != subject.ty
            || form.children.len() != 2
            || form.members.is_some()
        {
            return None;
        }
        let mut binding = None;
        for (offset, id) in form.children.iter().enumerate() {
            let part = self.facts.body.node(id).ok()?;
            let input = self.facts.body.child(subject, offset).ok()?;
            if part.ty != input.ty
                || !part.children.is_empty()
                || part.synthetic
                || !matches!(self.kind(input)?, Kind::Bool | Kind::Int(_))
            {
                return None;
            }
            match part.kind {
                NodeKind::PatternBinding if binding.is_none() => binding = Some((part, offset)),
                NodeKind::PatternWildcard if self.plain(part) => {}
                _ => return None,
            }
        }
        binding
    }

    pub(super) fn retry_guard(
        &self,
        test: &'a Node,
        (yes, no): (Edge<'a>, Edge<'a>),
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let join = self.shared_guard(test, (yes, no), plan, depth)?;
        let enter = self.retry_choices(join, no, plan, depth)?;
        self.retry_subject(enter, plan, depth)
    }

    fn shared_guard(
        &self,
        test: &'a Node,
        (yes, no): (Edge<'a>, Edge<'a>),
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let retry = plan.retry?;
        let dispatch = retry.guard.id.as_str();
        if !matches!(
            test.kind,
            NodeKind::Block | NodeKind::Operator | NodeKind::Literal | NodeKind::Identifier
        ) {
            return None;
        }
        // Only the two arm wrappers are omitted. The guard wrapper is the
        // retry decision, with distinct case and default transfers.
        plan.omitted += 2;
        let failed = Edge {
            target: dispatch,
            ..no
        };
        let guard = self.guard_chain(test, (yes, failed), plan, depth)?;
        plan.put(retry.pattern, Action::Join, Edge::normal(guard))
    }

    fn retry_choices(
        &self,
        join: &'a str,
        no: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<Edge<'a>> {
        let retry = plan.retry?;
        let first = self.facts.body.child(retry.pattern, 0).ok()?;
        let second = self.facts.body.child(retry.pattern, 1).ok()?;
        let initial = self.tuple_steps(first, Edge::normal(join), plan, depth)?;
        let other = self.tuple_steps(second, Edge::normal(join), plan, depth)?;
        let again = Edge {
            kind: "case",
            ..Edge::normal(other)
        };
        plan.put(
            retry.guard,
            Action::RetryPair(retry.sites, again),
            Edge {
                kind: "default",
                ..no
            },
        )?;
        Some(Edge {
            kind: "case",
            ..Edge::normal(initial)
        })
    }

    fn retry_subject(
        &self,
        enter: Edge<'a>,
        plan: &mut Program<'a>,
        depth: usize,
    ) -> Option<&'a str> {
        let retry = plan.retry?;
        let mut entry = plan.put(retry.subject, Action::StartPair(retry), enter)?;
        for id in retry.subject.children.iter().rev() {
            let item = self.facts.body.node(id).ok()?;
            entry = self.eager(item, (Action::Join, Edge::normal(entry)), plan, depth)?;
        }
        Some(entry)
    }

    pub(super) fn execute_retry(
        &mut self,
        (action, next): (Action<'a>, Edge<'a>),
        frame: &mut Frame,
        depth: usize,
    ) -> Option<Edge<'a>> {
        match action {
            Action::StartPair(pair) => self.start_pair(pair, frame, depth)?,
            Action::RetryPair(sites, retry) => {
                if let Some(value) = frame.pending.take() {
                    self.bind_sites(&sites, Some(value))?;
                    return Some(retry);
                }
            }
            _ => return None,
        }
        Some(next)
    }

    fn start_pair(&mut self, pair: Retry<'a>, frame: &mut Frame, depth: usize) -> Option<()> {
        let Scalar::Tuple(values) = self.scrutinee(pair.subject, depth)? else {
            return None;
        };
        let [first, second] = pair.slots;
        self.bind_sites(&pair.sites, Some(values.get(first)?.clone()))?;
        if frame.pending.replace(values.get(second)?.clone()).is_some() {
            return None;
        }
        Some(())
    }
}
