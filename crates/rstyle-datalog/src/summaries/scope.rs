//! Follow only the rules a query can read, carrying literal arguments through
//! rule heads. A join or expression whose value is unknown can read any owner.

use crate::emit::EmitLayers;
use crate::paths::{SUMMARY_INPUT, SUMMARY_OUTPUT};
use crate::stdlib::layer_of;
use datafox::{Clause, Head, HeadTerm, Program, Query, Term, Value};
use std::collections::{BTreeMap, BTreeSet};

type Bindings<'a> = BTreeMap<&'a str, &'a Value>;

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Goal<'a> {
    name: &'a str,
    args: Vec<Option<&'a Value>>,
}

fn reads_summaries(name: &str) -> bool {
    layer_of(name).is_some_and(|mask| mask & EmitLayers::CASES != 0)
}

pub(super) fn offender(
    program: &Program,
    query: &Query,
    affected: &BTreeMap<String, String>,
) -> Option<String> {
    let global = affected.values().next()?;
    let clauses = query.clauses();
    let mut pending: Vec<_> = goals(&clauses, Bindings::new()).collect();
    let mut seen = BTreeSet::new();

    while let Some(goal) = pending.pop() {
        if seen.contains(&goal) {
            continue;
        }
        if reads_summaries(goal.name) {
            let offender = |owner: Option<&Value>| match owner {
                Some(value) => value.as_str().and_then(|name| affected.get(name)).cloned(),
                None => Some(global.clone()),
            };
            let error = if goal.name == SUMMARY_OUTPUT {
                goal.selected_owner(program, offender)
            } else {
                offender(goal.args.first().copied().flatten())
            };
            if error.is_some() {
                return error;
            }
        } else if !program
            .needed([goal.name])
            .iter()
            .any(|p| reads_summaries(p))
        {
            // An independent recursive predicate need not enumerate bindings.
            continue;
        }

        for rule in &program.rules {
            if let Some(bindings) = goal.bind(&rule.head) {
                pending.extend(goals(&rule.body, bindings));
            }
        }
        seen.insert(goal);
    }
    None
}

fn goals<'a>(clauses: &'a [Clause], mut bindings: Bindings<'a>) -> impl Iterator<Item = Goal<'a>> {
    equalities(clauses, &mut bindings);
    clauses.iter().filter_map(move |clause| {
        let (Clause::Atom(atom) | Clause::Negated(atom)) = clause else {
            return None;
        };
        let args = atom.args.iter().map(|term| term_value(term, &bindings));
        Some(Goal {
            name: &atom.predicate,
            args: args.collect(),
        })
    })
}

fn term_value<'a>(term: &'a Term, bindings: &Bindings<'a>) -> Option<&'a Value> {
    match term {
        Term::Var(name) => bindings.get(name.as_str()).copied(),
        _ => term.const_value(),
    }
}

fn equalities<'a>(clauses: &'a [Clause], bindings: &mut Bindings<'a>) {
    for clause in clauses {
        if let Clause::Builtin { name, args } = clause
            && name == "="
            && let [Term::Var(var), Term::Const(value)] | [Term::Const(value), Term::Var(var)] =
                args.as_slice()
        {
            bindings.insert(var, value);
        }
    }
}

impl<'a> Goal<'a> {
    // A verdict with an unbound owner still only reads the cases requested
    // by its candidate facts and rules. The normal dependency walk handles
    // any additional summary predicates read while selecting those cases.
    fn selected_owner(
        &self,
        program: &'a Program,
        offender: impl Fn(Option<&Value>) -> Option<String>,
    ) -> Option<String> {
        let selected = Self {
            name: SUMMARY_INPUT,
            args: self.args[..6].to_vec(),
        };
        for fact in program
            .facts
            .iter()
            .filter(|a| a.predicate == SUMMARY_INPUT)
        {
            if selected
                .args
                .iter()
                .zip(&fact.args)
                .all(|(want, t)| want.is_none() || *want == t.const_value())
                && let Some(error) = check_cases(
                    fact.args[0].const_value(),
                    fact.args[3].const_value(),
                    fact.args[5].const_value(),
                    &offender,
                )
            {
                return Some(error);
            }
        }
        for rule in &program.rules {
            if let Some(mut bound) = selected.bind(&rule.head) {
                equalities(&rule.body, &mut bound);
                let value = |i: usize| match &rule.head.args[i] {
                    HeadTerm::Term(t) => term_value(t, &bound),
                    _ => None,
                };
                if let Some(error) = check_cases(value(0), value(3), value(5), &offender) {
                    return Some(error);
                }
            }
        }
        None
    }

    fn bind(&self, head: &'a Head) -> Option<Bindings<'a>> {
        if self.name != head.predicate || self.args.len() != head.args.len() {
            return None;
        }

        let mut bindings = Bindings::new();
        for (term, arg) in head.args.iter().zip(&self.args) {
            let (HeadTerm::Term(term), Some(value)) = (term, *arg) else {
                continue;
            };
            let previous = match term {
                Term::Var(name) => bindings.insert(name, value),
                literal => literal.const_value(),
            };
            if previous.is_some_and(|old| old != value) {
                return None;
            }
        }
        Some(bindings)
    }
}

fn check_cases(
    owner: Option<&Value>,
    first: Option<&Value>,
    then: Option<&Value>,
    offender: &impl Fn(Option<&Value>) -> Option<String>,
) -> Option<String> {
    if first == Some(&Value::Integer(-1)) && then == Some(&Value::Integer(-1)) {
        return None;
    }
    offender(owner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(source: &str, expected: &[Option<&str>]) {
        let program = datafox::parse_program(source).unwrap();
        let affected = BTreeMap::from([("caller".into(), "callee".into())]);
        assert_eq!(program.queries.len(), expected.len());
        for (query, &want) in program.queries.iter().zip(expected) {
            let found = offender(&program, query, &affected);
            assert_eq!(found.as_deref(), want, "{query:?}");
        }
    }

    #[test]
    fn only_the_first_argument_identifies_the_owner() {
        check(
            r#"unused(F) :- function_summary(F,_,_,_,_,_).
               summary_origin(F,_,_);
               summary_evidence("safe",_,_,_,"caller",_);
               call_summary("caller",_,_,_,_,_);
               summary_condition(F,_,_,_,_,_);
               summary_condition_param(_,_,_,_,_)"#,
            &[None, None, Some("callee"), Some("callee"), Some("callee")],
        );
    }

    #[test]
    fn constants_pass_through_rules_and_negation() {
        check(
            r#"missing(F) :- candidate(F), !has("effect",F).
               has("effect",X) :- function_summary(X,_,_,_,_,_).
               has("other",X) :- call_summary(_,X,_,_,_,_).
               missing("safe"); missing("caller"); missing(F)"#,
            &[None, Some("callee"), Some("callee")],
        );
    }

    #[test]
    fn equality_restricts_the_owner_inside_a_rule_or_query() {
        check(
            r#"ok(F) :- summary_precision(F,_,_,_,_), F = "safe".
               ok(F); function_summary(F,_,_,_,_,_), "safe" = F;
               summary_condition(F,_,_,_,_,_), F = "caller""#,
            &[None, None, Some("callee")],
        );
    }

    #[test]
    fn recursion_revisits_a_predicate_with_different_arguments() {
        check(
            r#"pair(X,Y) :- pair(Y,X).
               pair(X,Y) :- call_summary(X,Y,_,_,_,_).
               pair("safe","safe"); pair("safe","caller")"#,
            &[None, Some("callee")],
        );
    }

    #[test]
    fn an_aggregate_case_id_still_uses_the_selected_owner() {
        check(
            r#"summary_path_candidate(F,E,E,-1,S,min(C)) :- summary_evidence(F,E,C,S,_,_).
               summary_path_feasibility("safe",_,_,_,_,_,Status,Reason);
               summary_path_feasibility("caller",_,_,_,_,_,Status,Reason)"#,
            &[None, Some("callee")],
        );
    }
}
