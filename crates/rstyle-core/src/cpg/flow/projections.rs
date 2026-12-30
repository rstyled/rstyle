//! Which scalar item of a tuple binding a closure changes, and which scalar item a read sees,
//! where the graph proves both completely. What a closure can change of what it captures is a
//! weak definition of the whole binding at the closure's node, which later reads of the binding
//! see. A read of one item of a tuple can't see a change confined to another item, so where
//! the producer says tuple items reach disjoint storage, the edge between the two is left out.
//! The definition stays, as do every overwrite, every other definition and every reason, since
//! the binding still changes where the closure runs.
//!
//! This filters only the exported data edges in `Derived`. Defect analyses use the full
//! conservative set in `Reaching`. The proof relies on complete producer capture paths.
//!
//! Only the narrowest case counts. The closure captures exactly one place, exclusively, and its
//! body reaches nothing else: no call, reference, dereference, adjustment or other name, so no
//! alias and no indirect effect can carry the change elsewhere. The captured place and the read
//! are each a complete path of tuple items from the binding's declared type to a scalar, every
//! step checked against the type it projects from and the type it reaches. Any other step (a
//! dereference, including through a reference held in the tuple, an index or a record's field)
//! and any adjustment leave the whole binding assumed, as do a shared, mixed or second capture.

#[cfg(test)]
mod tests;

use super::super::model::{
    AccessMode, Capture, Function, Node, NodeKind, Ref, RefStatus, TargetKind, TypeKind,
};
use super::super::tree::{Tables, parents};
use crate::runtime_bounds::contracts::ProducerContract;
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap};

/// The projections a producer records as reaching disjoint parts of their base's own
/// storage, with every dereference the language applies on the way recorded.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub producer: ProducerContract,
    pub disjoint: BTreeSet<Projection>,
    /// What a closure's environment stores of each capture, where the producer says.
    #[serde(default)]
    pub captures: Option<super::capture_sources::Profile>,
    /// Where the producer records which parts of the arguments each pattern binds.
    #[serde(default)]
    pub parameter_parts: Option<super::parameter_entries::Observed>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Projection {
    /// An item of a tuple, by its position.
    TupleField,
}

/// Item positions from a binding's own storage to a scalar in it.
type Path = Vec<u32>;

/// By node and symbol: the one scalar item the node changes or sees, or `None` where two
/// facts of the node disagree.
type ByNode<'f> = HashMap<(&'f str, &'f str), Option<Path>>;

/// What each closure node can change of a binding, and what each read sees of one, where
/// that is one scalar item of it.
#[derive(Default)]
pub(super) struct Parts<'f> {
    written: ByNode<'f>,
    read: ByNode<'f>,
}

impl<'f> Parts<'f> {
    pub(super) fn of(function: &'f Function, tables: &Tables<'_>) -> Self {
        let enabled = tables
            .projection_profile()
            .is_some_and(|profile| profile.disjoint.contains(&Projection::TupleField));
        let mut captures = function.nodes.iter().filter_map(sole_capture).peekable();
        if !enabled || captures.peek().is_none() {
            return Self::default();
        }
        let steps = Steps::new(function, tables);
        let mut parts = Self::default();
        for (node, capture) in captures {
            let Some(path) = steps.capture(capture) else {
                continue;
            };
            let key = (node.id.as_str(), capture.symbol.as_str());
            if capture.mode == "exclusive" && steps.direct(node, &capture.symbol) {
                keep(&mut parts.written, key, path.clone());
            }
            keep(&mut parts.read, key, path);
        }
        let above = parents(function);
        let reads = function.accesses.iter();
        for access in reads.filter(|access| access.mode == AccessMode::Read) {
            let key = (access.node.as_str(), access.symbol.as_str());
            if let Some(path) = steps.read(key, &above) {
                keep(&mut parts.read, key, path);
            }
        }
        parts
    }

    /// Whether what the definition at `source` changes of `symbol` lies apart from what the
    /// read at `target` sees of it.
    pub(super) fn apart(&self, source: &str, target: &str, symbol: &str) -> bool {
        let written = self.written.get(&(source, symbol)).and_then(Option::as_ref);
        let read = self.read.get(&(target, symbol)).and_then(Option::as_ref);
        written
            .zip(read)
            .is_some_and(|(written, read)| diverge(written, read))
    }
}

/// Records a node's part of a symbol; a second, different part leaves neither.
fn keep<'f>(table: &mut ByNode<'f>, key: (&'f str, &'f str), path: Path) {
    table
        .entry(key)
        .and_modify(|kept| {
            if kept.as_ref() != Some(&path) {
                *kept = None;
            }
        })
        .or_insert(Some(path));
}

fn diverge(left: &[u32], right: &[u32]) -> bool {
    left.iter().zip(right).any(|(left, right)| left != right)
}

/// A closure that captures exactly one place.
fn sole_capture(node: &Node) -> Option<(&Node, &Capture)> {
    let captures = node.captures.as_deref();
    match captures.filter(|_| node.kind == NodeKind::Closure)? {
        [capture] => Some((node, capture)),
        _ => None,
    }
}

/// What a path is checked against: the unit's types, each binding's declared type, and the
/// function's nodes with the names each one accesses and the references each one has.
struct Steps<'t, 'f> {
    tables: &'t Tables<'t>,
    types: HashMap<&'f str, &'f str>,
    nodes: HashMap<&'f str, &'f Node>,
    names: HashMap<&'f str, Vec<&'f str>>,
    referring: HashMap<&'f str, Vec<&'f Ref>>,
}

impl<'t, 'f> Steps<'t, 'f> {
    fn new(function: &'f Function, tables: &'t Tables<'t>) -> Self {
        let symbols = function.symbols.iter();
        let mut names: HashMap<&str, Vec<&str>> = HashMap::new();
        for access in &function.accesses {
            let node = names.entry(access.node.as_str()).or_default();
            node.push(access.symbol.as_str());
        }
        let mut referring: HashMap<&str, Vec<&Ref>> = HashMap::new();
        for reference in &function.refs {
            let node = referring.entry(reference.node.as_str()).or_default();
            node.push(reference);
        }
        Steps {
            tables,
            types: symbols
                .filter_map(|symbol| Some((symbol.id.as_str(), symbol.ty.as_deref()?)))
                .collect(),
            nodes: function.nodes.iter().map(|n| (n.id.as_str(), n)).collect(),
            names,
            referring,
        }
    }

    /// A captured place that is a complete path of tuple items to a scalar of the capture's type.
    fn capture(&self, capture: &'f Capture) -> Option<Path> {
        let steps: Option<Vec<(u32, &str)>> = capture
            .path
            .iter()
            .map(|step| {
                Some((
                    step.member_index.filter(|_| step.kind == "field")?,
                    step.ty.as_str(),
                ))
            })
            .collect();
        let (path, reached) = self.along(&capture.symbol, steps?)?;
        (reached == capture.ty).then_some(path)
    }

    /// The scalar item a plain read of a name sees: an unadjusted name of the binding's own
    /// type under unadjusted field accesses that select a scalar item of it.
    fn read(
        &self,
        (node, symbol): (&str, &'f str),
        above: &HashMap<&str, &'f Node>,
    ) -> Option<Path> {
        let name = *self.nodes.get(node)?;
        let plain = name.kind == NodeKind::Identifier
            && !name.has_adjustments()
            && name.ty.as_deref() == Some(*self.types.get(symbol)?);
        if !plain {
            return None;
        }
        let mut steps = Vec::new();
        let mut below = name;
        while let Some(&access) = above.get(below.id.as_str()) {
            if access.kind != NodeKind::FieldAccess {
                break;
            }
            if access.children.len() != 1 || access.has_adjustments() {
                return None;
            }
            steps.push((access.member_index?, access.ty.as_deref()?));
            below = access;
        }
        Some(self.along(symbol, steps)?.0)
    }

    /// The positions of `steps` from the binding's declared type, where each one is an item
    /// of a tuple of the type it reaches and the last one reaches a scalar.
    fn along(&self, symbol: &str, steps: Vec<(u32, &'f str)>) -> Option<(Path, &'f str)> {
        let mut base = *self.types.get(symbol)?;
        let mut path = Path::new();
        for (index, reached) in steps {
            if self.item(base, index)? != reached {
                return None;
            }
            path.push(index);
            base = reached;
        }
        (!path.is_empty() && self.scalar(base)).then_some((path, base))
    }

    fn item(&self, tuple: &str, index: u32) -> Option<&'t str> {
        let ty = self.tables.ty(tuple).ok()?;
        let items = ty.items.as_deref().filter(|_| ty.kind == TypeKind::Tuple)?;
        items.get(usize::try_from(index).ok()?).map(String::as_str)
    }

    fn scalar(&self, ty: &str) -> bool {
        let kind = self.tables.ty(ty).map(|ty| ty.kind);
        matches!(
            kind,
            Ok(TypeKind::Integer | TypeKind::Float | TypeKind::Bool | TypeKind::Char)
        )
    }

    /// Whether a closure's body reaches nothing but its one captured name: blocks, literals,
    /// field accesses, and operators and assignments over scalars, none adjusted, modified,
    /// referring to anything but the binding, or naming anything else.
    fn direct(&self, closure: &Node, symbol: &str) -> bool {
        let mut pending: Vec<&str> = closure.children.iter().map(String::as_str).collect();
        while let Some(id) = pending.pop() {
            let Some(node) = self.nodes.get(id) else {
                return false;
            };
            let bare = !node.has_adjustments()
                && node.modifiers.is_empty()
                && node.extension.is_none()
                && self
                    .referring
                    .get(id)
                    .is_none_or(|refs| refs.iter().all(|r| resolves_to(r, symbol)));
            if !bare || !self.only(node, symbol) {
                return false;
            }
            pending.extend(node.children.iter().map(String::as_str));
        }
        true
    }

    fn only(&self, node: &Node, symbol: &str) -> bool {
        let scalar = |id: &String| {
            let ty = self
                .nodes
                .get(id.as_str())
                .and_then(|child| child.ty.as_deref());
            ty.is_some_and(|ty| self.scalar(ty))
        };
        match node.kind {
            NodeKind::Block
            | NodeKind::ExpressionStatement
            | NodeKind::Literal
            | NodeKind::FieldAccess => true,
            NodeKind::Identifier => {
                let names = self.names.get(node.id.as_str());
                names.is_some_and(|names| names.iter().all(|name| *name == symbol))
            }
            NodeKind::Operator | NodeKind::Assignment | NodeKind::CompoundAssignment => {
                node.children.iter().all(scalar)
            }
            _ => false,
        }
    }
}

/// A reference that only resolves a name to the binding: no call, dispatch or selection.
pub(super) fn resolves_to(reference: &Ref, symbol: &str) -> bool {
    let Ref {
        node: _,
        status,
        target,
        selected,
        closure,
        dispatch,
        via,
        bounds,
        instance_arguments,
        selected_arguments,
        signature,
        arguments,
        instance,
        calls_back,
        drives,
        reason,
        item,
    } = reference;
    let binding = target.as_ref().is_some_and(|target| {
        target.kind == TargetKind::Symbol
            && target.id.as_deref() == Some(symbol)
            && target.operation.is_none()
    });
    let nothing_else = selected.is_none()
        && closure.is_none()
        && dispatch.is_none()
        && via.is_none()
        && bounds.is_none()
        && instance_arguments.is_none()
        && selected_arguments.is_none()
        && signature.is_none()
        && arguments.is_none()
        && instance.is_none()
        && calls_back.is_none()
        && drives.is_none()
        && reason.is_none()
        && item.is_none();
    *status == RefStatus::Resolved && binding && nothing_else
}
