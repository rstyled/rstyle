//! Case IDs are local to one query and its models. A modeled operation's
//! requirements, state changes and transfers on the same operand share a key.

use super::{Case, Conditions, Inputs, Origins, Point, Position, Subject, Worklist};
use datafox::{Atom, Term, Value};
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
    subject: Subject<'a>,
    guards: Conditions<'a>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Row<'a> {
    Formal(Position, &'a str, &'a str),
    Actual(Position, &'a str, &'a str),
}

type Groups<'a> = BTreeMap<Key<'a>, BTreeSet<Row<'a>>>;

fn group<'a>(
    groups: &mut Groups<'a>,
    origins: &Origins<'a>,
    case: Case<'a>,
    guards: Conditions<'a>,
) {
    let effect = case.effect;
    let key = |guards| Key {
        site: case.site,
        source: effect.source,
        subject: case.subject,
        guards,
    };
    for (pos, bound) in case.formals(origins, &guards) {
        let row = Row::Formal(pos, effect.kind, effect.detail);
        groups.entry(key(bound)).or_default().insert(row);
    }
    if let Subject::Argument(pos, _) = case.subject {
        let row = Row::Actual(pos, effect.kind, effect.detail);
        groups.entry(key(guards)).or_default().insert(row);
    }
}

pub(super) fn rows<'a>(
    inputs: &Inputs<'a>,
    origins: &Origins<'a>,
    work: Worklist<'a, Case<'a>>,
) -> Vec<Atom> {
    let mut groups = Groups::new();
    for (case, choices) in work.known {
        for guards in choices {
            group(&mut groups, origins, case, guards);
        }
    }
    let mut facts = Vec::new();
    for (index, (key, rows)) in groups.into_iter().enumerate() {
        let id = index as i64;
        let (f, site) = key.site;
        let entry = inputs.entries[&key.site];
        for row in rows {
            let (name, at, pos, kind, detail) = match row {
                Row::Formal(p, k, d) => ("function_summary", entry, p, k, d),
                Row::Actual(p, k, d) => ("call_summary", site, p, k, d),
            };
            facts.push(fact(
                name,
                [
                    f.into(),
                    at.into(),
                    pos.into(),
                    kind.into(),
                    detail.into(),
                    id.into(),
                ],
            ));
        }
        facts.extend(evidence(key, entry, id));
    }
    facts
}

fn evidence(key: Key<'_>, entry: &str, id: i64) -> Vec<Atom> {
    let (f, site) = key.site;
    let (source, node) = key.source;
    let mut facts = vec![fact(
        "summary_evidence",
        [
            f.into(),
            entry.into(),
            id.into(),
            site.into(),
            source.into(),
            node.into(),
        ],
    )];
    for guard in key.guards.0 {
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
        if let Some((pos, truth)) = guard.binding {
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
