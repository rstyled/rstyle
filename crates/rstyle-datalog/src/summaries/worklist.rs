//! Retain only minimal conjunctions per fact. A longer path requiring all
//! the same outcomes plus more cannot add a possible effect.

use super::Conditions;
use std::collections::{BTreeMap, VecDeque};

const MAX_ALTERNATIVES: usize = 64;

pub(super) struct Worklist<'a, K> {
    pub known: BTreeMap<K, Vec<Conditions<'a>>>,
    pending: VecDeque<(K, Conditions<'a>)>,
}

impl<'a, K: Copy + Ord> Worklist<'a, K> {
    pub fn with_capacity(seeds: usize) -> Self {
        Self {
            known: BTreeMap::new(),
            pending: VecDeque::with_capacity(seeds),
        }
    }

    pub fn insert(&mut self, key: K, guards: Conditions<'a>) -> Result<(), String> {
        let known = self.known.entry(key).or_default();
        if known.iter().any(|old| old.0.is_subset(&guards.0)) {
            return Ok(());
        }
        known.retain(|old| !guards.0.is_subset(&old.0));
        if known.len() >= MAX_ALTERNATIVES {
            return Err(format!(
                "conditional summary exceeds {MAX_ALTERNATIVES} incomparable guard sets for one fact"
            ));
        }
        known.push(guards.clone());
        self.pending.push_back((key, guards));
        Ok(())
    }

    pub fn pop(&mut self) -> Option<(K, Conditions<'a>)> {
        while let Some((key, guards)) = self.pending.pop_front() {
            if self.known[&key].contains(&guards) {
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

    fn full_worklist() -> Worklist<'static, i32> {
        let mut work = Worklist::with_capacity(MAX_ALTERNATIVES);
        for i in 0..=MAX_ALTERNATIVES {
            let condition = Condition {
                test: ("f", "t"),
                truth: true,
                binding: Some((i as i64, true)),
            };
            let guards = Conditions([condition].into());
            assert_eq!(work.insert(0, guards).is_ok(), i < MAX_ALTERNATIVES);
        }
        work
    }

    #[test]
    fn weaker_guards_replace_pending_cases_and_overflow_is_explicit() {
        let mut work = full_worklist();
        work.insert(0, Conditions::default()).unwrap();
        assert!(work.pop().unwrap().1.0.is_empty());
        assert!(work.pop().is_none());
    }
}
