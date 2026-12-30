//! Where each slot of a closure's environment gets what it holds, and what the closure's body
//! selects of it. A slot stores either the captured place's own value, as it was when the
//! closure was made, or a borrow of the place. The producer's contract says which capture mode
//! does which and how the environment's items line up with the captures; each slot is checked
//! against its capture's type, and each capture path against the types it passes through.
//!
//! A slot that stores a value gets the definitions of its root that reach the closure's node,
//! where nothing else can change the root. Each read of the root in the body is matched to the
//! one capture its place starts with, by a chain of checked projections from the root's declared
//! type. Propagate a stored definition to a body read only when the whole slot is structurally
//! copied, unchanged by the body, and read without traversing a reference. A cloned environment
//! can have different field values when a slot has a user-defined cloning operation.
//!
//! Anything not proven leaves the answer out: a slot or path that doesn't check, a read the
//! chains don't account for, an adjustment other than a built-in dereference, a nested closure
//! over the root, a mode the contract doesn't name. A borrow's referent and what it reaches are
//! never followed, and no lifetime is assumed: nothing here says what the place holds when the
//! closure runs, or anything of a drop. This adds facts beside the data edges and changes none.

#[cfg(test)]
mod tests;

use super::super::model::{AccessMode, Capture, CaptureStep, Function, Node, NodeKind, Ref, Type};
use super::super::model::{Coverage, TypeKind};
use super::super::tree::{Tables, parents};
use super::projections::resolves_to;
use super::{Flow, Reaching, Vertex, changed_elsewhere, complete_accesses, written_late};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// How deep a type is followed to say whether it is copied.
const DEPTH: u8 = 32;

/// What a producer promises of closure environments: the environment is a tuple of one item
/// per capture, in the order the captures are listed, holding what each capture mode stores.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Capture modes whose slot stores the captured place's own value.
    pub by_value: BTreeSet<String>,
    /// Capture modes whose slot stores a reference to the place, of this mode.
    pub borrows: BTreeMap<String, Borrow>,
    /// Tuples and fixed-length sequences are copied, or moved, as their items are.
    pub aggregates: bool,
    pub copied: Copied,
    pub moved: Moved,
}

/// What a value is copied by, never moved.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Copied {
    /// Built-in types whose duplication preserves their value, including when a closure is cloned.
    pub kinds: BTreeSet<TypeKind>,
    pub modifiers: BTreeSet<String>,
    /// Modes of references that are copied.
    pub references: BTreeSet<String>,
}

/// What marks a type whose values are moved, never copied.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Moved {
    pub modifiers: BTreeSet<String>,
    /// Modes of pointers that own their target.
    pub pointers: BTreeSet<String>,
}

impl Profile {
    pub(crate) fn validate(&self) -> Result<(), String> {
        let both = self.by_value.iter().find(|m| self.borrows.contains_key(*m));
        if let Some(mode) = both {
            return Err(format!(
                "Capture mode {mode} both stores a value and borrows"
            ));
        }
        let modifiers = &self.copied.modifiers;
        if let Some(both) = modifiers.intersection(&self.moved.modifiers).next() {
            return Err(format!("Modifier {both} marks both copied and moved types"));
        }
        Ok(())
    }
}

/// The reference a borrowing slot stores.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Borrow {
    Shared,
    Exclusive,
}

impl Borrow {
    fn mode(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Exclusive => "exclusive",
        }
    }
}

/// What a slot holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Storage {
    /// A copy of the place's value: the place keeps its own.
    Copy,
    /// The place's value, moved out of it.
    Move,
    /// The place's value, of a type not known to be copied or moved.
    Value,
    Shared,
    Exclusive,
}

impl Storage {
    fn stores_value(self) -> bool {
        matches!(self, Self::Copy | Self::Move | Self::Value)
    }
}

/// One projection from a slot's place to what a read in the body selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// An item of a tuple or a field of a record, by position.
    Field(u32),
    /// An element of a sequence.
    Index,
    /// The target of a pointer that owns it.
    Owned,
    /// The target of a reference.
    Referent,
}

/// One slot of a closure's environment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureSource {
    /// The captured place's root binding.
    pub symbol: String,
    /// The slot's position in the environment.
    pub slot: usize,
    pub storage: Storage,
    /// The capture is of the binding itself, not a part of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
    /// Definitions reaching the original construction of a slot that stores a value.
    /// These describe that construction even if a later clone could replace the value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stored: Vec<String>,
    pub uses: Vec<SlotUse>,
}

/// A read of the slot in the closure's body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotUse {
    /// The outermost node of the place the read selects.
    pub node: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projections: Vec<Step>,
    /// Definitions visible to this read when the entire slot preserves its contents across
    /// duplication and the body cannot write to it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
}

/// A projection with the type it reaches.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Typed<'a> {
    step: Step,
    ty: &'a str,
}

/// A read of a root, from its name to the outermost projection over it.
struct Chain<'a> {
    nodes: Vec<&'a str>,
    path: Vec<Typed<'a>>,
    top: &'a Node,
}

impl<'a> Chain<'a> {
    /// Extends the read by one projection over its outermost node.
    fn climb(&mut self, parent: &'a Node, typed: Typed<'a>) {
        self.path.push(typed);
        self.nodes.push(parent.id.as_str());
        self.top = parent;
    }
}

/// In-place coroutine traversal can end a route that really continues past construction.
/// An opaque exit, a caught residual or a jump with an ambiguous label can also hide a
/// reaching definition. An or-pattern may bind the same symbol at alternative sites,
/// which sequential traversal treats as successive writes to that symbol.
/// Do not use partial paths to characterize stored values.
pub(super) fn uncertain(node: &Node) -> bool {
    match node.kind {
        NodeKind::Closure => node.modifiers.iter().any(|m| m == "coroutine"),
        NodeKind::Unsupported
        | NodeKind::Extension
        | NodeKind::PatternOr
        | NodeKind::Propagate
        | NodeKind::Yield
        | NodeKind::Break
        | NodeKind::Continue => true,
        _ => false,
    }
}

/// Limit the number of per-root scans, including across nested closure flows.
fn eligible(function: &Function) -> bool {
    const MAX_SLOTS: usize = 128;
    let mut remaining = MAX_SLOTS;
    for node in &function.nodes {
        let slots = node.captures.as_ref().map_or(0, Vec::len);
        if slots > remaining || uncertain(node) {
            return false;
        }
        remaining -= slots;
    }
    true
}

/// Each closure made in this flow whose environment the graph proves, by its node.
pub(super) fn derive(
    (coverage, tables): (&Coverage, &Tables<'_>),
    (function, flow): (&Function, &Flow<'_>),
    (reaching, unshown): (Option<&Reaching<'_>>, &BTreeSet<&str>),
) -> BTreeMap<String, Vec<CaptureSource>> {
    let profile = tables
        .projection_profile()
        .and_then(|p| p.captures.as_ref());
    let made = function
        .nodes
        .iter()
        .filter(|node| {
            node.kind == NodeKind::Closure && node.captures.as_ref().is_some_and(|c| !c.is_empty())
        })
        .filter_map(|node| Some((node, flow.vertex(&node.id)?)));
    let mut made = made.peekable();
    let (Some(profile), Some(reaching)) = (profile, reaching) else {
        return BTreeMap::new();
    };
    if !eligible(function) {
        return BTreeMap::new();
    }
    if made.peek().is_none() || complete_accesses(coverage, function).is_err() {
        return BTreeMap::new();
    }
    let env = Environment::new(function, tables, profile);
    if !env.access_nodes_present() {
        return BTreeMap::new();
    }
    let mut classified = Classifications::new();
    let mut found: BTreeMap<String, Vec<CaptureSource>> = made
        .filter_map(|(closure, vertex)| {
            let outer = Outer {
                flow,
                reaching,
                unshown,
                vertex,
            };
            Some((
                closure.id.clone(),
                env.closure(closure, &outer, &mut classified)?,
            ))
        })
        .collect();
    found.retain(|_, slots| !slots.is_empty());
    found
}

/// The flow a closure is made in: what reaches each vertex, and the roots something other
/// than their names can change there.
struct Outer<'a> {
    vertex: Vertex,
    flow: &'a Flow<'a>,
    reaching: &'a Reaching<'a>,
    unshown: &'a BTreeSet<&'a str>,
}

impl Outer<'_> {
    /// The root's definitions that reach the closure, where nothing else can change it.
    fn stored(&self, symbol: &str) -> Vec<String> {
        if self.unshown.contains(symbol) {
            return Vec::new();
        }
        let definitions = self.reaching.definitions.iter().enumerate();
        let reaching = definitions
            .filter(|(index, d)| d.symbol == symbol && self.reaching.reaches(*index, self.vertex))
            .map(|(_, d)| self.flow.id(d.vertex).to_owned());
        reaching.collect::<BTreeSet<_>>().into_iter().collect()
    }
}

/// Construction and duplication are distinct. An ordinary copy may preserve bits even
/// when an explicit clone of the same type runs user code.
#[derive(Clone, Copy)]
struct Slot {
    storage: Storage,
    structural: bool,
}

#[derive(Clone, Copy, Default)]
struct Transfer {
    copied: bool,
    moved: bool,
    structural: bool,
}

impl Transfer {
    fn aggregate(self, other: Self) -> Self {
        Self {
            copied: self.copied && other.copied,
            structural: self.structural && other.structural,
            moved: self.moved || other.moved,
        }
    }

    fn include(&mut self, fields: impl Iterator<Item = Self>) {
        if let Some(combined) = fields.reduce(Self::aggregate) {
            self.copied |= combined.copied;
            self.structural |= combined.structural;
            self.moved |= combined.moved;
        }
    }

    fn slot(self) -> Option<Slot> {
        let storage = match (self.copied, self.moved) {
            (true, false) => Storage::Copy,
            (false, true) => Storage::Move,
            (false, false) => Storage::Value,
            (true, true) => return None,
        };
        Some(Slot {
            storage,
            structural: self.structural,
        })
    }
}

/// Both successful and inconclusive answers depend on the remaining descent budget.
type Classifications<'a> = HashMap<(&'a str, u8), Transfer>;

/// The function's nodes, names and types, under the producer's promise.
struct Environment<'a> {
    function: &'a Function,
    tables: &'a Tables<'a>,
    profile: &'a Profile,
    nodes: HashMap<&'a str, &'a Node>,
    above: HashMap<&'a str, &'a Node>,
    declared: HashMap<&'a str, &'a str>,
    referring: HashMap<&'a str, Vec<&'a Ref>>,
}

impl<'a> Environment<'a> {
    fn new(function: &'a Function, tables: &'a Tables<'a>, profile: &'a Profile) -> Self {
        let mut referring: HashMap<&str, Vec<&Ref>> = HashMap::new();
        for reference in &function.refs {
            referring
                .entry(&reference.node)
                .or_default()
                .push(reference);
        }
        let symbols = function.symbols.iter();
        Self {
            function,
            tables,
            profile,
            nodes: function.nodes.iter().map(|n| (n.id.as_str(), n)).collect(),
            above: parents(function),
            declared: symbols
                .filter_map(|symbol| Some((symbol.id.as_str(), symbol.ty.as_deref()?)))
                .collect(),
            referring,
        }
    }

    /// An unplaced access could hide a write in a closure or in the enclosing flow.
    fn access_nodes_present(&self) -> bool {
        self.nodes.len() == self.function.nodes.len()
            && self
                .function
                .accesses
                .iter()
                .all(|a| self.nodes.contains_key(a.node.as_str()))
    }

    /// Each capture of the closure whose slot, path and reads check; none when a slot doesn't.
    fn closure(
        &self,
        closure: &'a Node,
        outer: &Outer<'_>,
        classified: &mut Classifications<'a>,
    ) -> Option<Vec<CaptureSource>> {
        let captures = closure.captures.as_deref()?;
        let slots = self.slots(closure, captures.len())?;
        let storage: Vec<Slot> = captures
            .iter()
            .zip(slots)
            .map(|(capture, slot)| self.storage(capture, slot, classified))
            .collect::<Option<_>>()?;
        let paths: Vec<Vec<Typed<'a>>> = captures
            .iter()
            .map(|capture| self.capture_path(capture))
            .collect::<Option<_>>()?;
        let body = Body::of(self, closure);
        let mut found = Vec::new();
        for symbol in captures
            .iter()
            .map(|c| c.symbol.as_str())
            .collect::<BTreeSet<_>>()
        {
            let Some(uses) = self.uses(symbol, &body, (captures, &paths)) else {
                continue;
            };
            let read = Reads {
                symbol,
                unchanged: body.unchanged(self, symbol),
                uses: &uses,
            };
            found.extend(self.sources(read, (captures, &paths, &storage), outer));
        }
        found.sort_by_key(|source| source.slot);
        Some(found)
    }

    /// The environment's items, one per capture.
    fn slots(&self, closure: &Node, count: usize) -> Option<&'a [String]> {
        let ty = self.tables.ty(closure.ty.as_deref()?).ok()?;
        let environment = ty
            .environment
            .as_deref()
            .filter(|_| ty.kind == TypeKind::Closure)?;
        let environment = self.tables.ty(environment).ok()?;
        let items = environment.items.as_deref();
        let items = items.filter(|_| environment.kind == TypeKind::Tuple)?;
        (items.len() == count).then_some(items)
    }

    /// What a slot holds, where its type is what the capture's mode stores.
    fn storage(
        &self,
        capture: &Capture,
        slot: &str,
        classified: &mut Classifications<'a>,
    ) -> Option<Slot> {
        let mode = capture.mode.as_str();
        if self.profile.by_value.contains(mode) {
            if slot != capture.ty {
                return None;
            }
            return self.classify(slot, DEPTH, classified).slot();
        }
        let borrow = *self.profile.borrows.get(mode)?;
        let reference = self.tables.ty(slot).ok()?;
        let matches = reference.kind == TypeKind::Reference
            && reference.mode.as_deref() == Some(borrow.mode())
            && reference.target.as_deref() == Some(capture.ty.as_str());
        let storage = match borrow {
            Borrow::Shared => Storage::Shared,
            Borrow::Exclusive => Storage::Exclusive,
        };
        matches.then_some(Slot {
            storage,
            structural: false,
        })
    }

    fn classify(&self, id: &str, remaining: u8, memo: &mut Classifications<'a>) -> Transfer {
        let Ok(ty) = self.tables.ty(id) else {
            return Transfer::default();
        };
        let key = (ty.id.as_str(), remaining);
        if let Some(&result) = memo.get(&key) {
            return result;
        }
        let mut result = self.direct(ty);
        if let Some(parts) = self.parts(ty, remaining) {
            let fields = parts
                .into_iter()
                .map(|part| self.classify(part, remaining - 1, memo));
            result.include(fields);
        }
        memo.insert(key, result);
        result
    }

    fn direct(&self, ty: &Type) -> Transfer {
        let copied = &self.profile.copied;
        let moved = &self.profile.moved;
        let shared = ty.kind == TypeKind::Reference
            && ty
                .mode
                .as_ref()
                .is_some_and(|m| copied.references.contains(m));
        let owning = ty.kind == TypeKind::Pointer
            && ty.mode.as_ref().is_some_and(|m| moved.pointers.contains(m));
        let structural = copied.kinds.contains(&ty.kind) || shared;
        Transfer {
            copied: structural || ty.modifiers.iter().any(|m| copied.modifiers.contains(m)),
            moved: owning || ty.modifiers.iter().any(|m| moved.modifiers.contains(m)),
            structural,
        }
    }

    /// The items of a tuple or the element of a fixed-length sequence, where the contract says
    /// they decide.
    fn parts(&self, ty: &'a Type, remaining: u8) -> Option<Vec<&'a str>> {
        if !self.profile.aggregates || remaining == 0 {
            return None;
        }
        match ty.kind {
            TypeKind::Tuple => Some(ty.items.iter().flatten().map(String::as_str).collect()),
            TypeKind::Sequence if ty.fixed == Some(true) => Some(vec![ty.element.as_deref()?]),
            _ => None,
        }
    }

    /// The capture's path, each step checked from the root's declared type to the capture's.
    fn capture_path(&self, capture: &'a Capture) -> Option<Vec<Typed<'a>>> {
        let mut base = *self.declared.get(capture.symbol.as_str())?;
        let mut path = Vec::with_capacity(capture.path.len());
        for step in &capture.path {
            let typed = self.captured(base, step)?;
            path.push(typed);
            base = typed.ty;
        }
        (base == capture.ty).then_some(path)
    }

    fn captured(&self, base: &str, step: &'a CaptureStep) -> Option<Typed<'a>> {
        match step.kind.as_str() {
            "field" => self.field(base, step.member_index?, &step.ty),
            "deref" => self.deref(base, &step.ty),
            "index" => self.index(base, &step.ty),
            _ => None,
        }
    }

    fn field(&self, base: &str, index: u32, reached: &'a str) -> Option<Typed<'a>> {
        let ty = self.tables.ty(base).ok()?;
        let at = usize::try_from(index).ok()?;
        let item = match ty.kind {
            TypeKind::Tuple => ty.items.as_ref()?.get(at)?.as_str(),
            TypeKind::Record if ty.variants.is_none() => ty.fields.as_ref()?.get(at)?.ty.as_str(),
            _ => return None,
        };
        (item == reached).then_some(Typed {
            step: Step::Field(index),
            ty: reached,
        })
    }

    fn deref(&self, base: &str, reached: &'a str) -> Option<Typed<'a>> {
        let ty = self.tables.ty(base).ok()?;
        let owning = ty
            .mode
            .as_ref()
            .is_some_and(|m| self.profile.moved.pointers.contains(m));
        let step = match ty.kind {
            TypeKind::Reference => Step::Referent,
            TypeKind::Pointer if owning => Step::Owned,
            _ => return None,
        };
        (ty.target.as_deref() == Some(reached)).then_some(Typed { step, ty: reached })
    }

    fn index(&self, base: &str, reached: &'a str) -> Option<Typed<'a>> {
        let ty = self.tables.ty(base).ok()?;
        let element = ty
            .element
            .as_deref()
            .filter(|_| ty.kind == TypeKind::Sequence)?;
        (element == reached).then_some(Typed {
            step: Step::Index,
            ty: reached,
        })
    }

    /// Each read of the root in the body, with the capture it starts with; `None` when an
    /// access of the root there is on no checked chain, or a nested closure captures it.
    fn uses(
        &self,
        symbol: &str,
        body: &Body<'a>,
        (captures, paths): (&[Capture], &[Vec<Typed<'a>>]),
    ) -> Option<Vec<(usize, Chain<'a>)>> {
        if body.nested.iter().any(|n| captures_root(n, symbol)) {
            return None;
        }
        let accesses: Vec<&str> = body
            .accesses(self.function, symbol)
            .map(|(n, _)| n)
            .collect();
        let mut covered = HashSet::new();
        let mut found = Vec::new();
        for &node in &accesses {
            let name = *self.nodes.get(node)?;
            if name.kind != NodeKind::Identifier {
                continue;
            }
            let chain = self.chain(name, symbol)?;
            let starts =
                |i: &usize| captures[*i].symbol == symbol && prefix(&paths[*i], &chain.path);
            let mut matching = (0..captures.len()).filter(starts);
            let (Some(capture), None) = (matching.next(), matching.next()) else {
                return None;
            };
            covered.extend(chain.nodes.iter().copied());
            found.push((capture, chain));
        }
        accesses
            .iter()
            .all(|n| covered.contains(n))
            .then_some(found)
    }

    /// A plain name of the root and the checked projections over it.
    fn chain(&self, name: &'a Node, symbol: &str) -> Option<Chain<'a>> {
        let declared = *self.declared.get(symbol)?;
        let plain = name.ty.as_deref() == Some(declared)
            && self.referring.get(name.id.as_str()).is_some_and(|refs| {
                !refs.is_empty() && refs.iter().all(|r| resolves_to(r, symbol))
            });
        if !plain {
            return None;
        }
        let mut chain = Chain {
            nodes: vec![name.id.as_str()],
            path: Vec::new(),
            top: name,
        };
        let mut base = self.adjusted(name, &mut chain.path)?;
        while let Some(&parent) = self.above.get(chain.top.id.as_str()) {
            let Some(typed) = self.projection(parent, (chain.top, base)) else {
                break;
            };
            let typed = typed?;
            chain.climb(parent, typed);
            base = self.adjusted(parent, &mut chain.path)?;
        }
        Some(chain)
    }

    /// What a node projects from its operand: `None` where it is no projection, and an inner
    /// `None` where it is one that doesn't check.
    fn projection(
        &self,
        node: &'a Node,
        (operand, base): (&Node, &str),
    ) -> Option<Option<Typed<'a>>> {
        if !projects_from(node, &operand.id) {
            return None;
        }
        // An overloaded index or dereference runs code of its own on the place.
        if self.referring.contains_key(node.id.as_str()) {
            return Some(None);
        }
        let reached = node.ty.as_deref();
        Some(match node.kind {
            NodeKind::FieldAccess => node
                .member_index
                .zip(reached)
                .and_then(|(index, reached)| self.field(base, index, reached)),
            NodeKind::IndexAccess => reached.and_then(|reached| self.index(base, reached)),
            _ => reached.and_then(|reached| self.deref(base, reached)),
        })
    }

    /// Follow built-in dereferences from the name or projection type checked in the chain.
    fn adjusted(&self, node: &'a Node, path: &mut Vec<Typed<'a>>) -> Option<&'a str> {
        let mut reached = node.ty.as_deref()?;
        for adjustment in node.adjustments.iter().flatten() {
            if adjustment.kind != "auto_deref" || adjustment.mode.is_some() {
                return None;
            }
            let target = self.tables.ty(adjustment.target.as_deref()?).ok()?;
            let typed = self.deref(reached, &target.id)?;
            path.push(typed);
            reached = typed.ty;
        }
        Some(reached)
    }

    /// Each capture of the root, with its slot's stored definitions and its reads.
    fn sources(
        &self,
        read: Reads<'_>,
        (captures, paths, storage): (&[Capture], &[Vec<Typed<'a>>], &[Slot]),
        outer: &Outer<'_>,
    ) -> Vec<CaptureSource> {
        let indices = (0..captures.len()).filter(|&i| captures[i].symbol == read.symbol);
        let source = |slot: usize| {
            let Slot {
                storage,
                structural,
            } = storage[slot];
            // A value read through a reference is the referent's, which the root doesn't define.
            let own =
                storage.stores_value() && paths[slot].iter().all(|t| t.step != Step::Referent);
            let stored = match own {
                true => outer.stored(read.symbol),
                false => Vec::new(),
            };
            let depth = paths[slot].len();
            let held = (read.unchanged && own && structural).then_some(stored.as_slice());
            let uses = read.uses.iter().filter(|(capture, _)| *capture == slot);
            CaptureSource {
                symbol: read.symbol.to_owned(),
                slot,
                storage,
                whole: depth == 0,
                uses: uses
                    .map(|(_, chain)| self.slot_use(chain, depth, held))
                    .collect(),
                stored,
            }
        };
        indices.map(source).collect()
    }

    /// A read, with the stored definitions it sees where it reads a copied part of the slot.
    fn slot_use(&self, chain: &Chain<'a>, depth: usize, held: Option<&[String]>) -> SlotUse {
        let relative = &chain.path[depth..];
        let direct = relative
            .iter()
            .all(|typed| matches!(typed.step, Step::Field(_) | Step::Index));
        let sources = held.filter(|_| direct).map(<[String]>::to_vec);
        let sources = sources.unwrap_or_default();
        SlotUse {
            node: chain.top.id.clone(),
            projections: relative.iter().map(|typed| typed.step).collect(),
            sources,
        }
    }

    /// Whether a borrow taken of a read is a plain shared reference, which changes nothing of a
    /// copied place.
    fn shared_borrow(&self, node: &Node) -> bool {
        let ty = node.ty.as_deref().and_then(|ty| self.tables.ty(ty).ok());
        ty.is_some_and(|ty| {
            ty.kind == TypeKind::Reference && ty.mode.as_deref() == Some(Borrow::Shared.mode())
        })
    }
}

/// The reads of one root in one closure's body.
struct Reads<'a> {
    symbol: &'a str,
    /// Nothing in the body writes, borrows to change or lazily reaches the root.
    unchanged: bool,
    uses: &'a [(usize, Chain<'a>)],
}

/// A closure's own body: the nodes under it, down to the closures nested in it.
struct Body<'a> {
    closure: &'a Node,
    nodes: HashSet<&'a str>,
    nested: Vec<&'a Node>,
}

impl<'a> Body<'a> {
    fn of(env: &Environment<'a>, closure: &'a Node) -> Self {
        let mut body = Self {
            closure,
            nodes: HashSet::new(),
            nested: Vec::new(),
        };
        let mut pending: Vec<&str> = closure.children.iter().map(String::as_str).collect();
        while let Some(id) = pending.pop() {
            let Some(&node) = env.nodes.get(id) else {
                continue;
            };
            if !body.nodes.insert(node.id.as_str()) {
                continue;
            }
            match node.kind {
                NodeKind::Closure => body.nested.push(node),
                _ => pending.extend(node.children.iter().map(String::as_str)),
            }
        }
        body
    }

    fn accesses<'s>(
        &'s self,
        function: &'s Function,
        symbol: &'s str,
    ) -> impl Iterator<Item = (&'s str, AccessMode)> + 's {
        let accesses = function.accesses.iter();
        accesses
            .filter(move |a| a.symbol == symbol && self.nodes.contains(a.node.as_str()))
            .map(|a| (a.node.as_str(), a.mode))
    }

    /// Whether the body only reads the root: no write, no recorded place, no borrow other than
    /// a shared reference over a name of it, and nothing its own flow says can change it.
    fn unchanged(&self, env: &Environment<'_>, symbol: &str) -> bool {
        let function = env.function;
        let only_reads = self
            .accesses(function, symbol)
            .all(|(_, mode)| mode == AccessMode::Read);
        let placed = function.places.iter().any(|place| {
            place.root.symbol.as_deref() == Some(symbol) && self.nodes.contains(place.node.as_str())
        });
        let borrows = self.accesses(function, symbol).all(|(node, _)| {
            let top = outermost(env, node);
            let borrow = env.above.get(top).filter(|b| b.kind == NodeKind::Reference);
            borrow.is_none_or(|borrow| env.shared_borrow(borrow))
        });
        only_reads && !placed && borrows && self.quiet(function, symbol)
    }

    /// Whether the closure's own flow leaves the root to its names.
    fn quiet(&self, function: &'a Function, symbol: &str) -> bool {
        let own = function
            .cfg
            .closures
            .iter()
            .find(|c| c.node == self.closure.id);
        let Some(flow) = own.and_then(Flow::of_closure) else {
            return false;
        };
        !changed_elsewhere(function, &flow).contains(symbol)
            && !written_late(function, &flow).contains(symbol)
    }
}

/// The outermost field, index or dereference over a node.
fn outermost<'a>(env: &Environment<'a>, node: &'a str) -> &'a str {
    let mut at = node;
    while let Some(parent) = env.above.get(at).filter(|parent| projects_from(parent, at)) {
        at = parent.id.as_str();
    }
    at
}

/// Whether a node is a field access, an index or a dereference of the operand.
fn projects_from(node: &Node, operand: &str) -> bool {
    let kind = match node.kind {
        NodeKind::FieldAccess => node.children.len() == 1,
        NodeKind::IndexAccess => node.children.len() == 2,
        NodeKind::Operator => node.operator.as_deref() == Some("deref") && node.children.len() == 1,
        _ => false,
    };
    kind && node.children.first().is_some_and(|first| first == operand)
}

fn captures_root(closure: &Node, symbol: &str) -> bool {
    let captures = closure.captures.iter().flatten();
    captures.into_iter().any(|capture| capture.symbol == symbol)
}

fn prefix(capture: &[Typed<'_>], read: &[Typed<'_>]) -> bool {
    capture.len() <= read.len() && capture.iter().zip(read).all(|(c, r)| c == r)
}
