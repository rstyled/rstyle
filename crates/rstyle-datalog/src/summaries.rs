//! Compose conditional effects over the Datalog value graph. Each case is a
//! conjunction. Different paths to the same operation remain alternatives.
//! Use a worklist of finite facts instead of unrolling recursive call chains.

mod inputs;
mod origins;
mod output;
mod scope;
mod worklist;

use datafox::{Atom, FactStore, Program};
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;

use crate::paths::{Applied, Frame, Link, Operand};
use inputs::Inputs;
use origins::Origins;
use worklist::Worklist;

// Every node ID, including a body entry, is relative to its enclosing function.
type Point<'a> = (&'a str, &'a str);
type Position = i64;
type Binding = (Position, bool);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Condition<'a> {
    test: Point<'a>,
    truth: bool,
    // The boolean formal (if known) in the *current* caller's coordinate system.
    binding: Option<Binding>,
    operand: Operand<'a>,
}

#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Conditions<'a> {
    // Evidence belongs to one accepted alternative, never to its subsumption key.
    frame: Link,
    tests: BTreeSet<Condition<'a>>,
    widened_by: Option<&'a str>,
}

impl<'a> Conditions<'a> {
    // Specializing a formal to a constant either discharges its test or
    // rules out the case. Retain the source test for opaque predicates.
    fn require(&mut self, condition: Condition<'a>) -> bool {
        if let Some((pos, truth)) = condition.binding {
            if pos == -1 {
                return truth;
            }
            if self.tests.iter().any(|c| c.binding == Some((pos, !truth))) {
                return false;
            }
        }
        self.tests.insert(condition);
        true
    }

    fn with(&self, other: &Self) -> Option<Self> {
        let mut combined = self.clone();
        combined.widened_by = self.widened_by.or(other.widened_by);
        other
            .tests
            .iter()
            .all(|&c| combined.require(c))
            .then_some(combined)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Effect<'a> {
    kind: &'a str,
    detail: &'a str,
    source: Point<'a>,
    // Application replaces Case.subject. Keep the original operand so two
    // paths from different argument slots cannot share an unrelated frame.
    source_subject: Subject<'a>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Subject<'a> {
    Local(&'a str),
    Argument(Position, &'a str),
    // A captured enclosing formal has no argument slot on the closure call.
    Capture(Position),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Case<'a> {
    site: Point<'a>,
    subject: Subject<'a>,
    effect: Effect<'a>,
}

impl<'a> Case<'a> {
    fn local(site: Point<'a>, subject: Subject<'a>, kind: &'a str, detail: &'a str) -> Self {
        let effect = Effect {
            kind,
            detail,
            source: site,
            source_subject: subject,
        };
        Self {
            site,
            subject,
            effect,
        }
    }

    fn formals(
        &self,
        origins: &Origins<'a>,
        guards: &Conditions<'a>,
    ) -> Vec<(Position, Conditions<'a>)> {
        // A call can return an owned value without its caller returning it.
        // Only an actual enclosing return creates that transfer.
        if self.effect.kind == "transfers"
            && self.effect.detail == "return"
            && !matches!(self.subject, Subject::Local(_))
        {
            return Vec::new();
        }
        match self.subject {
            Subject::Capture(pos) => vec![(pos, guards.clone())],
            Subject::Local(node) | Subject::Argument(_, node) => {
                origins.at((self.site.0, node), guards)
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Analysis<'a> {
    pub cases: Vec<Applied<'a>>,
    pub frames: Vec<Frame<'a>>,
    pub facts: Vec<Atom>,
    pub widened_functions: Vec<String>,
    affected: BTreeMap<String, String>,
}

impl Analysis<'_> {
    pub fn reject_widened(&self, program: Program, limit: NonZeroUsize) -> (Program, Vec<String>) {
        if self.affected.is_empty() {
            return (program, Vec::new());
        }
        let mut errors = Vec::new();
        let mut selected = Program::default();
        for (index, query) in program.queries.iter().enumerate() {
            if let Some(error) = self.strict_error(&program, index, limit) {
                errors.push(error);
            } else {
                selected.queries.push(query.clone());
            }
        }
        if errors.is_empty() {
            return (program, errors);
        }
        // Exclude rules used only by rejected queries before they can evaluate
        // aggregates over widened data and abort independent queries.
        let needed = program.needed(selected.used().iter().map(String::as_str));
        selected.rules = program
            .rules
            .into_iter()
            .filter(|rule| needed.contains(&rule.head.predicate))
            .collect();
        selected.facts = program
            .facts
            .into_iter()
            .filter(|fact| needed.contains(&fact.predicate))
            .collect();
        (selected, errors)
    }

    fn strict_error(&self, program: &Program, index: usize, limit: NonZeroUsize) -> Option<String> {
        let name = scope::offender(program, &program.queries[index], &self.affected)?;
        Some(format!(
            "query {}: conditional summary in {name} exceeds {limit} incomparable guard sets for one fact (alternative_budget)",
            index + 1
        ))
    }
}

pub(super) fn derive<'a>(
    store: &'a impl FactStore,
    program: &'a Program,
    limit: NonZeroUsize,
) -> Result<Analysis<'a>, String> {
    let used = program.used();
    let inputs = Inputs::load(store, used.iter().any(|p| crate::paths::summary_output(p)));
    let origins = Origins::derive(store, &inputs, limit);
    let seeds = inputs.seeds(store, program)?;
    let mut work = Effects {
        queue: Worklist::new(seeds.len(), limit),
        frames: used.contains(crate::paths::FRAMES).then(Vec::new),
    };
    for case in seeds {
        inputs.enqueue(&mut work, (case, "effect"), Conditions::default());
    }
    while let Some((case, guards)) = work.queue.pop() {
        for formal in case.formals(&origins, &guards) {
            inputs.apply(&mut work, case, formal);
        }
    }
    let mut result = output::rows(&inputs, &origins, work.queue, program);
    result.frames = work.frames.unwrap_or_default();
    Ok(result)
}

struct Effects<'a> {
    queue: Worklist<'a, Case<'a>>,
    frames: Option<Vec<Frame<'a>>>,
}

impl<'a> Inputs<'a> {
    fn enqueue(
        &self,
        work: &mut Effects<'a>,
        (case, kind): (Case<'a>, &'a str),
        guards: Conditions<'a>,
    ) {
        let Some(&entry) = self.entries.get(&case.site) else {
            return;
        };
        let Some(mut bound) = self.at_site(case.site, guards) else {
            return;
        };
        let next = bound.frame;
        bound.frame = work
            .frames
            .as_ref()
            .and_then(|frames| NonZeroUsize::new(frames.len() + 1));
        if work.queue.insert(case, bound, case.site.0)
            && let Some(frames) = &mut work.frames
        {
            frames.push(Frame {
                at: (case.site.0, entry, case.site.1),
                kind,
                next,
            });
        }
    }

    fn at_site(&self, site: Point<'a>, mut guards: Conditions<'a>) -> Option<Conditions<'a>> {
        self.guards
            .get(&site)
            .into_iter()
            .flatten()
            .all(|&guard| guards.require(guard))
            .then_some(guards)
    }

    fn apply(
        &self,
        work: &mut Effects<'a>,
        case: Case<'a>,
        (pos, guards): (Position, Conditions<'a>),
    ) {
        let body = (case.site.0, self.entries[&case.site]);
        for &(site, mode) in self.callers.get(&body).into_iter().flatten() {
            if mode != "call" {
                let applied = Case {
                    site,
                    subject: Subject::Capture(pos),
                    ..case
                };
                self.enqueue(work, (applied, mode), guards.clone());
            } else if let Some(args) = self.arguments.get(&(site, pos))
                && let Some(bound) = self.instantiate(&guards, body.0, site)
            {
                for &arg in args {
                    let applied = Case {
                        site,
                        subject: Subject::Argument(pos, arg),
                        ..case
                    };
                    self.enqueue(work, (applied, mode), bound.clone());
                }
            }
        }
    }

    fn instantiate(
        &self,
        guards: &Conditions<'a>,
        callee: &'a str,
        site: Point<'a>,
    ) -> Option<Conditions<'a>> {
        let mut result = Conditions {
            frame: guards.frame,
            widened_by: guards.widened_by,
            ..Conditions::default()
        };
        for guard in &guards.tests {
            let actual = |pos| {
                let [arg] = self.arguments.get(&(site, pos))?.as_slice() else {
                    return None;
                };
                Some(*arg)
            };
            let binding = guard
                .binding
                .and_then(|(pos, truth)| self.binding((site.0, actual(pos)?), truth));
            let operand = self.paths.as_ref().map_or(Operand::Unknown, |paths| {
                paths.substitute(guard.operand, (site.0, callee), actual)
            });
            if !result.require(Condition {
                binding,
                operand,
                ..*guard
            }) {
                return None;
            }
        }
        Some(result)
    }
}
