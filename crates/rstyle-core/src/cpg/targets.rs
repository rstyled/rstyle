//! Which functions a call can enter, and which places an overloaded dereference can reach,
//! where the unit itself settles it.
//!
//! An answer is complete: nothing else can be entered or reached there. A call that depends on
//! a parameter has no answer of its own, only one for each call that supplies the parameter,
//! so what callers the unit doesn't show pass in never makes an answer wrong. Anything the
//! trace can't follow leaves the whole answer unknown, with the first reason.
//!
//! An answer is about one evaluation of its node. That the node is evaluated, by which body and
//! how often, is for the flow to say: a closure's calls are listed with the function around it.

use super::flow::{declared, entries, syntax_gap, usable};
use super::model::{Coverage, Definition, Dispatch, Function, Node, NodeKind, TypeKind, Unit};
use super::settled::{self, SettledBranch};
use super::tree::Tables;
use crate::runtime_bounds::contracts::ProducerContract;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use trace::{At, Called, Place, Root, Trace, reference_mode};

mod trace;

/// What every answer reads. None follows from a part the producer did not cover.
const READ: [&str; 4] = ["dispatch", "mutability", "resolution", "types"];

/// The words one frontend uses for what no neutral field says.
///
/// A frontend whose profile has this section also promises that in its language and its graphs:
/// - A block without modifiers has the value of its last child, and a body has the value of its
///   root. Only a `return` or a `propagate` node lets a body return anything else.
/// - A call of an `async` body, of one that yields, or of one that is a closure doesn't run it.
/// - A receiver is argument 0 and the parameters follow it. The operands of an overloaded
///   operator are the arguments of the function it calls, in the same order.
/// - What a reference refers to before an `unsize` adjustment has exactly the type that the
///   adjustment starts from.
/// - An interface has at most one implementation that applies to a type, and nothing but the
///   object's type and the interface's arguments chooses it. One for a type of this unit that an
///   object of an interface of this unit has is itself in this unit.
/// - Two definitions of one unit have different IDs. An `abstract` member has no body, so each
///   implementation defines it. A type that a program declares is a record or a sum, or is opaque
///   where another name hides it.
/// - What `approximated` types and resolution leave out isn't stated as something else.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub producer: ProducerContract,
    /// The adjustment that makes a pointer to a function of the function.
    pub function_pointer: String,
    /// Modifiers of a block that leave its value to its last expression.
    pub transparent_blocks: Vec<String>,
    /// Modifiers of a function that leave a call with the body it names.
    pub fixed_bodies: Vec<String>,
    /// The modifier of a function in whose place another body may run. It isn't one of
    /// `fixed_bodies`, and no caller's cost takes in the cost of such a body.
    pub replaceable: String,
    pub parameters: Parameters,
}

/// Where a definition says which parameters it takes. The record of a type doesn't list an
/// argument of every kind, so only a type that takes none is known by its definition alone.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Parameters {
    pub extension: String,
    /// The path to the list with one entry for each parameter, in the extension's value.
    pub kinds: String,
}

/// Why an answer isn't complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The function's own caller decides.
    Parameter,
    Mutable,
    Uninitialized,
    /// A pattern took the value out of another.
    Pattern,
    /// The value was read from a member, an element or a temporary.
    Stored,
    Global,
    /// A conversion this can't follow. A parameter whose type is written in another way in the
    /// signature than in the body counts as one, as when only the signature names a lifetime.
    Converted,
    Closure,
    NoBody,
    /// What a call returns isn't known.
    Result,
    /// The call only makes a value that runs the body later, if at all.
    Deferred,
    /// A modifier of the function may let another body run in its place.
    Replaceable,
    /// Control can leave before the last expression.
    Leaves,
    Expression,
    /// The target depends on a type parameter.
    Generic,
    /// Nothing shows that one definition alone implements the member for the object's type.
    Implementation,
    /// A conversion runs a function that the graph doesn't name, or names in the call's place.
    Implicit,
    /// More steps than this takes.
    Depth,
    /// The producer didn't cover it.
    Incomplete,
}

/// The functions the last call of `chain` can enter, in the activation the calls before it
/// started. The first is in the function whose record this is.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct CallTargets {
    pub chain: Vec<String>,
    pub dispatch: Dispatch,
    #[serde(flatten)]
    pub entered: Entered,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum Entered {
    Complete {
        /// Functions of the unit, by ID.
        bodies: Vec<String>,
        /// What the receiver can refer to, when its type chose the body.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        objects: Vec<Object>,
    },
    Unknown {
        because: Reason,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Object {
    #[serde(rename = "type")]
    pub ty: String,
    pub place: Location,
}

/// A symbol or the temporary an expression makes, and the members from there.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Location {
    #[serde(flatten)]
    pub root: Origin,
    pub path: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Symbol(String),
    Node(String),
}

/// The places an overloaded dereference or index can reach, if the function it calls returns.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ReachedPlaces {
    pub node: String,
    /// How the function it calls borrows the operand.
    pub borrow: String,
    #[serde(flatten)]
    pub reached: Reached,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum Reached {
    Complete { places: Vec<Location> },
    Unknown { because: Reason },
}

/// Where control goes in one function: what its calls enter and reach, and the branches that
/// take the same arm every time. A function whose tree can't be read has no calls or places here,
/// and still its branches.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Targets {
    /// Which functions its calls can enter, where the unit settles it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<CallTargets>,
    /// The places its overloaded dereferences and indexes can reach.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<ReachedPlaces>,
    /// The branches that are settled in the unit's configuration.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<SettledBranch>,
}

pub struct Query<'t, 'a> {
    tables: &'t Tables<'a>,
    coverage: &'a Coverage,
    profile: &'a Profile,
    /// The definitions that implement each member of an interface.
    implementations: HashMap<&'a str, Vec<&'a Definition>>,
    /// The functions whose body a call may not run, and why.
    later: HashMap<&'a str, Reason>,
}

impl<'t, 'a> Query<'t, 'a> {
    pub fn new(
        (unit, coverage): (&'a Unit, &'a Coverage),
        tables: &'t Tables<'a>,
        profile: &'a Profile,
    ) -> Self {
        let mut implementations: HashMap<_, Vec<_>> = HashMap::new();
        for definition in &unit.definitions {
            if let Some(member) = definition.implements.as_deref() {
                implementations.entry(member).or_default().push(definition);
            }
        }
        let functions = unit.functions.iter().flatten();
        let later = functions.filter_map(|function| {
            let reason = trace::later((coverage, profile), function)?;
            Some((function.id.as_str(), reason))
        });
        Self {
            tables,
            coverage,
            profile,
            implementations,
            later: later.collect(),
        }
    }

    pub fn inspect(&self, function: &'a Function) -> Targets {
        let trace = Trace::new(self);
        let mut found = Targets {
            branches: settled::inspect(self.coverage, function),
            ..Targets::default()
        };
        let Some(at) = trace.start(function) else {
            return found;
        };
        let gap = self.gap(function);
        for (node, dispatch) in calls(&at) {
            let entered = match gap {
                Some(reason) => Err(reason),
                None => trace.called(&at, node),
            };
            if self.elsewhere(dispatch, &entered) {
                continue;
            }
            let supplied = match &entered {
                Ok(called) => self.supplied(&trace, (&at, node), called),
                Err(_) => Vec::new(),
            };
            let reached = entered.as_ref().map_err(|reason| *reason);
            found
                .places
                .extend(self.reached(&trace, (&at, node), reached));
            found.calls.push(CallTargets {
                chain: vec![node.id.clone()],
                dispatch,
                entered: published(entered),
            });
            found.calls.extend(supplied);
        }
        found
    }

    /// The first part every answer reads that this function isn't covered for.
    fn gap(&self, function: &Function) -> Option<Reason> {
        let (_, capabilities) = entries(self.coverage, function);
        let covered = READ.iter().all(|name| usable(declared(capabilities, name)));
        let whole = syntax_gap(self.coverage, function).is_none();
        (!covered || !whole).then_some(Reason::Incomplete)
    }

    /// A call that names a function outside the unit says so itself.
    fn elsewhere(&self, dispatch: Dispatch, entered: &Result<Called<'a>, Reason>) -> bool {
        matches!(dispatch, Dispatch::Static | Dispatch::Method)
            && matches!(entered, Err(Reason::NoBody))
    }

    /// The calls of the one function `outer` enters that nothing but its arguments decides.
    fn supplied(
        &self,
        trace: &Trace<'_, 'a>,
        (at, outer): (&At<'a>, &'a Node),
        called: &Called<'a>,
    ) -> Vec<CallTargets> {
        let [body] = called.bodies[..] else {
            return Vec::new();
        };
        let followed = self.takes_callable(body) && !at.in_closure(outer);
        let Some(own) = trace.start(body).filter(|_| followed) else {
            return Vec::new();
        };
        let open = calls(&own)
            .filter(|(node, _)| matches!(trace.called(&own, node), Err(Reason::Parameter)));
        open.map(|(inner, dispatch)| {
            let entered = trace.enter((at, outer), body).and_then(|within| {
                let called = trace.called(&within, inner)?;
                // What only the callee's activation holds has no name in this function.
                let gone = |(_, place): &(&str, Place<'a>)| place.at(&within);
                match called.objects.iter().any(gone) {
                    true => Err(Reason::Result),
                    false => Ok(called),
                }
            });
            CallTargets {
                chain: vec![outer.id.clone(), inner.id.clone()],
                dispatch,
                entered: published(entered),
            }
        })
        .collect()
    }

    /// Whether a caller can hand this function a function or an object.
    fn takes_callable(&self, function: &Function) -> bool {
        let signature = &function.signature;
        let receiver = signature.receiver.iter().map(|receiver| &receiver.ty);
        let parameters = signature.parameters.iter().map(|parameter| &parameter.ty);
        receiver.chain(parameters).any(|id| {
            let Ok(ty) = self.tables.ty(id) else {
                return false;
            };
            let target = ty.target.as_deref().and_then(|id| self.tables.ty(id).ok());
            ty.kind == TypeKind::Function
                || (ty.kind == TypeKind::Reference
                    && target.is_some_and(|target| target.kind == TypeKind::Interface))
        })
    }

    /// What an overloaded dereference or index reaches.
    fn reached(
        &self,
        trace: &Trace<'_, 'a>,
        (at, node): (&At<'a>, &'a Node),
        entered: Result<&Called<'a>, Reason>,
    ) -> Option<ReachedPlaces> {
        if !dereferences(node) {
            return None;
        }
        let operand = at.body().child(node, 0).ok()?;
        let borrow = reference_mode(self.tables, trace::adjusted_type(operand)?)?;
        let places = entered.and_then(|_| trace.reached(at, node));
        Some(ReachedPlaces {
            node: node.id.clone(),
            borrow: borrow.to_owned(),
            reached: match places {
                Ok(places) => Reached::Complete {
                    places: places.iter().map(location).collect(),
                },
                Err(because) => Reached::Unknown { because },
            },
        })
    }
}

/// The nodes that call a function in this body, and how each finds it.
fn calls<'b, 'a>(at: &'b At<'a>) -> impl Iterator<Item = (&'a Node, Dispatch)> + use<'b, 'a> {
    let body = at.body();
    body.function.nodes.iter().filter_map(|node| {
        let reference = body.reference(&node.id).filter(|_| calling(node))?;
        let dispatch = reference.dispatch?;
        (dispatch != Dispatch::Builtin).then_some((node, dispatch))
    })
}

fn calling(node: &Node) -> bool {
    matches!(
        node.kind,
        NodeKind::Call | NodeKind::Operator | NodeKind::IndexAccess | NodeKind::CompoundAssignment
    )
}

/// A dereference or an index, whose value is a place its function gives.
fn dereferences(node: &Node) -> bool {
    node.kind == NodeKind::IndexAccess || trace::dereference(node)
}

fn published(entered: Result<Called<'_>, Reason>) -> Entered {
    let called = match entered {
        Ok(called) => called,
        Err(because) => return Entered::Unknown { because },
    };
    let object = |(ty, place): &(&str, Place<'_>)| Object {
        ty: (*ty).to_owned(),
        place: location(place),
    };
    Entered::Complete {
        bodies: called.bodies.iter().map(|body| body.id.clone()).collect(),
        objects: called.objects.iter().map(object).collect(),
    }
}

fn location(place: &Place<'_>) -> Location {
    Location {
        root: match place.root {
            Root::Symbol(id) => Origin::Symbol(id.to_owned()),
            Root::Node(id) => Origin::Node(id.to_owned()),
        },
        path: place.path.iter().map(|&member| member.to_owned()).collect(),
    }
}

#[cfg(test)]
mod tests;
