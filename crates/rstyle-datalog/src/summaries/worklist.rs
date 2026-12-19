//! Keep minimal guard sets per fact. Once a key exceeds the budget, its
//! alternatives can only lose conditions, including on later worklist visits.

use super::Conditions;
use std::collections::{BTreeMap, VecDeque};
use std::num::NonZeroUsize;

#[derive(Default)]
pub(super) struct Alternatives<'a> {
    pub choices: Vec<Conditions<'a>>,
    // Inherited imprecision on a single choice doesn't put this key over budget.
    pub merged: bool,
}

impl<'a> Alternatives<'a> {
    fn weaken(&mut self, guards: &Conditions<'a>) -> Option<Conditions<'a>> {
        let common = &mut self.choices[0];
        let before = common.tests.len();
        common.tests.retain(|test| guards.tests.contains(test));
        (before != common.tests.len()).then(|| common.clone())
    }

    fn insert(
        &mut self,
        guards: Conditions<'a>,
        owner: &'a str,
        limit: NonZeroUsize,
    ) -> Option<Conditions<'a>> {
        if self.merged {
            return self.weaken(&guards);
        }
        if let Some(old) = self
            .choices
            .iter_mut()
            .find(|old| old.tests.is_subset(&guards.tests))
        {
            // An identical case can arrive first through an exact path.
            if old.tests == guards.tests && old.widened_by.is_none() && guards.widened_by.is_some()
            {
                old.widened_by = guards.widened_by;
                return Some(old.clone());
            }
            return None;
        }
        Some(self.add(guards, owner, limit))
    }

    fn add(
        &mut self,
        guards: Conditions<'a>,
        owner: &'a str,
        limit: NonZeroUsize,
    ) -> Conditions<'a> {
        self.choices
            .retain(|old| !guards.tests.is_subset(&old.tests));
        if self.choices.len() == limit.get() {
            return self.merge(guards, owner);
        }
        self.choices.push(guards.clone());
        guards
    }

    fn merge(&mut self, mut incoming: Conditions<'a>, owner: &'a str) -> Conditions<'a> {
        for choice in self.choices.drain(..) {
            incoming.tests.retain(|test| choice.tests.contains(test));
        }
        incoming.widened_by = Some(owner);
        self.merged = true;
        self.choices.push(incoming.clone());
        incoming
    }
}

pub(super) struct Worklist<'a, K> {
    limit: NonZeroUsize,
    pub known: BTreeMap<K, Alternatives<'a>>,
    pending: VecDeque<(K, Conditions<'a>)>,
}

impl<'a, K: Copy + Ord> Worklist<'a, K> {
    pub fn new(seeds: usize, limit: NonZeroUsize) -> Self {
        Self {
            limit,
            known: BTreeMap::new(),
            pending: VecDeque::with_capacity(seeds),
        }
    }

    pub fn insert(&mut self, key: K, guards: Conditions<'a>, owner: &'a str) -> bool {
        let alternatives = self.known.entry(key).or_default();
        if let Some(updated) = alternatives.insert(guards, owner, self.limit) {
            self.pending.push_back((key, updated));
            return true;
        }
        false
    }

    pub fn pop(&mut self) -> Option<(K, Conditions<'a>)> {
        while let Some((key, guards)) = self.pending.pop_front() {
            if self.known[&key].choices.contains(&guards) {
                return Some((key, guards));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::summaries::Condition;

    const LIMIT: NonZeroUsize = NonZeroUsize::new(3).unwrap();

    fn conditions(positions: &[usize]) -> Conditions<'static> {
        let tests = positions
            .iter()
            .map(|&i| Condition {
                test: ("f", "test"),
                truth: true,
                operand: Default::default(),
                binding: Some((i as i64, true)),
            })
            .collect();
        Conditions {
            tests,
            ..Conditions::default()
        }
    }

    fn at_limit() -> Worklist<'static, i32> {
        let mut work = Worklist::new(LIMIT.get(), LIMIT);
        for i in 1..=LIMIT.get() {
            work.insert(0, conditions(&[0, i, 100]), "f");
        }
        work
    }

    #[test]
    fn prune_before_counting_and_skip_obsolete_work() {
        let mut work = at_limit();
        work.insert(0, conditions(&[0, 1, 100, 101]), "f");
        assert_eq!(work.known[&0].choices.len(), LIMIT.get());
        work.insert(0, conditions(&[100]), "f");
        assert!(drain(work) == [(0, conditions(&[100]))]);
    }

    fn drain(mut work: Worklist<'static, i32>) -> Vec<(i32, Conditions<'static>)> {
        std::iter::from_fn(|| work.pop()).collect()
    }

    fn merged() -> Worklist<'static, i32> {
        let mut work = at_limit();
        work.insert(0, conditions(&[0, 4]), "f");
        let (_, first) = work.pop().unwrap();
        assert_eq!(first.widened_by, Some("f"));
        assert!(first.tests == conditions(&[0]).tests);
        work
    }

    #[test]
    fn overflow_and_every_later_input_participate_in_the_intersection() {
        let mut work = merged();
        work.insert(0, conditions(&[0, 5]), "f");
        assert!(work.pop().is_none());
        work.insert(0, conditions(&[6]), "f");
        check_empty_intersection(work);
    }

    fn check_empty_intersection(mut work: Worklist<'static, i32>) {
        let (_, last) = work.pop().unwrap();
        assert!(last.tests.is_empty());
        assert_eq!(last.widened_by, Some("f"));
        work.insert(0, conditions(&[7]), "f");
        assert!(work.pop().is_none());
    }

    #[test]
    fn inherited_precision_changes_requeue_once() {
        let mut work = Worklist::new(1, LIMIT);
        work.insert(0, conditions(&[0]), "caller");
        assert!(work.pop().unwrap().1.widened_by.is_none());
        let inherited = Conditions {
            widened_by: Some("callee"),
            ..conditions(&[0])
        };
        for _ in 0..2 {
            work.insert(0, inherited.clone(), "caller");
        }
        assert!(drain(work) == [(0, inherited)]);
    }

    #[test]
    fn inherited_precision_does_not_merge_independent_alternatives() {
        let mut work = Worklist::new(1, LIMIT);
        let inherited = Conditions {
            widened_by: Some("callee"),
            ..conditions(&[0])
        };
        work.insert(0, inherited, "caller");
        work.insert(0, conditions(&[1]), "caller");
        assert_eq!(work.known[&0].choices.len(), 2);
    }
}
