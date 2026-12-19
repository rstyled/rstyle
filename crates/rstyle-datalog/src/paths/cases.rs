//! Rebind each guard as it crosses a call. A source test may reach the same
//! caller through several wrappers with different actuals. Its source ID
//! alone cannot recover those substitutions after summary composition.

use super::bounds::{Bounds, Test};
use super::rows;
use datafox::{FactStore, Value};
use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;

type Point<'a> = (&'a str, &'a str);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(crate) enum Operand<'a> {
    #[default]
    Unknown,
    Symbol(&'a str, bool),
    Constant(&'a str, bool),
    Literal,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Scalar<'a> {
    kind: &'a str,
    range: (&'a str, &'a str),
    symbol: &'a str,
    value: &'a str,
}

#[derive(Default)]
pub(crate) struct Bindings<'a> {
    tests: HashMap<Point<'a>, Test<'a>>,
    scalars: HashMap<Point<'a>, Scalar<'a>>,
    positions: HashMap<Point<'a>, i64>,
    conflicts: HashSet<&'a str>,
}

// A changed wrapper can affect the substitution even when neither the
// final caller nor the original test changed. Restrict uncertainty to its callers.
fn propagate_conflicts<'a>(conflicts: &mut HashSet<&'a str>, store: &'a impl FactStore) {
    if conflicts.is_empty() {
        return;
    }
    let mut callers = HashMap::<_, Vec<_>>::new();
    for [owner, _, callee] in rows(store, "value_call") {
        callers.entry(callee).or_default().push(owner);
    }
    let mut pending: Vec<_> = conflicts.iter().copied().collect();
    while let Some(f) = pending.pop() {
        for &caller in callers.get(f).into_iter().flatten() {
            if conflicts.insert(caller) {
                pending.push(caller);
            }
        }
    }
}

impl<'a> Bindings<'a> {
    pub fn load(store: &'a impl FactStore) -> Self {
        let mut conflicts: HashSet<_> = rows(store, "path_conflict")
            .chain(rows(store, "path_binding_conflict"))
            .map(|[f]| f)
            .collect();
        let scalars = rows(store, "path_binding")
            .map(|[f, n, s, kind, value, min, max]| {
                (
                    (f, n),
                    Scalar {
                        kind,
                        range: (min, max),
                        symbol: s,
                        value,
                    },
                )
            })
            .collect();
        let mut positions = HashMap::new();
        for row in store.scan("value_param", &[const { None }; 4]) {
            if let [
                Value::String(f),
                Value::Integer(pos),
                Value::String(symbol),
                _,
            ] = row.as_slice()
            {
                let key = (f.as_ref(), symbol.as_ref());
                if positions.insert(key, *pos).is_some_and(|old| old != *pos) {
                    conflicts.insert(key.0);
                }
            }
        }
        propagate_conflicts(&mut conflicts, store);
        Self {
            tests: Self::load_tests(store),
            scalars,
            positions,
            conflicts,
        }
    }

    fn load_tests(store: &'a impl FactStore) -> HashMap<Point<'a>, Test<'a>> {
        let mut result = HashMap::new();
        // Summary guards refer to the tested expression. The CFG predicate
        // is keyed by the branch, which can be a wrapping block or statement.
        let tests: HashMap<_, _> = rows(store, "path_test")
            .map(|[f, n, s, op, v, min, max]| ((f, n), Test::new(s, op, v, (min, max))))
            .collect();
        for [f, branch, condition] in rows(store, "branch_condition") {
            if let Some(&test) = tests.get(&(f, branch)) {
                result.insert((f, condition), test);
            }
        }
        result
    }

    pub fn operand(&self, test: Point<'a>) -> Operand<'a> {
        match self.tests.get(&test).map(|t| t.symbol) {
            Some("") => Operand::Literal,
            Some(s) => Operand::Symbol(s, false),
            None => Operand::Unknown,
        }
    }

    pub fn substitute(
        &self,
        operand: Operand<'a>,
        (caller, callee): (&'a str, &'a str),
        actual: impl FnOnce(i64) -> Option<&'a str>,
    ) -> Operand<'a> {
        let Operand::Symbol(symbol, invert) = operand else {
            return operand;
        };
        let key = (callee, symbol);
        let Some(formal) = self.scalars.get(&key) else {
            return Operand::Unknown;
        };
        let value = self
            .positions
            .get(&key)
            .and_then(|p| actual(*p))
            .and_then(|arg| self.scalars.get(&(caller, arg)));
        let Some(value) = value.filter(|v| v.kind == formal.kind) else {
            return Operand::Unknown;
        };
        if value.symbol.is_empty() {
            Operand::Constant(value.value, invert)
        } else if value.range == formal.range {
            Operand::Symbol(value.symbol, invert ^ (value.value == "not"))
        } else {
            Operand::Unknown
        }
    }

    pub fn applied(
        &self,
        at: (&'a str, &'a str, &'a str),
        source: &str,
        widened: bool,
    ) -> Applied<'a> {
        Applied {
            frame: None,
            at,
            widened,
            conflict: self.conflicts.contains(at.0) || self.conflicts.contains(source),
            tests: Vec::new(),
        }
    }

    pub fn require(
        &self,
        case: &mut Applied<'a>,
        (test, truth): (Point<'a>, bool),
        operand: Operand<'a>,
    ) {
        case.conflict |= self.conflicts.contains(test.0);
        let guard = self.tests.get(&test).and_then(|&predicate| {
            let (bound, invert) = match operand {
                Operand::Symbol(symbol, invert) => (predicate.rebind(symbol), invert),
                Operand::Constant(value, invert) => (predicate.constant(value)?, invert),
                Operand::Literal => (predicate, false),
                Operand::Unknown => return None,
            };
            Some((if invert { bound.inverted() } else { bound }, truth))
        });
        case.tests.push(guard);
    }
}

// Indexed by the engine's own case number. User facts cannot supply or
// override constraints by defining a row that looks like summary evidence.
pub(crate) struct Applied<'a> {
    pub(crate) frame: super::Link,
    pub(super) at: (&'a str, &'a str, &'a str),
    widened: bool,
    conflict: bool,
    tests: Vec<Option<(Test<'a>, bool)>>,
}

pub(super) struct Constraints<'a> {
    pub bounds: Bounds<'a>,
    pub remaining: usize,
    pub opaque: bool,
    pub widened: bool,
    pub conflict: bool,
    pub impossible: bool,
}

impl<'a> Constraints<'a> {
    pub fn new(budget: NonZeroUsize) -> Self {
        Self {
            bounds: Bounds::default(),
            remaining: budget.get(),
            opaque: false,
            widened: false,
            conflict: false,
            impossible: false,
        }
    }

    pub fn include(&mut self, case: &Applied<'a>) {
        self.widened |= case.widened;
        self.conflict |= case.conflict;
        self.assume_all(&case.tests);
    }

    fn assume_all(&mut self, guards: &[Option<(Test<'a>, bool)>]) {
        for &guard in guards {
            let cost = 1 + self.bounds.cost();
            let affordable = self.remaining >= cost;
            self.remaining = self.remaining.saturating_sub(cost);
            if !affordable {
                break;
            }
            if !self.assume(guard) {
                self.impossible = true;
                break;
            }
        }
    }

    fn assume(&mut self, guard: Option<(Test<'a>, bool)>) -> bool {
        if let Some((test, truth)) = guard {
            return self.bounds.assume(test, truth);
        }
        self.opaque = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use datafox::{InMemoryStorage, parse_program};

    fn bindings() -> InMemoryStorage {
        let mut store = InMemoryStorage::new();
        let program = parse_program(
            r#"
           value_param("callee", 0, "i", "i8").
           value_param("ambiguous", 1, "j", "i8").
           value_param("ambiguous", 2, "j", "i8").
           value_param("unplaced", "?", "j", "i8").
           path_binding("callee","i","i","integer","","-128","127").
           path_binding("caller","arg","j","integer","","0","255").
           path_test("callee","b","","eq","1","0","0").
           branch_condition("callee","b","false").
        "#,
        )
        .unwrap();
        for fact in program.facts {
            let values = fact
                .args
                .iter()
                .map(|term| term.const_value().unwrap().clone())
                .collect();
            store.insert(fact.predicate, values);
        }
        store
    }

    #[test]
    fn differing_domains_or_missing_formals_cannot_narrow_a_caller() {
        let store = bindings();
        let paths = Bindings::load(&store);
        assert!(paths.conflicts.contains("ambiguous"));
        assert!(!paths.positions.contains_key(&("unplaced", "j")));
        for symbol in ["i", "missing"] {
            let operand = Operand::Symbol(symbol, false);
            let result = paths.substitute(operand, ("caller", "callee"), |_| Some("arg"));
            assert!(matches!(result, Operand::Unknown));
        }
    }

    #[test]
    fn literal_tests_are_independent_of_call_arguments() {
        let store = bindings();
        let paths = Bindings::load(&store);
        let test = ("callee", "false");
        let operand = paths.substitute(paths.operand(test), ("caller", "callee"), |_| None);
        let mut case = paths.applied(("caller", "e", "call"), "callee", false);
        paths.require(&mut case, (test, true), operand);
        let mut input = Constraints::new(NonZeroUsize::MIN);
        input.include(&case);
        assert!(input.impossible);
    }
}
