//! The code of a lazy node, such as a generator expression's, runs where what the node makes is
//! consumed, not where it's written. A frontend lowers that code where it's written, so there a
//! read in it is reached by what was assigned before the node was made. A read of a binding the
//! code shares with the rest of its function sees instead what reaches each place the code runs:
//! where a call drains or advances what the node makes and keeps nothing of it, or a loop takes
//! its items, when the flow shows every use of it, and otherwise anywhere the flow goes once it's
//! made. A binding only the code's own loops write, each taking an item into it, is the code's
//! own however else the function reads it, as a read of the whole frame does.

use super::super::model::{Access, AccessMode, Function, Node, NodeKind, RefStatus, Spread};
use super::super::tree::{Argument, Body, Tables, parents, passes_alone, spread_of};
use super::{Bits, Definition, Flow, Reaching, Vertex};
use crate::runtime_bounds::contracts::{Contracts, Extension};
use std::collections::{BTreeSet, HashMap, HashSet};

/// A lazy node as the frontend lowered it.
struct Lazy<'f> {
    node: &'f Node,
    role: &'static Extension,
    /// Where it's made.
    made: Vertex,
    /// The nodes of its code.
    code: HashSet<&'f str>,
    /// The bindings only its own loops write.
    own: HashSet<&'f str>,
}

/// The lazy nodes of a flow, each before any lazy node its code holds.
fn lazy_nodes<'f>(function: &'f Function, flow: &Flow<'f>) -> Vec<Lazy<'f>> {
    let found: Vec<(&'f Node, &'static Extension, Vertex)> = function
        .nodes
        .iter()
        .filter_map(|node| {
            let role = Contracts::embedded().extension(node.extension.as_deref()?)?;
            let modifier = role.lazy.as_ref()?;
            let made = flow
                .vertex(&node.id)
                .filter(|_| node.modifiers.contains(modifier))?;
            Some((node, role, made))
        })
        .collect();
    if found.is_empty() {
        return Vec::new();
    }
    let nodes: HashMap<&'f str, &'f Node> = function
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let mut lazies: Vec<Lazy<'f>> = found
        .into_iter()
        .map(|(node, role, made)| Lazy {
            node,
            role,
            made,
            code: code(node, &nodes),
            own: HashSet::new(),
        })
        .collect();
    lazies.sort_by_key(|lazy| std::cmp::Reverse(lazy.code.len()));
    let owners = loop_locals(function, &loop_binders(&lazies, (&nodes, flow)));
    let lazies = lazies.into_iter().enumerate();
    lazies
        .map(|(index, lazy)| {
            let owned = owners.iter().filter(|&(_, &owner)| owner == index);
            let own = owned.map(|(&symbol, _)| symbol).collect();
            Lazy { own, ..lazy }
        })
        .collect()
}

/// What of a lazy node runs where what it makes is consumed: all it holds but what each loop it
/// holds directly iterates, which is evaluated where it's made.
fn code<'f>(lazy: &Node, nodes: &HashMap<&'f str, &'f Node>) -> HashSet<&'f str> {
    let child = |id: &String| nodes.get(id.as_str()).copied();
    let loops = lazy.children.iter().filter_map(child);
    let iterated: HashSet<&str> = loops
        .filter(|node| node.kind == NodeKind::For)
        .filter_map(|node| node.children.get(1))
        .map(String::as_str)
        .collect();
    let mut found = HashSet::new();
    let mut pending: Vec<&'f Node> = lazy.children.iter().filter_map(child).collect();
    while let Some(node) = pending.pop() {
        if !iterated.contains(node.id.as_str()) && found.insert(node.id.as_str()) {
            pending.extend(node.children.iter().filter_map(child));
        }
    }
    found
}

/// Each node a loop the flow runs takes an item into, by its ID, with the place in `lazies` of
/// the innermost lazy node whose code holds the loop, whose own loop it is: the loop's pattern,
/// and each part of it a tuple or sequence pattern destructures.
fn loop_binders<'f>(
    lazies: &[Lazy<'f>],
    (nodes, flow): (&HashMap<&'f str, &'f Node>, &Flow<'f>),
) -> HashMap<&'f str, usize> {
    // A lazy node comes before those its code holds, so the innermost takes each node last.
    let innermost: HashMap<&str, usize> = lazies
        .iter()
        .enumerate()
        .flat_map(|(index, lazy)| lazy.code.iter().map(move |&id| (id, index)))
        .collect();
    let child = |id: &String| nodes.get(id.as_str()).copied();
    let loops = nodes.values().filter(|node| node.kind == NodeKind::For);
    let mut pending: Vec<(&'f Node, usize)> = loops
        .filter(|node| flow.vertex(&node.id).is_some())
        .filter_map(|node| {
            let pattern = child(node.children.first()?)?;
            Some((pattern, *innermost.get(node.id.as_str())?))
        })
        .collect();
    let mut found = HashMap::new();
    while let Some((node, owner)) = pending.pop() {
        found.insert(node.id.as_str(), owner);
        if matches!(
            node.kind,
            NodeKind::PatternTuple | NodeKind::PatternSequence
        ) {
            let parts = node.children.iter().filter_map(child);
            pending.extend(parts.map(|part| (part, owner)));
        }
    }
    found
}

/// The bindings only one lazy node's own loops write, each with that node's place as `binders`
/// gives it: every write of one is a loop taking an item into it, and none is an assignment or
/// anything else. Such a write runs only as that node's code does, and the flow places it where
/// the code is written, before anywhere the code runs. So a read in the code, outside any lazy
/// node it holds, sees what the flow shows there, and a read outside the code, such as one of the
/// whole frame, sees no write of it that the flow doesn't show it once the node is made.
fn loop_locals<'f>(
    function: &'f Function,
    binders: &HashMap<&'f str, usize>,
) -> HashMap<&'f str, usize> {
    let mut owners: HashMap<&'f str, Option<usize>> = HashMap::new();
    let writes = function
        .accesses
        .iter()
        .filter(|access| access.mode != AccessMode::Read);
    for access in writes {
        let taken = access.mode == AccessMode::Write;
        let owner = binders.get(access.node.as_str()).copied().filter(|_| taken);
        let held = owners.entry(access.symbol.as_str()).or_insert(owner);
        *held = held.filter(|&it| Some(it) == owner);
    }
    let owned = owners.into_iter();
    owned
        .filter_map(|(symbol, owner)| Some((symbol, owner?)))
        .collect()
}

/// The bindings the rest of a function reads or writes outside lazy code, and of those, the ones
/// the code writes.
/// One only its own loops write is its own, however else the function reads it.
fn outer_bindings<'f>(
    function: &'f Function,
    lazy: &Lazy<'_>,
) -> (HashSet<&'f str>, HashSet<&'f str>) {
    let inside = |access: &Access| lazy.code.contains(access.node.as_str());
    let accesses = function.accesses.iter();
    let accesses = accesses.filter(|access| !lazy.own.contains(access.symbol.as_str()));
    let outside: HashSet<&str> = accesses
        .clone()
        .filter(|&access| !inside(access))
        .map(|access| access.symbol.as_str())
        .collect();
    let shared =
        accesses.filter(|&access| inside(access) && outside.contains(access.symbol.as_str()));
    let written = shared.filter(|access| access.mode != AccessMode::Read);
    let symbols = |access: &'f Access| access.symbol.as_str();
    let written = written.map(symbols).collect();
    (outside, written)
}

/// Bindings lazy code writes that the rest of its function reads or writes too. The flow places
/// those writes where the code is written, not where it runs, so no edge shows what they reach.
pub fn written_late<'f>(function: &'f Function, flow: &Flow<'f>) -> BTreeSet<&'f str> {
    let lazies = lazy_nodes(function, flow);
    let written = lazies
        .iter()
        .flat_map(|lazy| outer_bindings(function, lazy).1);
    written.collect()
}

/// What each read in lazy code sees where that code runs, by the read's place among `inline`'s
/// reads. A read the flow places where it runs is left out.
pub(super) fn late_reads<'f>(
    inline: &Reaching<'f>,
    (function, flow): (&'f Function, &Flow<'f>),
    tables: &Tables<'_>,
) -> HashMap<usize, Bits> {
    let lazies = lazy_nodes(function, flow);
    if lazies.is_empty() {
        return HashMap::new();
    }
    let uses = Body::new(function).ok().map(|body| Uses {
        body,
        parents: parents(function),
        flow,
        tables,
    });
    let late = Late::new(&lazies, (function, flow), (uses.as_ref(), inline));
    let reads = inline.reads.iter().enumerate();
    reads
        .filter(|(_, read)| late.holding(read.vertex, read.symbol).is_some())
        .map(|(index, read)| (index, late.seen((read.vertex, read.symbol), inline)))
        .collect()
}

/// What a function's tree and its unit's definitions say of where the value of a lazy node goes.
struct Uses<'a, 'f> {
    body: Body<'f>,
    parents: HashMap<&'f str, &'f Node>,
    flow: &'a Flow<'f>,
    tables: &'a Tables<'a>,
}

impl<'f> Uses<'_, 'f> {
    /// Each place a lazy node's code runs, when the flow shows every use of what it makes.
    fn runs(
        &self,
        lazy: &Lazy<'f>,
        inline: (&Reaching<'f>, &HashSet<&'f str>),
    ) -> Option<Vec<Vertex>> {
        match self.consumed(lazy.node, lazy.role) {
            Some(at) => Some(vec![at]),
            None => self.bound(lazy, inline),
        }
    }

    /// Where the code of a lazy node runs when its value is used at `value`: the call it's
    /// handed to first that drains or advances it and keeps nothing of it, where a call's
    /// arguments unpack it, or the head of a loop over it. `None` for any other use, which could
    /// keep it to run later.
    fn consumed(&self, value: &Node, role: &Extension) -> Option<Vertex> {
        let parent = *self.parents.get(value.id.as_str())?;
        match parent.kind {
            NodeKind::For if parent.children.get(1) == Some(&value.id) => {
                self.flow.vertex(&parent.id)
            }
            NodeKind::Call => self.handed(parent, value, role),
            NodeKind::Extension => self.unpacked(parent, value),
            _ => None,
        }
    }

    /// The call's place, when it's handed `value` first, by position, and what it calls drains
    /// or advances what it's handed first before it returns, and keeps nothing of it. What
    /// compares the values it's handed by position, as `max` does, drains it only when it's
    /// handed no other: otherwise it can return it without running it.
    fn handed(&self, call: &'f Node, value: &Node, role: &Extension) -> Option<Vertex> {
        let Passed {
            argument,
            spread,
            alone,
        } = self.argument(call, value)?;
        let first =
            argument.position == Some(0) && argument.parameter.is_none() && spread.is_none();
        let operation = self.operation(call)?;
        let names = |operations: &[String]| operations.iter().any(|it| it == operation);
        let runs = names(&role.consumed_by) || names(&role.advanced_by);
        let compared = names(&role.compared_by) && !alone;
        let handed = first && runs && !compared;
        handed.then(|| self.flow.vertex(&call.id)).flatten()
    }

    /// Where the call `spread` is an argument of unpacks `value`, what it spreads: where it's
    /// written, when another argument passes values by position too, and otherwise at the call,
    /// once its other arguments are evaluated. CPython builds a call's positional arguments as
    /// it evaluates them, but takes a spread it's handed alone as it is, and unpacks it only
    /// once the keywords are evaluated too.
    fn unpacked(&self, spread: &'f Node, value: &Node) -> Option<Vertex> {
        let call = *self.parents.get(spread.id.as_str())?;
        let passed = self.argument(call, spread)?;
        let at = if passed.alone { &call.id } else { &value.id };
        let sequence = passed.spread == Some(Spread::Sequence);
        sequence.then(|| self.flow.vertex(at)).flatten()
    }

    /// What a call runs, as the library names it, when the call resolves to a definition.
    fn operation(&self, call: &Node) -> Option<&str> {
        let reference = self.body.reference(&call.id)?;
        let resolved = reference.status == RefStatus::Resolved;
        let target = reference.target.as_ref()?.id.as_deref();
        let definition = self.tables.named_definition(target)?;
        definition.operation.as_deref().filter(|_| resolved)
    }

    /// How `value` is written among a call's arguments: how it unpacks there, and whether it's
    /// alone in passing values by position. A receiver doesn't, nor does a keyword, which holds
    /// what it passes, or an argument that unpacks a mapping.
    fn argument(&self, call: &'f Node, value: &Node) -> Option<Passed<'f>> {
        if call.kind != NodeKind::Call {
            return None;
        }
        let arguments = self.body.arguments(call).ok()?;
        let at = arguments
            .iter()
            .position(|argument| argument.node.id == value.id)?;
        let reference = self.body.reference(&call.id)?;
        Some(Passed {
            argument: arguments[at],
            spread: spread_of(reference, at),
            alone: passes_alone(reference, &arguments, at),
        })
    }

    /// Where the code of a lazy node runs when a local is assigned its value: each place a read
    /// of the local that assignment reaches consumes it. `None` when one could keep it instead,
    /// or the local can be read where the flow doesn't say when: off it, through a capture, or
    /// in lazy code.
    fn bound(
        &self,
        lazy: &Lazy<'f>,
        (inline, coded): (&Reaching<'f>, &HashSet<&'f str>),
    ) -> Option<Vec<Vertex>> {
        let target = self.target(lazy.node)?;
        let function = self.body.function;
        let writes = |it: &&Access| it.node == target.id && it.mode == AccessMode::Write;
        let symbol = function.accesses.iter().find(writes)?.symbol.as_str();
        let at = self.flow.vertex(&target.id)?;
        let written = |it: &Definition<'_>| it.vertex == at && it.symbol == symbol;
        let definition = inline.definitions.iter().position(written)?;
        let captures = function
            .nodes
            .iter()
            .flat_map(|it| it.captures.iter().flatten());
        let captured = captures
            .map(|capture| capture.symbol.as_str())
            .any(|it| it == symbol);
        if captured || self.body.symbol(symbol).ok()?.kind != "local" {
            return None;
        }
        let mut runs = Vec::new();
        for access in function.accesses.iter().filter(|it| it.symbol == symbol) {
            if coded.contains(access.node.as_str()) {
                return None;
            }
            if access.mode == AccessMode::Write {
                continue;
            }
            let vertex = self.flow.vertex(&access.node)?;
            if inline.reaches(definition, vertex) {
                runs.push(self.consumed(self.body.node(&access.node).ok()?, lazy.role)?);
            }
        }
        Some(runs)
    }

    /// The binding a lazy node's value is assigned to, when that's all that's done with it: the
    /// pattern a declaration binds it to, or the name an assignment statement writes it to.
    fn target(&self, lazy: &Node) -> Option<&'f Node> {
        let parent = *self.parents.get(lazy.id.as_str())?;
        let target = self.body.node(parent.children.first()?).ok()?;
        let statement = self
            .parents
            .get(parent.id.as_str())
            .is_some_and(|it| matches!(it.kind, NodeKind::Block | NodeKind::ExpressionStatement));
        let assigned = match parent.kind {
            NodeKind::LocalDeclaration => {
                target.kind == NodeKind::PatternBinding && target.children.is_empty()
            }
            NodeKind::Assignment => target.kind == NodeKind::Identifier && statement,
            _ => false,
        };
        let last = parent.children.last() == Some(&lazy.id);
        (assigned && last).then_some(target)
    }
}

/// How a call is handed one of its arguments.
struct Passed<'f> {
    argument: Argument<'f>,
    /// How it unpacks into the call's parameters.
    spread: Option<Spread>,
    /// Whether no other argument passes values by position.
    alone: bool,
}

/// Where a lazy node's code runs.
enum Runs {
    /// At each of these vertices, where what the node makes is consumed.
    At(Vec<Vertex>),
    /// Anywhere the flow goes once it's made, where any of these definitions can be current.
    Anywhere(Bits),
}

/// A lazy node's code, as a read in it sees what's outside it.
struct Timed<'f> {
    made: Vertex,
    runs: Runs,
    /// The bindings the rest of its function reads or writes.
    outer: HashSet<&'f str>,
    /// Those of them it writes.
    written: HashSet<&'f str>,
}

/// The lazy nodes of a flow, and which one's code holds each vertex innermost.
struct Late<'f> {
    timed: Vec<Timed<'f>>,
    /// By vertex.
    within: Vec<Option<usize>>,
}

impl<'f> Late<'f> {
    fn new(
        lazies: &[Lazy<'f>],
        (function, flow): (&'f Function, &Flow<'f>),
        (uses, inline): (Option<&Uses<'_, 'f>>, &Reaching<'f>),
    ) -> Self {
        let mut within = vec![None; flow.ids.len()];
        for (index, lazy) in lazies.iter().enumerate() {
            for vertex in lazy.code.iter().filter_map(|id| flow.vertex(id)) {
                within[vertex] = Some(index);
            }
        }
        let coded = lazies.iter().flat_map(|lazy| lazy.code.iter().copied());
        let coded: HashSet<&'f str> = coded.collect();
        let timed = lazies.iter().map(|lazy| {
            let (outer, written) = outer_bindings(function, lazy);
            let runs = match uses.and_then(|uses| uses.runs(lazy, (inline, &coded))) {
                Some(places) => Runs::At(places),
                None => Runs::Anywhere(reachable(flow, lazy.made, inline)),
            };
            Timed {
                made: lazy.made,
                runs,
                outer,
                written,
            }
        });
        Self {
            timed: timed.collect(),
            within,
        }
    }

    /// The lazy node whose code holds the vertex innermost, when the rest of its function reads
    /// or writes the binding, so that the binding holds there what it holds where the code runs,
    /// whether or not the code reads it itself. A binding only the code reads and writes, such as
    /// its loop's, holds there what the code makes it.
    fn holding(&self, vertex: Vertex, symbol: &str) -> Option<usize> {
        let index = self.within[vertex]?;
        self.timed[index].outer.contains(symbol).then_some(index)
    }

    /// What a read in lazy code sees: what reaches each place the code runs, or, where that place
    /// is in lazy code too, each place that code runs, as where another generator's loop takes
    /// the items, though that code reads nothing the read does. Of a binding the code writes,
    /// what reaches the read where it's written too, since the code's own writes reach it there.
    fn seen(&self, (vertex, symbol): (Vertex, &str), inline: &Reaching<'_>) -> Bits {
        let mut seen = Bits::empty(inline.definitions.len());
        let mut pending = vec![vertex];
        let mut opened = HashSet::new();
        while let Some(at) = pending.pop() {
            let Some(index) = self.holding(at, symbol) else {
                seen.union(&inline.before[at]);
                continue;
            };
            if !opened.insert(index) {
                continue;
            }
            let timed = &self.timed[index];
            if timed.written.contains(symbol) {
                seen.union(&inline.before[at]);
            }
            match &timed.runs {
                Runs::At(places) => pending.extend(places),
                Runs::Anywhere(after) => {
                    seen.union(after);
                    pending.push(timed.made);
                }
            }
        }
        seen
    }
}

/// What can be current anywhere the flow goes from `from`: what reaches each vertex it can go
/// to, and each definition at one.
fn reachable(flow: &Flow<'_>, from: Vertex, inline: &Reaching<'_>) -> Bits {
    let mut reached = vec![false; flow.ids.len()];
    let mut pending = vec![from];
    let mut found = Bits::empty(inline.definitions.len());
    while let Some(at) = pending.pop() {
        if !std::mem::replace(&mut reached[at], true) {
            found.union(&inline.before[at]);
            pending.extend(&flow.forward.successors[at]);
        }
    }
    let definitions = inline.definitions.iter().enumerate();
    for (index, _) in definitions.filter(|(_, it)| reached[it.vertex]) {
        found.insert(index);
    }
    found
}
