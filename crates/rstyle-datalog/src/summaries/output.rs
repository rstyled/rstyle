//! Case IDs are local to one query and its models. A modeled operation's
//! requirements, state changes and transfers on the same operand share a key.

use super::{
    Analysis, Case, Condition, Conditions, Inputs, Origins, Point, Position, Subject, Worklist,
};
use datafox::{Atom, Program, Term, Value};
use std::collections::{BTreeMap, BTreeSet};

fn fact<const N: usize>(name: &str, values: [Value; N]) -> Atom {
    Atom {
        predicate: name.into(),
        args: values.into_iter().map(Term::Const).collect(),
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Key<'a> {
    site: Point<'a>,
    source: Point<'a>,
    source_subject: Subject<'a>,
    subject: Subject<'a>,
    guards: BTreeSet<Condition<'a>>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Row<'a> {
    Formal(Position, &'a str, &'a str),
    Actual(Position, &'a str, &'a str),
}

#[derive(Default)]
struct Group<'a> {
    frame: crate::paths::Link,
    rows: BTreeSet<Row<'a>>,
    widened_by: Option<&'a str>,
}

type Groups<'a> = BTreeMap<Key<'a>, Group<'a>>;

fn group<'a>(
    groups: &mut Groups<'a>,
    origins: &Origins<'a>,
    case: Case<'a>,
    guards: Conditions<'a>,
) {
    let effect = case.effect;
    let mut add = |guards: Conditions<'a>, row| {
        let key = Key {
            site: case.site,
            source: effect.source,
            source_subject: effect.source_subject,
            subject: case.subject,
            guards: guards.tests,
        };
        let group = groups.entry(key).or_default();
        group.frame = group.frame.or(guards.frame);
        group.widened_by = group.widened_by.or(guards.widened_by);
        group.rows.insert(row);
    };
    for (pos, bound) in case.formals(origins, &guards) {
        let row = Row::Formal(pos, effect.kind, effect.detail);
        add(bound, row);
    }
    if let Subject::Argument(pos, _) = case.subject {
        let row = Row::Actual(pos, effect.kind, effect.detail);
        add(guards, row);
    }
}

pub(super) fn rows<'a>(
    inputs: &Inputs<'a>,
    origins: &Origins<'a>,
    work: Worklist<'a, Case<'a>>,
    program: &Program,
) -> Analysis<'a> {
    let mut widened = origins.widened_functions();
    let mut groups = Groups::new();
    for (case, alternatives) in work.known {
        if alternatives.merged {
            widened.insert(case.site.0);
        }
        for guards in alternatives.choices {
            group(&mut groups, origins, case, guards);
        }
    }
    project(inputs, groups, widened, program.used())
}

fn project<'a>(
    inputs: &Inputs<'a>,
    groups: Groups<'a>,
    widened: BTreeSet<&'a str>,
    wanted: BTreeSet<String>,
) -> Analysis<'a> {
    let mut affected: BTreeMap<_, _> = widened.iter().map(|&f| (f, f)).collect();
    let mut output = Analysis::default();
    for (index, (key, group)) in groups.into_iter().enumerate() {
        let f = key.site.0;
        if let Some(origin) = group.widened_by {
            affected.entry(f).or_insert(origin);
        }
        let case = OutputCase {
            site: key.site,
            entry: inputs.entries[&key.site],
            id: index as i64,
        };
        if let Some(paths) = &inputs.paths {
            let mut applied = paths.applied(
                (f, case.entry, key.site.1),
                key.source.0,
                group.widened_by.is_some(),
            );
            applied.frame = group.frame;
            for guard in &key.guards {
                paths.require(&mut applied, (guard.test, guard.truth), guard.operand);
            }
            output.cases.push(applied);
        }
        case.emit(&mut output.facts, (key, group), &wanted);
    }
    Analysis {
        widened_functions: widened.into_iter().map(str::to_owned).collect(),
        affected: affected
            .into_iter()
            .map(|(f, w)| (f.to_owned(), w.to_owned()))
            .collect(),
        ..output
    }
}

struct OutputCase<'a> {
    site: Point<'a>,
    entry: &'a str,
    id: i64,
}

impl OutputCase<'_> {
    fn emit(
        &self,
        facts: &mut Vec<Atom>,
        (key, group): (Key<'_>, Group<'_>),
        wanted: &BTreeSet<String>,
    ) {
        if wanted.contains("summary_precision") {
            facts.push(self.precision(group.widened_by.is_some()));
        }
        facts.extend(self.effects(group.rows, wanted));
        facts.extend(self.evidence(key, wanted));
    }

    fn precision(&self, widened: bool) -> Atom {
        let (precision, reason) = if widened {
            ("widened", "alternative_budget")
        } else {
            ("exact", "none")
        };
        fact(
            "summary_precision",
            [
                self.site.0.into(),
                self.entry.into(),
                self.id.into(),
                precision.into(),
                reason.into(),
            ],
        )
    }

    fn effects(&self, rows: BTreeSet<Row<'_>>, wanted: &BTreeSet<String>) -> Vec<Atom> {
        let (f, site) = self.site;
        let mut facts = Vec::new();
        for row in rows {
            let (name, at, pos, kind, detail) = match row {
                Row::Formal(p, k, d) => ("function_summary", self.entry, p, k, d),
                Row::Actual(p, k, d) => ("call_summary", site, p, k, d),
            };
            if !wanted.contains(name) {
                continue;
            }
            facts.push(fact(
                name,
                [
                    f.into(),
                    at.into(),
                    pos.into(),
                    kind.into(),
                    detail.into(),
                    self.id.into(),
                ],
            ));
        }

        facts
    }

    fn evidence(&self, key: Key<'_>, wanted: &BTreeSet<String>) -> Vec<Atom> {
        let (entry, id) = (self.entry, self.id);
        let (f, site) = key.site;
        let (source, node) = key.source;
        let mut facts = Vec::new();
        if wanted.contains("summary_evidence") {
            facts.push(fact(
                "summary_evidence",
                [
                    f.into(),
                    entry.into(),
                    id.into(),
                    site.into(),
                    source.into(),
                    node.into(),
                ],
            ));
        }
        for guard in key.guards {
            if wanted.contains("summary_condition") {
                let (owner, test) = guard.test;
                facts.push(fact(
                    "summary_condition",
                    [
                        f.into(),
                        entry.into(),
                        id.into(),
                        owner.into(),
                        test.into(),
                        i64::from(guard.truth).into(),
                    ],
                ));
            }
            if wanted.contains("summary_condition_param")
                && let Some((pos, truth)) = guard.binding
            {
                facts.push(fact(
                    "summary_condition_param",
                    [
                        f.into(),
                        entry.into(),
                        id.into(),
                        pos.into(),
                        i64::from(truth).into(),
                    ],
                ));
            }
        }
        facts
    }
}
