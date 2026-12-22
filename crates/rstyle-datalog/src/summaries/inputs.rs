//! Index the required columns of the engine's immutable base and derived facts.
//! No CPGs are retained or reparsed when a query supplies new resource models.

use std::collections::{HashMap, HashSet};

use datafox::{FactStore, Program, Term, Value};

use super::{Binding, Case, Condition, Point, Position, Subject};

type Arguments<'a> = HashMap<(Point<'a>, Position), Vec<&'a str>>;
type Callers<'a> = HashMap<Point<'a>, Vec<(Point<'a>, &'a str)>>;
type Models<'a> = HashMap<&'a str, Vec<(Position, &'a str, &'a str)>>;

pub(super) struct Inputs<'a> {
    pub paths: Option<crate::paths::Bindings<'a>>,
    pub entries: HashMap<Point<'a>, &'a str>,
    pub arguments: Arguments<'a>,
    pub callers: Callers<'a>,
    pub guards: HashMap<Point<'a>, Vec<Condition<'a>>>,
    booleans: HashMap<Point<'a>, Binding>,
}

// Only internal predicates with fixed schemas are read here. User facts are
// evaluated separately and cannot change the shapes of these tuples.
pub(super) fn rows<'a, const N: usize>(
    store: &'a impl FactStore,
    name: &str,
) -> Vec<&'a [Value; N]> {
    store
        .scan(name, &[const { None }; N])
        .map(|row| row.as_slice().try_into().expect("internal relation arity"))
        .collect()
}

pub(super) fn text(v: &Value) -> &str {
    v.as_str().expect("internal string column")
}

pub(super) fn number(v: &Value) -> i64 {
    let Value::Integer(n) = v else {
        unreachable!("internal integer column")
    };
    *n
}

impl<'a> Inputs<'a> {
    pub fn load(store: &'a impl FactStore, paths: bool) -> Self {
        let entries = rows(store, "summary_site")
            .into_iter()
            .map(|[f, e, s]| ((text(f), text(s)), text(e)))
            .collect();
        let booleans = rows(store, "summary_boolean")
            .into_iter()
            .map(|[f, n, p, b]| ((text(f), text(n)), (number(p), number(b) == 1)))
            .collect();
        let mut inputs = Self {
            paths: paths.then(|| crate::paths::Bindings::load(store)),
            entries,
            booleans,
            arguments: arguments(store),
            callers: callers(store),
            guards: HashMap::new(),
        };
        inputs.load_guards(store);
        inputs
    }

    pub fn binding(&self, node: Point<'a>, truth: bool) -> Option<Binding> {
        let &(pos, positive) = self.booleans.get(&node)?;
        Some((pos, positive == truth))
    }

    fn load_guards(&mut self, store: &'a impl FactStore) {
        for [f, _, site, test, truth] in rows(store, "summary_guard") {
            let test = (text(f), text(test));
            let truth = number(truth) == 1;
            let binding = self.binding(test, truth);
            let guard = Condition {
                test,
                truth,
                operand: self
                    .paths
                    .as_ref()
                    .map(|paths| paths.operand(test))
                    .unwrap_or_default(),
                binding,
            };
            self.guards
                .entry((text(f), text(site)))
                .or_default()
                .push(guard);
        }
    }

    pub fn seeds(
        &self,
        store: &'a impl FactStore,
        program: &'a Program,
    ) -> Result<Vec<Case<'a>>, String> {
        let mut cases: Vec<_> = rows(store, "summary_effect")
            .into_iter()
            .map(|[f, n, op, kind, detail]| {
                Case::local(
                    (text(f), text(n)),
                    Subject::Local(text(op)),
                    text(kind),
                    text(detail),
                )
            })
            .collect();
        let owned: HashSet<_> = rows(store, "value_mode")
            .into_iter()
            .filter(|[_, _, mode]| text(mode) == "owned")
            .map(|[f, n, _]| (text(f), text(n)))
            .collect();
        for (&(site, pos), args) in &self.arguments {
            for &arg in args.iter().filter(|arg| owned.contains(&(site.0, **arg))) {
                let subject = Subject::Argument(pos, arg);
                cases.push(Case::local(site, subject, "requires", "owned"));
                cases.push(Case::local(site, subject, "transfers", "callee"));
            }
        }
        cases.extend(self.modeled(store, models(program)?));
        Ok(distinct(cases))
    }

    fn modeled(&self, store: &'a impl FactStore, models: Models<'a>) -> Vec<Case<'a>> {
        let mut cases = Vec::new();
        for [f, n, callee] in rows(store, "value_call") {
            let site = (text(f), text(n));
            for &(pos, kind, detail) in models.get(text(callee)).into_iter().flatten() {
                for &arg in self.arguments.get(&(site, pos)).into_iter().flatten() {
                    cases.push(Case::local(site, Subject::Argument(pos, arg), kind, detail));
                }
            }
        }
        cases
    }
}

fn distinct(mut cases: Vec<Case<'_>>) -> Vec<Case<'_>> {
    // Stable traversal matters because a later weaker alternative can prune
    // a whole set that would otherwise overflow during propagation.
    cases.sort_unstable();
    cases.dedup();
    cases
}

fn arguments(store: &impl FactStore) -> Arguments<'_> {
    let mut args = Arguments::new();
    for [f, n, p, arg] in rows(store, "value_argument") {
        if number(p) >= 0 {
            args.entry(((text(f), text(n)), number(p)))
                .or_default()
                .push(text(arg));
        }
    }
    for values in args.values_mut() {
        values.sort_unstable();
        values.dedup();
    }
    args
}

fn callers(store: &impl FactStore) -> Callers<'_> {
    let bodies: HashMap<_, _> = rows(store, "value_entry")
        .into_iter()
        .map(|[f, e]| (text(f), text(e)))
        .collect();
    let mut callers = Callers::new();
    for [f, n, callee] in rows(store, "value_call") {
        if let Some(&entry) = bodies.get(text(callee)) {
            callers
                .entry((text(callee), entry))
                .or_default()
                .push(((text(f), text(n)), "call"));
        }
    }
    for [f, n, entry, mode] in rows(store, "summary_closure") {
        callers
            .entry((text(f), text(entry)))
            .or_default()
            .push(((text(f), text(n)), text(mode)));
    }
    for sites in callers.values_mut() {
        sites.sort_unstable();
        sites.dedup();
    }
    callers
}

fn models(program: &Program) -> Result<Models<'_>, String> {
    if program
        .rules
        .iter()
        .any(|r| r.head.predicate == "summary_model")
    {
        return Err("summary_model requires ground facts before summary evaluation".into());
    }
    let mut models = Models::new();
    for fact in program
        .facts
        .iter()
        .filter(|a| a.predicate == "summary_model")
    {
        let terms = fact
            .args
            .iter()
            .filter_map(Term::const_value)
            .collect::<Vec<_>>();
        if let [
            Value::String(f),
            Value::Integer(p),
            Value::String(k),
            Value::String(d),
        ] = terms.as_slice()
            && !f.is_empty()
            && *p >= 0
            && !d.is_empty()
            && matches!(k.as_ref(), "requires" | "changes" | "transfers")
        {
            models.entry(f.as_ref()).or_default().push((*p, k, d));
        } else {
            return Err("expected summary_model(callee, position, kind, detail) with a stable identity, nonnegative position, requires/changes/transfers and nonempty detail".into());
        }
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::{Value, number};

    #[test]
    #[should_panic(expected = "internal integer column")]
    fn textual_positions_are_never_coerced_to_argument_numbers() {
        number(&Value::string("0"));
    }
}
