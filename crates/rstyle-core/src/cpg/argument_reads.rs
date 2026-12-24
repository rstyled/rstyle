//! Preconditions for an ordered argument read, conditional on execution.
//! Static type pairs are reported separately, without a read, effect or cursor position.
//! No memory, reachability, calling-convention or value facts are inferred.

use super::model::{Document, DocumentKind, Function, Layout, Node, NodeKind, Status, TypeKind};
use super::tree::Tables;
use crate::runtime_bounds::contracts::{ArgumentReads as Contract, ArgumentScalar as Scalar};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod evidence;
mod pointers;
use pointers::Domain;
mod shape;
#[cfg(test)]
mod tests;

impl Contract {
    fn accepts(&self, doc: &Document) -> Option<()> {
        let unit = doc.unit.as_ref()?;
        let usable = |s| matches!(s, Status::Supported | Status::Approximated);
        (doc.layout == Layout::Bundled
            && doc.document == DocumentKind::Unit
            && doc.unit_ref.is_none()
            && doc.function.is_none()
            && unit.language.version == self.language_version
            && unit.toolchain.name == self.compiler
            && unit.target.triple == self.target
            && unit.target.pointer_width == self.pointer_width
            && doc.coverage.capabilities.get("evaluation-order")?.status == Status::Supported
            && doc.coverage.capabilities.get("macro-provenance")?.status == Status::Supported
            && [
                "aliasing",
                "dispatch",
                "integer-semantics",
                "mutability",
                "resolution",
                "types",
            ]
            .iter()
            .all(|key| {
                doc.coverage
                    .capabilities
                    .get(*key)
                    .is_some_and(|c| usable(c.status))
            })
            && [
                "ast", "cfg", "method", "place", "ref", "symbol", "type", "unit",
            ]
            .iter()
            .all(|key| {
                doc.coverage
                    .layers
                    .get(*key)
                    .is_some_and(|c| usable(c.status))
            }))
        .then_some(())
    }

    fn scalar(&self, tables: &Tables<'_>, ty: &str) -> Option<Scalar> {
        let t = tables.ty(ty).ok()?;
        self.scalars.get(t.key.as_ref()?)?.checked(t)
    }
}

/// The first inconclusive or failed read ends the series.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Matched,
    Exhausted,
    Incompatible,
    Unrepresentable,
    UnknownValue,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Read {
    pub caller: String,
    pub call: String,
    /// Resolved definition and the unique body supplying its requests.
    pub callee: String,
    pub reader: String,
    pub read: String,
    /// Zero-based position after the last fixed argument.
    pub position: usize,
    pub operand: Option<String>,
    pub actual: Option<String>,
    pub requested: String,
    pub outcome: Outcome,
}

/// Comparison of one operand and one requested type, irrespective of execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Compatibility {
    Compatible,
    Incompatible,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct TypePair {
    pub caller: String,
    pub call: String,
    pub callee: String,
    pub body: String,
    pub operand: String,
    pub actual: String,
    pub request_site: String,
    pub requested: String,
    /// Definition of the resolved operation at the request site.
    pub operation: String,
    pub compatibility: Compatibility,
}

struct Argument<'a> {
    node: &'a Node,
    domain: Domain<'a>,
    integer: Option<i128>,
}

impl Scalar {
    fn checked(self, t: &super::model::Type) -> Option<Self> {
        (!t.id.is_empty()
            && self.kind == t.kind
            && Some(self.bits) == t.bits
            && self.signed == t.signed
            && self.pointer_sized == t.pointer_sized.unwrap_or(false)
            && evidence::primitive(t))
        .then_some(self)
    }

    fn contains(self, value: i128) -> bool {
        let limit = 1_i128 << (self.bits - u32::from(self.signed == Some(true)));
        let minimum = if self.signed == Some(true) { -limit } else { 0 };
        (minimum..limit).contains(&value)
    }
}

impl Argument<'_> {
    fn compare(&self, requested: Domain<'_>) -> Outcome {
        let (actual, requested) = match (self.domain, requested) {
            (Domain::Scalar(a), Domain::Scalar(b)) => (a, b),
            (Domain::Pointer(a), Domain::Pointer(b)) if a.compatible(b) => return Outcome::Matched,
            _ => return Outcome::Incompatible,
        };
        if actual.kind != requested.kind || actual.bits != requested.bits {
            return Outcome::Incompatible;
        }
        if actual.signed == requested.signed {
            return Outcome::Matched;
        }
        match self.integer {
            None => Outcome::UnknownValue,
            Some(n) if requested.contains(n) => Outcome::Matched,
            Some(_) => Outcome::Unrepresentable,
        }
    }
}

/// Read a decoded scalar literal or one primitive negation. Its value is local to this proof.
fn literal(node: &Node, ty: Scalar, negative: bool) -> Option<Option<i128>> {
    let value = node.value.as_ref()?;
    let text = value.scalar_text()?;
    if node.kind != NodeKind::Literal
        || !node.children.is_empty()
        || node.adjustments.is_some()
        || node.operator.is_some()
        || !node.modifiers.is_empty()
    {
        return None;
    }
    if ty.kind == TypeKind::Float {
        return (value.kind == "float" && text.parse::<f64>().ok()?.is_finite() && !negative)
            .then_some(None);
    }
    let magnitude = i128::try_from(value.integer_magnitude()?).ok()?;
    let n = if negative {
        magnitude.checked_neg()?
    } else {
        magnitude
    };
    (ty.contains(n) && (!negative || ty.signed == Some(true))).then_some(Some(n))
}

struct Requests<'a> {
    library: &'a str,
    reads: Vec<(&'a Node, Domain<'a>)>,
}

/// Only the validated request sequence is shared. A caller always starts at position zero.
pub(super) struct Query<'t, 'a> {
    tables: &'t Tables<'a>,
    contract: &'t Contract,
    readers: BTreeMap<&'a str, Option<Requests<'a>>>,
    function_types: bool,
}

impl<'t, 'a> Query<'t, 'a> {
    pub(super) fn new(doc: &Document, tables: &'t Tables<'a>) -> Option<Self> {
        let contract = tables.pure_expressions()?.argument_reads.as_ref()?;
        contract.accepts(doc)?;
        let unit = doc.unit.as_ref()?;
        if !unit
            .definitions
            .iter()
            .any(|d| d.operation.as_ref() == Some(&contract.operation))
        {
            return None;
        }
        // Body IDs scope all call, operand and read IDs in the report.
        let mut ids: Vec<_> = unit
            .functions
            .as_deref()?
            .iter()
            .map(|f| f.id.as_str())
            .collect();
        ids.sort_unstable();
        if ids.windows(2).any(|pair| pair[0] == pair[1]) {
            return None;
        }
        Some(Self {
            tables,
            contract,
            readers: BTreeMap::new(),
            function_types: contract.has_consistent_classes(&unit.types),
        })
    }

    pub(super) fn inspect(&mut self, caller: &Function) -> Option<Box<[Read]>> {
        if caller.signature.modifiers != self.contract.caller {
            return None;
        }
        let frame = self.frame(&caller.definition)?;
        let mut reads = Vec::with_capacity(frame.requests.len());
        for (position, (node, requested)) in frame.requests.iter().enumerate() {
            let arg = frame.extras.get(position);
            let outcome = arg.map_or(Outcome::Exhausted, |a| a.compare(*requested));
            reads.push(Read {
                caller: caller.id.clone(),
                call: frame.call.to_owned(),
                callee: frame.callee.to_owned(),
                reader: frame.reader.to_owned(),
                read: node.id.clone(),
                position,
                operand: arg.map(|a| a.node.id.clone()),
                actual: arg.and_then(|a| a.node.ty.clone()),
                requested: node.ty.clone()?,
                outcome,
            });
            if outcome != Outcome::Matched {
                break;
            }
        }
        Some(reads.into_boxed_slice())
    }
}
