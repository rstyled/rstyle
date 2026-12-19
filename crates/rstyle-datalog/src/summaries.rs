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

use crate::paths::{Applied, Operand};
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
    let inputs = Inputs::load(store, program.used().contains(crate::paths::SUMMARY_OUTPUT));
    let origins = Origins::derive(store, &inputs, limit);
    let seeds = inputs.seeds(store, program)?;
    let mut work = Worklist::new(seeds.len(), limit);
    for case in seeds {
        inputs.enqueue(&mut work, case, Conditions::default());
    }
    while let Some((case, guards)) = work.pop() {
        for formal in case.formals(&origins, &guards) {
            inputs.apply(&mut work, case, formal);
        }
    }
    Ok(output::rows(&inputs, &origins, work, program))
}

impl<'a> Inputs<'a> {
    fn enqueue(&self, work: &mut Worklist<'a, Case<'a>>, case: Case<'a>, guards: Conditions<'a>) {
        if self.entries.contains_key(&case.site)
            && let Some(guards) = self.at_site(case.site, guards)
        {
            work.insert(case, guards, case.site.0);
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
        work: &mut Worklist<'a, Case<'a>>,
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
                self.enqueue(work, applied, guards.clone());
            } else if let Some(args) = self.arguments.get(&(site, pos))
                && let Some(bound) = self.instantiate(&guards, body.0, site)
            {
                for &arg in args {
                    let applied = Case {
                        site,
                        subject: Subject::Argument(pos, arg),
                        ..case
                    };
                    self.enqueue(work, applied, bound.clone());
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
