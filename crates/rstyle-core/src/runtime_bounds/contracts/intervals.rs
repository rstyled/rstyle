//! Exact library operation roles for membership in fresh integer intervals.
//!
//! By registering an operation, a profile promises that it is ordinary
//! membership of an integer: it compares the point with the stated ends, runs
//! no other code and changes nothing. By registering a constructor, it promises
//! a new interval whose ends are the stated arguments. A graph cannot show
//! either. That a call has no callbacks does not imply them.
//!
//! The evaluator covers a subset, and has no result for anything else:
//! integers of 8, 16, 32 or 64 bits, a form with ends that has exactly one type
//! argument, and an operation or trait that belongs to one form only.

use super::PureExpressions;
use crate::cpg::model::DefinitionKind;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IntervalMembership {
    pub(crate) result: String,
    pub(crate) callable_modifiers: Vec<String>,
    pub(crate) domains: BTreeMap<String, Domain>,
    pub(crate) forms: BTreeMap<String, Form>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Domain {
    pub bits: u32,
    pub signed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Layout {
    Fields,
    Empty,
    Constructor,
}

/// What a type argument stands for in one application of an operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Role {
    Record,
    Element,
}

/// The definition that owns a member, and the record it is declared for.
/// Parameter numbers are the producer's own. They can count parameters that
/// a call's type arguments leave out, so they are never used as positions.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Implementation {
    pub kind: DefinitionKind,
    pub parameters: Vec<u32>,
    pub modifiers: Vec<String>,
}

/// How a call reaches its operation.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Owner {
    /// A direct call of a member declared for the record. Nothing is selected.
    Implementation(Implementation),
    /// The trait's own default method. The call selects that same method, with
    /// the same type arguments. An implementation that replaces it is another
    /// operation.
    Trait { identity: String, receiver: u32 },
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Operation {
    pub key: String,
    pub owner: Owner,
    pub generics: usize,
    pub arguments: Vec<Role>,
    pub point: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Constructor {
    pub key: String,
    pub owner: Implementation,
    pub generics: usize,
    pub arguments: Vec<Role>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Form {
    pub identity: String,
    pub arguments: Vec<Role>,
    pub modifiers: Vec<String>,
    pub layout: Layout,
    pub operation: Operation,
    pub constructor: Option<Constructor>,
    pub lower: Option<Endpoint>,
    pub upper: Option<Endpoint>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Endpoint {
    pub member: Option<String>,
    pub argument: Option<usize>,
    pub inclusive: bool,
}

fn distinct(names: &[String]) -> bool {
    let mut seen = BTreeSet::new();
    names.iter().all(|n| !n.trim().is_empty() && seen.insert(n))
}

impl Implementation {
    fn valid(&self, record: &[Role]) -> bool {
        self.parameters.len() == record.len() && distinct(&self.modifiers)
    }
}

impl Operation {
    fn valid(&self, record: &[Role]) -> bool {
        self.arguments.contains(&Role::Element)
            && match &self.owner {
                Owner::Implementation(owner) => owner.valid(record),
                Owner::Trait { receiver, .. } => {
                    receiver != &self.point && self.arguments.contains(&Role::Record)
                }
            }
    }

    fn trait_identity(&self) -> Option<&String> {
        match &self.owner {
            Owner::Implementation(_) => None,
            Owner::Trait { identity, .. } => Some(identity),
        }
    }
}

impl Form {
    pub fn endpoints(&self) -> impl Iterator<Item = &Endpoint> {
        self.lower.iter().chain(&self.upper)
    }

    /// The registered keys that belong to this form alone.
    fn keys<'a>(&'a self, record: &'a String) -> impl Iterator<Item = &'a String> {
        let created = self.constructor.iter().map(|c| &c.key);
        [record, &self.operation.key].into_iter().chain(created)
    }

    /// The declarations that belong to this form alone.
    fn identities(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.identity).chain(self.operation.trait_identity())
    }

    /// A form with ends has one type argument, which is the type of each end.
    fn valid_shape(&self) -> bool {
        let count = self.endpoints().count();
        let elements = self.arguments.iter().all(|role| *role == Role::Element);
        if !distinct(&self.modifiers)
            || !elements
            || (count > 0 && self.arguments.len() != 1)
            || !self.operation.valid(&self.arguments)
            || (self.layout == Layout::Constructor) != self.constructor.is_some()
            || self
                .constructor
                .iter()
                .any(|c| !c.owner.valid(&self.arguments) || !c.arguments.contains(&Role::Element))
        {
            return false;
        }
        match self.layout {
            Layout::Empty => count == 0,
            Layout::Constructor => {
                let mut used = BTreeSet::new();
                count > 0
                    && self.endpoints().all(|end| {
                        end.member.is_none()
                            && end.argument.is_some_and(|i| i < count && used.insert(i))
                    })
            }
            Layout::Fields => {
                let mut used = BTreeSet::new();
                count > 0
                    && self.endpoints().all(|end| {
                        end.argument.is_none()
                            && end
                                .member
                                .as_ref()
                                .is_some_and(|name| !name.trim().is_empty() && used.insert(name))
                    })
            }
        }
    }
}

impl IntervalMembership {
    pub(super) fn validate(&self, types: &PureExpressions, namespace: &str) -> Result<(), String> {
        let registered = |key: &str| {
            key.split_once(':')
                .is_some_and(|(ns, name)| ns == namespace && !name.trim().is_empty())
        };
        let scalar = |key: &str| registered(key) && types.types.contains(key);
        if !scalar(&self.result)
            || !distinct(&self.callable_modifiers)
            || self.domains.is_empty()
            || self.forms.is_empty()
            || self.domains.iter().any(|(key, d)| {
                key == &self.result || !scalar(key) || !matches!(d.bits, 8 | 16 | 32 | 64)
            })
        {
            return Err("Invalid interval scalar domain or operation profile".into());
        }
        let mut claimed = BTreeSet::new();
        for (key, form) in &self.forms {
            let mut claims = form.keys(key).map(|k| (true, k));
            let mut names = form.identities().map(|n| (false, n));
            if !form.valid_shape()
                || !claims
                    .all(|c| registered(c.1) && !types.types.contains(c.1) && claimed.insert(c))
                || !names.all(|c| !c.1.trim().is_empty() && claimed.insert(c))
            {
                return Err(format!("Ambiguous interval role for {key}"));
            }
        }
        Ok(())
    }
}
