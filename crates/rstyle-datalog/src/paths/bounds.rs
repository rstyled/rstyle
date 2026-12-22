//! Conjunctions of unary predicates over fixed, discrete domains. Track holes
//! as well as bounds so x != 1, x >= 1, x <= 1 cannot produce a witness.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Test<'a> {
    pub(super) symbol: &'a str,
    op: &'a str,
    value: i128,
    min: i128,
    max: i128,
}

impl<'a> Test<'a> {
    pub fn rebind(self, symbol: &'a str) -> Self {
        Self { symbol, ..self }
    }

    // Substitute !b in the comparison itself. Inverting the result is
    // incorrect for ordered tests such as !b <= true.
    pub fn inverted(self) -> Self {
        let op = match self.op {
            "lt" => "gt",
            "gt" => "lt",
            "le" => "ge",
            "ge" => "le",
            op => op,
        };
        Self {
            op,
            value: 1 - self.value,
            ..self
        }
    }

    pub fn constant(self, value: &str) -> Option<Self> {
        let n = value.parse().ok()?;
        (self.min..=self.max).contains(&n).then_some(Self {
            symbol: "",
            min: n,
            max: n,
            ..self
        })
    }

    pub fn new(symbol: &'a str, op: &'a str, value: &str, (min, max): (&str, &str)) -> Self {
        Self {
            symbol,
            op,
            value: value.parse().expect("decimal test value"),
            min: min.parse().expect("decimal domain minimum"),
            max: max.parse().expect("decimal domain maximum"),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Domain {
    min: i128,
    max: i128,
    excluded: BTreeSet<i128>,
}

impl Domain {
    fn restrict(&mut self, test: Test<'_>, truth: bool) -> bool {
        let n = test.value;
        let (lo, hi) = match (test.op, truth) {
            ("eq", true) | ("ne", false) => (n, n),
            ("ne", true) | ("eq", false) => {
                self.excluded.insert(n);
                (self.min, self.max)
            }
            ("lt", true) | ("ge", false) if n > self.min => (self.min, n - 1),
            ("gt", true) | ("le", false) if n < self.max => (n + 1, self.max),
            ("le", true) | ("gt", false) => (self.min, n),
            ("ge", true) | ("lt", false) => (n, self.max),
            _ => return false,
        };
        self.min = self.min.max(lo);
        self.max = self.max.min(hi);
        self.first().is_some()
    }

    fn first(&self) -> Option<i128> {
        (self.min..=self.max).find(|v| !self.excluded.contains(v))
    }
}

#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub(super) struct Bounds<'a>(BTreeMap<&'a str, Domain>);

impl<'a> Bounds<'a> {
    pub fn assume(&mut self, test: Test<'a>, truth: bool) -> bool {
        let mut initial = Domain {
            min: test.min,
            max: test.max,
            excluded: BTreeSet::new(),
        };
        if test.symbol.is_empty() {
            return initial.restrict(test, truth);
        }
        self.0
            .entry(test.symbol)
            .or_insert(initial)
            .restrict(test, truth)
    }

    pub fn cost(&self) -> usize {
        self.0.values().map(|d| 1 + d.excluded.len()).sum()
    }

    // Every retained domain is nonempty and each predicate refers to a
    // single symbol, so the least allowed values satisfy the conjunction.
    pub fn values(&self) -> Vec<(&'a str, i128)> {
        self.0
            .iter()
            .map(|(&symbol, d)| (symbol, d.first().expect("satisfiable domain")))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accepts(test: Test<'_>, x: i128) -> bool {
        let n = test.value;
        match test.op {
            "lt" => x < n,
            "le" => x <= n,
            "gt" => x > n,
            "ge" => x >= n,
            "eq" => x == n,
            _ => x != n,
        }
    }

    fn small_predicates() -> impl Iterator<Item = (Test<'static>, bool)> {
        ["lt", "le", "gt", "ge", "eq", "ne"]
            .into_iter()
            .flat_map(|op| {
                (-2..=2).flat_map(move |value| {
                    let test = Test {
                        symbol: "x",
                        op,
                        value,
                        min: -2,
                        max: 2,
                    };
                    [(test, true), (test, false)]
                })
            })
    }

    #[test]
    fn compare_interval_solver_with_all_concrete_inputs_for_two_guards() {
        for (a, left) in small_predicates() {
            for (b, right) in small_predicates() {
                let concrete = (-2..=2).find(|&x| accepts(a, x) == left && accepts(b, x) == right);
                let mut bounds = Bounds::default();
                let possible = bounds.assume(a, left) && bounds.assume(b, right);
                assert_eq!(possible, concrete.is_some());
                if let Some(x) = concrete {
                    assert_eq!(bounds.values(), [("x", x)]);
                }
            }
        }
    }

    #[test]
    fn boolean_substitution_matches_concrete_negation() {
        for op in ["lt", "gt", "le", "ge", "eq", "ne"] {
            for value in ["0", "1"] {
                let test = Test::new("flag", op, value, ("0", "1"));
                for actual in [0, 1] {
                    assert_eq!(accepts(test.inverted(), actual), accepts(test, 1 - actual));
                }
            }
        }
    }

    #[test]
    fn constant_tests_are_independent() {
        let mut bounds = Bounds::default();
        let zero = Test::new("", "eq", "1", ("0", "0"));
        let one = Test::new("", "eq", "1", ("1", "1"));
        assert!(bounds.assume(zero, false));
        assert!(bounds.assume(one, true));
        assert!(!bounds.assume(zero, true));
        assert!(bounds.values().is_empty());
    }

    #[test]
    fn exclusions_can_empty_an_interval() {
        let mut bounds = Bounds::default();
        let exclude = |n: &str| Test::new("x", "ne", n, ("-1", "1"));
        assert!(bounds.assume(exclude("0"), true));
        assert!(bounds.assume(exclude("-1"), true));
        assert!(!bounds.assume(exclude("1"), true));
    }
}
