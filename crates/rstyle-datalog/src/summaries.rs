//! Compose conditional effects over the Datalog value graph. Each case is a
//! conjunction. Different paths to the same operation remain alternatives.
//! Use a worklist of finite facts instead of unrolling recursive call chains.

mod inputs;
mod origins;
mod output;
mod worklist;

use datafox::{Atom, FactStore, Program};
use std::collections::BTreeSet;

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
}

#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Conditions<'a>(BTreeSet<Condition<'a>>);

impl<'a> Conditions<'a> {
    // Specializing a formal to a constant either discharges its test or
    // rules out the case. Retain the source test for opaque predicates.
    fn require(&mut self, condition: Condition<'a>) -> bool {
        if let Some((pos, truth)) = condition.binding {
            if pos == -1 {
                return truth;
            }
            if self.0.iter().any(|c| c.binding == Some((pos, !truth))) {
                return false;
            }
        }
        self.0.insert(condition);
        true
    }

    fn with(&self, other: &Self) -> Option<Self> {
        let mut combined = self.clone();
        other
            .0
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

pub(super) fn derive(store: &impl FactStore, program: &Program) -> Result<Vec<Atom>, String> {
    let inputs = Inputs::load(store);
    let origins = Origins::derive(store, &inputs)?;
    let seeds = inputs.seeds(store, program)?;
    let mut work = Worklist::with_capacity(seeds.len());
    for case in seeds {
        inputs.enqueue(&mut work, case, Conditions::default())?;
    }
    while let Some((case, guards)) = work.pop() {
        for formal in case.formals(&origins, &guards) {
            inputs.apply(&mut work, case, formal)?;
        }
    }
    Ok(output::rows(&inputs, &origins, work))
}

impl<'a> Inputs<'a> {
    fn enqueue(
        &self,
        work: &mut Worklist<'a, Case<'a>>,
        case: Case<'a>,
        guards: Conditions<'a>,
    ) -> Result<(), String> {
        if self.entries.contains_key(&case.site)
            && let Some(guards) = self.at_site(case.site, guards)
        {
            work.insert(case, guards)?;
        }
        Ok(())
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
    ) -> Result<(), String> {
        let body = (case.site.0, self.entries[&case.site]);
        for &(site, mode) in self.callers.get(&body).into_iter().flatten() {
            if mode != "call" {
                let applied = Case {
                    site,
                    subject: Subject::Capture(pos),
                    ..case
                };
                self.enqueue(work, applied, guards.clone())?;
            } else if let Some(args) = self.arguments.get(&(site, pos))
                && let Some(bound) = self.instantiate(&guards, site)
            {
                for &arg in args {
                    let applied = Case {
                        site,
                        subject: Subject::Argument(pos, arg),
                        ..case
                    };
                    self.enqueue(work, applied, bound.clone())?;
                }
            }
        }
        Ok(())
    }

    fn instantiate(&self, guards: &Conditions<'a>, site: Point<'a>) -> Option<Conditions<'a>> {
        let mut result = Conditions::default();
        for guard in &guards.0 {
            let binding = guard.binding.and_then(|(pos, truth)| {
                let [actual] = self.arguments.get(&(site, pos))?.as_slice() else {
                    return None;
                };
                self.binding((site.0, actual), truth)
            });
            if !result.require(Condition { binding, ..*guard }) {
                return None;
            }
        }
        Some(result)
    }
}
