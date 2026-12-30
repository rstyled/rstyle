//! What a function's control flow establishes, for any frontend that emits it: dominators,
//! post-dominators, reaching definitions, control dependence and the dependence graph they
//! give. Frontends emit the flow and the accesses; all of this is derived, never emitted.

mod late;
mod local_initialization;
mod resources;
mod results;
pub use late::written_late;
pub(crate) use resources::attach as attach_resource_writes;
pub use results::ResultEdge;
mod package_init;
pub(crate) use package_init::attach as attach_package_readiness;
mod call_returns;
pub(crate) use call_returns::attach as attach_call_returns;
mod output;
pub(crate) use output::attach as attach_output;
mod aggregate_equality;
pub(crate) use aggregate_equality::attach as attach_aggregate_equality;
mod generic_equality;
pub(crate) use generic_equality::attach as attach_generic_equality;
mod channel_buffers;
mod channels;
pub(crate) use channels::attach as attach_channels;
mod evaluation_order;
pub(crate) use evaluation_order::attach as attach_evaluation_order;
mod parameter_entries;
pub use parameter_entries::ParameterEntry;
mod projections;
pub use projections::Profile as ProjectionProfile;
mod capture_sources;
pub use capture_sources::{CaptureSource, SlotUse, Step as SlotStep, Storage as SlotStorage};
mod call_frames;
pub(crate) use call_frames::attach as attach_call_frames;
mod iterator_calls;
pub(crate) use iterator_calls::attach as attach_iterator_calls;
mod panics;
pub(crate) use panics::attach as attach_panic_paths;
mod selects;
pub(crate) use selects::attach as attach_select_cases;
mod iteration_storage;
mod map_updates;
mod range_items;
mod repeat_demand;
mod type_switch;
pub(crate) use range_items::attach as attach_range_items;
pub(crate) use repeat_demand::attach as attach_repeat_demands;
pub(crate) use type_switch::attach as attach_type_switches;

use super::model::{
    AccessMode, CfgEdge, ClosureFlow, Coverage, Declarations, Exit, Function, NodeKind, Origin,
    PlaceMode, Status,
};
use super::tree::Tables;
use crate::wording::{Message, Wording};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A vertex's position in its flow.
pub type Vertex = usize;

/// Vertices times transfers past which termination dependence is not computed: its cost, in
/// the worst case. Far above any function a person wrote.
const TERMINATION_BUDGET: usize = 50_000_000;

/// The kind of the transfer an exception makes.
const RAISES: &str = "exception";

/// One flow of a function, restricted to what its entry reaches: the function's own, or that of
/// a closure written in it, which runs when the closure is called.
pub struct Flow<'f> {
    /// The closure whose body this is, by its node.
    closure: Option<&'f str>,
    ids: Vec<&'f str>,
    indices: HashMap<&'f str, Vertex>,
    /// Each vertex's outgoing transfers: target, kind and loop role.
    edges: Vec<Vec<(Vertex, &'f str, Option<&'f str>)>>,
    forward: Graph,
    entry: Vertex,
    exits: Vec<Vertex>,
}

/// Adjacency, with what a traversal from a root needs.
struct Graph {
    successors: Vec<Vec<Vertex>>,
    predecessors: Vec<Vec<Vertex>>,
}

impl Graph {
    fn new(successors: Vec<Vec<Vertex>>) -> Self {
        let mut predecessors = vec![Vec::new(); successors.len()];
        for (source, targets) in successors.iter().enumerate() {
            for &target in targets {
                predecessors[target].push(source);
            }
        }
        Self {
            successors,
            predecessors,
        }
    }

    // rstyle-allow(mutated_targets): an iterative depth-first walk keeps its stack, marks and output
    /// Reverse postorder from the root: each vertex before its successors, loops aside.
    fn order(&self, root: Vertex) -> Vec<Vertex> {
        let mut seen = vec![false; self.successors.len()];
        let mut finished = Vec::with_capacity(self.successors.len());
        let mut stack = vec![(root, 0)];

        seen[root] = true;
        while let Some((vertex, next)) = stack.last_mut() {
            match self.successors[*vertex].get(*next) {
                Some(&target) => {
                    *next += 1;
                    if !std::mem::replace(&mut seen[target], true) {
                        stack.push((target, 0));
                    }
                }
                None => {
                    finished.push(*vertex);
                    stack.pop();
                }
            }
        }
        finished.reverse();

        finished
    }

    /// Immediate dominators from the root (Cooper, Harvey and Kennedy): each vertex's nearest
    /// strict dominator, and the root its own.
    fn immediate(&self, root: Vertex) -> Vec<Option<Vertex>> {
        let order = self.order(root);
        let mut position = vec![usize::MAX; self.successors.len()];
        for (at, &vertex) in order.iter().enumerate() {
            position[vertex] = at;
        }

        let mut parent = vec![None; self.successors.len()];
        parent[root] = Some(root);
        let mut changed = true;

        while changed {
            changed = false;
            for &vertex in &order[1..] {
                let joined = self.predecessors[vertex]
                    .iter()
                    .copied()
                    .filter(|&predecessor| parent[predecessor].is_some())
                    .reduce(|left, right| meet(&parent, &position, left, right));
                changed |= parent[vertex] != joined;
                parent[vertex] = joined;
            }
        }
        parent
    }
}

fn meet(
    parent: &[Option<Vertex>],
    position: &[usize],
    mut left: Vertex,
    mut right: Vertex,
) -> Vertex {
    while left != right {
        while position[left] > position[right] {
            left = parent[left].unwrap_or(left);
        }
        while position[right] > position[left] {
            right = parent[right].unwrap_or(right);
        }
    }
    left
}

/// Immediate (post-)dominators of a flow's vertices.
pub struct Tree {
    parent: Vec<Option<Vertex>>,
    root: Vertex,
}

impl Tree {
    /// The vertex's nearest strict (post-)dominator. A vertex whose only one is the virtual
    /// exit every path ends at has none.
    pub fn parent(&self, vertex: Vertex) -> Option<Vertex> {
        self.parent[vertex].filter(|&parent| parent != vertex && parent != self.root)
    }

    /// Whether `ancestor` is the vertex or (post-)dominates it.
    pub fn contains(&self, ancestor: Vertex, vertex: Vertex) -> bool {
        let mut at = Some(vertex);
        while let Some(current) = at {
            if current == ancestor {
                return true;
            }
            at = self.parent(current);
        }
        false
    }
}

impl<'f> Flow<'f> {
    // rstyle-allow(mutated_targets, mutation_per_target): a flow is built by interning its vertices and their edges
    /// The function's flow, or `None` when it emits none.
    pub fn of(function: &'f Function) -> Option<Self> {
        let cfg = &function.cfg;
        Self::over((&cfg.entry, &cfg.exits, &cfg.edges), None)
    }

    /// The flow of a closure written in the function, or `None` when it records no edge.
    pub fn of_closure(closure: &'f ClosureFlow) -> Option<Self> {
        let boundaries = (
            closure.entry.as_str(),
            &closure.exits[..],
            &closure.edges[..],
        );
        Self::over(boundaries, Some(&closure.node))
    }

    // rstyle-allow(mutated_targets, mutation_per_target): a flow is built by interning its vertices and their edges
    fn over(
        (entry, exits, recorded): (&'f str, &'f [Exit], &'f [CfgEdge]),
        closure: Option<&'f str>,
    ) -> Option<Self> {
        if recorded.is_empty() {
            return None;
        }
        let mut indices: HashMap<&'f str, Vertex> = HashMap::new();

        let mut ids: Vec<&'f str> = Vec::new();
        let mut index = |id: &'f str| {
            *indices.entry(id).or_insert_with(|| {
                ids.push(id);
                ids.len() - 1
            })
        };
        let entry = index(entry);

        let exits: Vec<Vertex> = exits.iter().map(|exit| index(&exit.id)).collect();
        let mut transfers = Vec::with_capacity(recorded.len());
        for edge in recorded {
            let (source, target) = (index(&edge.source), index(&edge.target));
            transfers.push((
                source,
                target,
                edge.kind.as_str(),
                edge.loop_role.as_deref(),
            ));
        }

        let mut edges = vec![Vec::new(); ids.len()];
        let mut successors = vec![Vec::new(); ids.len()];
        for (source, target, kind, role) in transfers {
            edges[source].push((target, kind, role));
            successors[source].push(target);
        }

        Some(Self {
            closure,
            forward: Graph::new(successors),
            ids,
            indices,
            edges,
            entry,
            exits,
        })
    }

    /// Source IDs reached by this flow, including immediate children of the entry.
    fn reached(&self) -> HashSet<&'f str> {
        self.order().into_iter().map(|v| self.id(v)).collect()
    }

    pub fn id(&self, vertex: Vertex) -> &'f str {
        self.ids[vertex]
    }

    /// What the closure whose flow this is captures: none for a function's own flow.
    fn captured(&self, function: &'f Function) -> impl Iterator<Item = &'f str> {
        let closure = function.nodes.iter();
        let closure = closure.filter(|node| Some(node.id.as_str()) == self.closure);
        closure
            .flat_map(|node| node.captures.iter().flatten())
            .map(|capture| capture.symbol.as_str())
    }

    pub fn vertex(&self, id: &str) -> Option<Vertex> {
        self.indices.get(id).copied()
    }

    pub fn entry(&self) -> Vertex {
        self.entry
    }

    /// The vertices the entry reaches, each before its successors, loops aside.
    pub fn order(&self) -> Vec<Vertex> {
        self.forward.order(self.entry)
    }

    pub fn dominators(&self) -> Tree {
        Tree {
            parent: self.forward.immediate(self.entry),
            root: self.entry,
        }
    }

    /// Post-dominators against a virtual exit that every path ends at: the exits, a call
    /// that never returns, and a loop nothing leaves.
    pub fn post_dominators(&self) -> Tree {
        let size = self.ids.len();
        let root = size;
        let reachable = self.order();

        let mut ends: Vec<Vertex> = self.exits.clone();
        ends.extend(
            reachable
                .iter()
                .copied()
                .filter(|&vertex| self.forward.successors[vertex].is_empty()),
        );
        loop {
            let reversed = self.reversed(root, &ends);
            let seen: HashSet<Vertex> = reversed.order(root).into_iter().collect();
            // The last vertex in order that nothing ends is where its endless loop repeats.
            match reachable.iter().rev().find(|vertex| !seen.contains(vertex)) {
                Some(&stuck) => ends.push(stuck),
                None => {
                    return Tree {
                        parent: reversed.immediate(root),
                        root,
                    };
                }
            }
        }
    }

    fn reversed(&self, root: Vertex, ends: &[Vertex]) -> Graph {
        let mut successors = vec![Vec::new(); root + 1];
        for (source, targets) in self.forward.successors.iter().enumerate() {
            for &target in targets {
                successors[target].push(source);
            }
        }
        successors[root] = ends.to_vec();
        Graph::new(successors)
    }

    /// Each transfer a branch makes to a vertex that does not always follow it, with
    /// every vertex that runs because of it.
    pub fn control_dependence(&self, post: &Tree) -> Vec<(Vertex, Vertex, &'f str)> {
        let mut found = BTreeSet::new();
        for source in self.order() {
            let stop = post.parent(source);
            for &(target, kind, _) in &self.edges[source] {
                let mut at = Some(target);
                while let Some(current) = at.filter(|&current| Some(current) != stop) {
                    found.insert((source, current, kind));
                    at = post.parent(current);
                }
            }
        }
        found.into_iter().collect()
    }

    /// Whether any path through the function repeats a vertex.
    fn has_cycle(&self) -> bool {
        let order = self.order();
        let mut position = vec![usize::MAX; self.ids.len()];
        for (at, &vertex) in order.iter().enumerate() {
            position[vertex] = at;
        }
        order.iter().any(|&vertex| {
            self.forward.successors[vertex]
                .iter()
                .any(|&target| position[target] <= position[vertex])
        })
    }

    // rstyle-allow(mutated_targets): one propagation per candidate reuses its working sets
    /// Every vertex each vertex is sure to reach: on all paths from it, however it goes,
    /// and with no chance of repeating a loop forever first.
    fn sure_to_reach(&self) -> Vec<Vec<Vertex>> {
        let degrees: Vec<usize> = self.forward.successors.iter().map(Vec::len).collect();
        let mut reached = vec![Vec::new(); self.ids.len()];
        let mut remaining = degrees.clone();

        let mut queue = Vec::with_capacity(self.ids.len());
        for candidate in self.order() {
            remaining.copy_from_slice(&degrees);
            queue.clear();
            queue.push(candidate);
            // The candidate counts as reached however it continues; a repeat must not re-add it.
            remaining[candidate] = 0;
            let mut head = 0;
            while let Some(&vertex) = queue.get(head) {
                head += 1;
                reached[vertex].push(candidate);
                for &predecessor in &self.forward.predecessors[vertex] {
                    if remaining[predecessor] == 0 {
                        continue;
                    }
                    remaining[predecessor] -= 1;
                    if remaining[predecessor] == 0 {
                        queue.push(predecessor);
                    }
                }
            }
        }
        reached
    }

    /// What runs only if a loop before it finishes, beyond what post-dominance says: each
    /// branch, and what one way out of it is sure to reach but the branch itself is not.
    /// `None` when the function is too large for this to be worth computing.
    fn termination_dependence(
        &self,
        known: &BTreeSet<(Vertex, Vertex, &'f str)>,
    ) -> Option<Vec<(Vertex, Vertex, &'f str)>> {
        if !self.has_cycle() {
            return Some(Vec::new());
        }
        let transfers: usize = self.edges.iter().map(Vec::len).sum();
        if self.ids.len().saturating_mul(transfers) > TERMINATION_BUDGET {
            return None;
        }

        let reached = self.sure_to_reach();
        let mut found = BTreeSet::new();
        for source in self.order() {
            let mine: HashSet<Vertex> = reached[source].iter().copied().collect();
            let distinct: HashSet<Vertex> =
                self.forward.successors[source].iter().copied().collect();
            if distinct.len() < 2 {
                continue;
            }
            for &(target, kind, _) in &self.edges[source] {
                for &candidate in &reached[target] {
                    let new = candidate == source || !mine.contains(&candidate);
                    if new && !known.contains(&(source, candidate, kind)) {
                        found.insert((source, candidate, kind));
                    }
                }
            }
        }

        Some(found.into_iter().collect())
    }

    /// Each loop's head and the transfers that repeat it.
    pub fn back_edges(&self) -> Vec<(Vertex, Vertex)> {
        self.order()
            .into_iter()
            .flat_map(|source| {
                self.edges[source]
                    .iter()
                    .filter(|(_, _, role)| *role == Some("back_edge"))
                    .map(move |&(target, _, _)| (source, target))
            })
            .collect()
    }

    /// Each vertex's predecessors, each with whether its transfer there is an exception's.
    fn arrivals(&self) -> Vec<Vec<(Vertex, bool)>> {
        let mut found = vec![Vec::new(); self.ids.len()];
        for (source, transfers) in self.edges.iter().enumerate() {
            for &(target, kind, _) in transfers {
                found[target].push((source, kind == RAISES));
            }
        }
        found
    }
}

/// A set of definitions.
#[derive(Clone, PartialEq, Eq)]
struct Bits(Vec<u64>);

impl Bits {
    fn empty(size: usize) -> Self {
        Self(vec![0; size.div_ceil(64)])
    }

    fn insert(&mut self, bit: usize) {
        self.0[bit / 64] |= 1 << (bit % 64);
    }

    fn contains(&self, bit: usize) -> bool {
        self.0[bit / 64] & (1 << (bit % 64)) != 0
    }

    fn union(&mut self, other: &Self) {
        for (word, more) in self.0.iter_mut().zip(&other.0) {
            *word |= more;
        }
    }

    fn remove_all(&mut self, other: &Self) {
        for (word, gone) in self.0.iter_mut().zip(&other.0) {
            *word &= !gone;
        }
    }
}

/// One write of a symbol at a vertex.
#[derive(Clone, Copy)]
pub struct Definition<'f> {
    pub vertex: Vertex,
    pub symbol: &'f str,
}

/// One read of a symbol at a vertex.
struct Read<'f> {
    vertex: Vertex,
    symbol: &'f str,
}

/// Which definitions reach each vertex, and who reads what.
pub struct Reaching<'f> {
    pub definitions: Vec<Definition<'f>>,
    reads: Vec<Read<'f>>,
    /// Strong writes that kill the previous definition at this vertex.
    overwrites: BTreeMap<Vertex, BTreeSet<&'f str>>,
    before: Vec<Bits>,
    /// Definitions seen at consumption for each deferred read, indexed by its place in `reads`.
    late: HashMap<usize, Bits>,
}

impl<'f> Reaching<'f> {
    /// Where each symbol is read, written and overwritten. A parameter is written at entry,
    /// and so is what a closure captures, at the entry of the closure's own flow: a read there
    /// sees what the binding held when the closure ran. A write of part of a place, or through
    /// a borrow, keeps what was there. A compound assignment reads the name it updates where
    /// the flow runs the name, and stores the result once the assignment completes, after its
    /// operands: a read in between sees the name's earlier value.
    /// Reads in a generator body instead see the bindings available where it runs.
    pub fn of(function: &'f Function, flow: &Flow<'f>, tables: &Tables<'_>) -> Self {
        let strong = whole_updates(function);
        let parameters = function.symbols.iter();
        let parameters = parameters.filter(|symbol| symbol.node.is_none());
        let mut definitions: Vec<Definition<'f>> = parameters
            .map(|symbol| symbol.id.as_str())
            .chain(flow.captured(function))
            .map(|symbol| Definition {
                vertex: flow.entry(),
                symbol,
            })
            .collect();
        let mut reads = Vec::new();

        let mut overwrites: BTreeMap<Vertex, BTreeSet<&'f str>> = BTreeMap::new();
        for access in &function.accesses {
            let Some(vertex) = flow.vertex(&access.node) else {
                continue;
            };
            let symbol = access.symbol.as_str();
            if access.mode != AccessMode::Read {
                definitions.push(Definition { vertex, symbol });
            }
            if access.mode != AccessMode::Write {
                reads.push(Read { vertex, symbol });
            }
            if access.mode == AccessMode::Write
                || (access.mode == AccessMode::ReadWrite && strong.contains(access.node.as_str()))
            {
                overwrites.entry(vertex).or_default().insert(symbol);
            }
        }
        let stored = stored_on_completion(function, flow);
        let before = fixed_point(flow, &definitions, &overwrites, &stored);
        // The solver needs the original target to distinguish a store from a read
        // of the old value. Report the kill at the actual completion vertex.
        for (target, completion) in stored {
            if let Some(symbols) = overwrites.remove(&target) {
                overwrites.entry(completion).or_default().extend(symbols);
            }
        }

        let inline = Self {
            definitions,
            reads,
            overwrites,
            before,
            late: HashMap::new(),
        };
        let late = late::late_reads(&inline, (function, flow), tables);
        Self { late, ..inline }
    }

    /// Whether the definition reaches the vertex before it runs.
    pub fn reaches(&self, definition: usize, vertex: Vertex) -> bool {
        self.before[vertex].contains(definition)
    }

    /// Each read with each definition that reaches it, or that reaches where it runs, for a
    /// read in lazy code: definition vertex, read vertex, symbol.
    pub fn data_dependence(&self) -> Vec<(Vertex, Vertex, &'f str)> {
        let mut by_symbol: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, definition) in self.definitions.iter().enumerate() {
            by_symbol.entry(definition.symbol).or_default().push(index);
        }
        let mut found = BTreeSet::new();

        for (index, read) in self.reads.iter().enumerate() {
            let seen = self.late.get(&index).unwrap_or(&self.before[read.vertex]);
            for &definition in by_symbol.get(read.symbol).into_iter().flatten() {
                if seen.contains(definition) {
                    let source = self.definitions[definition].vertex;
                    found.insert((source, read.vertex, read.symbol));
                }
            }
        }
        found.into_iter().collect()
    }
}

/// `x += 1` replaces what `x` held; other reads and writes at one node keep it.
pub fn whole_updates(function: &Function) -> HashSet<&str> {
    name_updates(function).map(|(_, target)| target).collect()
}

/// Each compound assignment to a name, with the name's node.
fn name_updates(function: &Function) -> impl Iterator<Item = (&str, &str)> {
    let kinds: HashMap<&str, NodeKind> = function
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node.kind))
        .collect();
    function
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::CompoundAssignment)
        .filter_map(|node| Some((node.id.as_str(), node.children.first()?.as_str())))
        .filter(move |(_, target)| kinds.get(target) == Some(&NodeKind::Identifier))
}

/// The vertex of each compound assignment whose name's vertex runs before it on every path,
/// by the name's. Its result is stored only once it completes. Where the flow doesn't run the
/// name first, what is written there stays there.
fn stored_on_completion(function: &Function, flow: &Flow<'_>) -> HashMap<Vertex, Vertex> {
    let updates: Vec<(Vertex, Vertex)> = name_updates(function)
        .filter_map(|(assignment, target)| Some((flow.vertex(target)?, flow.vertex(assignment)?)))
        .filter(|(target, assignment)| target != assignment)
        .collect();
    if updates.is_empty() {
        return HashMap::new();
    }
    let dominators = flow.dominators();
    updates
        .into_iter()
        .filter(|&(target, assignment)| dominators.contains(target, assignment))
        .collect()
}

/// What a vertex does to the definitions that reach it: those it makes, and those it
/// overwrites.
#[derive(Clone)]
struct Transfer {
    made: Bits,
    removed: Bits,
}

impl Transfer {
    fn new(count: usize) -> Self {
        Self {
            made: Bits::empty(count),
            removed: Bits::empty(count),
        }
    }

    /// The definitions that leave, of those that arrive.
    fn apply(&self, arriving: &Bits) -> Bits {
        let mut leaving = arriving.clone();
        leaving.remove_all(&self.removed);
        leaving.union(&self.made);
        leaving
    }
}

/// What each vertex does as it runs, and what an assignment does once it completes.
struct Transfers {
    count: usize,
    runs: Vec<Transfer>,
    completes: HashMap<Vertex, Transfer>,
}

impl Transfers {
    /// Each definition and overwrite where it happens: as its vertex runs, or once the
    /// assignment that stores it completes.
    fn of(
        size: usize,
        definitions: &[Definition<'_>],
        overwrites: &BTreeMap<Vertex, BTreeSet<&str>>,
        stored: &HashMap<Vertex, Vertex>,
    ) -> Self {
        let count = definitions.len();
        let mut transfers = Self {
            count,
            runs: vec![Transfer::new(count); size],
            completes: HashMap::new(),
        };
        let mut of_symbol: HashMap<&str, Bits> = HashMap::new();
        for (index, definition) in definitions.iter().enumerate() {
            transfers.at(stored, definition.vertex).made.insert(index);
            of_symbol
                .entry(definition.symbol)
                .or_insert_with(|| Bits::empty(count))
                .insert(index);
        }
        for (&vertex, symbols) in overwrites {
            let transfer = transfers.at(stored, vertex);
            for symbol in symbols {
                transfer.removed.union(&of_symbol[symbol]);
            }
        }
        transfers
    }

    fn at(&mut self, stored: &HashMap<Vertex, Vertex>, vertex: Vertex) -> &mut Transfer {
        let Some(&assignment) = stored.get(&vertex) else {
            return &mut self.runs[vertex];
        };
        let count = self.count;
        self.completes
            .entry(assignment)
            .or_insert_with(|| Transfer::new(count))
    }

    /// What leaves the vertex, of what arrives: by an exception, where that differs, and by
    /// every other transfer. An assignment can raise before it stores its result or, as an
    /// update in place can, after it has changed what it updates, so both can leave that way.
    fn leaving(&self, vertex: Vertex, arriving: &Bits) -> (Option<Bits>, Bits) {
        let ran = self.runs[vertex].apply(arriving);
        let Some(completion) = self.completes.get(&vertex) else {
            return (None, ran);
        };
        let done = completion.apply(&ran);
        let mut raised = ran;
        raised.union(&done);
        (Some(raised), done)
    }
}

// rstyle-allow(mutated_targets): reaching definitions iterates its sets until they settle
/// The definitions reaching each vertex, propagated until nothing changes.
fn fixed_point(
    flow: &Flow<'_>,
    definitions: &[Definition<'_>],
    overwrites: &BTreeMap<Vertex, BTreeSet<&str>>,
    stored: &HashMap<Vertex, Vertex>,
) -> Vec<Bits> {
    let size = flow.ids.len();
    let count = definitions.len();
    let transfers = Transfers::of(size, definitions, overwrites, stored);
    let arrivals = flow.arrivals();

    let empty = Bits::empty(count);
    let mut raised: HashMap<Vertex, Bits> = HashMap::new();
    let mut after = Vec::with_capacity(size);
    for vertex in 0..size {
        let (thrown, done) = transfers.leaving(vertex, &empty);
        raised.extend(thrown.map(|thrown| (vertex, thrown)));
        after.push(done);
    }
    let order = flow.order();
    let mut before = vec![empty; size];

    let mut changed = true;
    while changed {
        changed = false;
        for &vertex in &order {
            let mut incoming = Bits::empty(count);
            for &(predecessor, raising) in &arrivals[vertex] {
                let thrown = raised.get(&predecessor).filter(|_| raising);
                incoming.union(thrown.unwrap_or(&after[predecessor]));
            }
            let (thrown, done) = transfers.leaving(vertex, &incoming);
            if let Some(thrown) = thrown.filter(|thrown| raised.get(&vertex) != Some(thrown)) {
                raised.insert(vertex, thrown);
                changed = true;
            }
            before[vertex] = incoming;
            changed |= after[vertex] != done;
            after[vertex] = done;
        }
    }

    before
}

/// How far a function's derived graph can be relied on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
    /// Follows from what the frontend recorded.
    Known,
    /// Holds except where `reasons` say the recorded facts stop short.
    Approximated,
    /// The frontend records too little to say; coverage can make it known.
    #[default]
    Unknown,
}

/// A data edge: the write at `source` can be what the read at `target` sees.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataEdge {
    pub source: String,
    pub target: String,
    pub symbol: String,
    /// The symbol can also change through a borrow, a capture or lazy code, which no edge shows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approximate: bool,
}

/// A control edge: `target` runs because the branch at `source` went this way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlEdge {
    pub source: String,
    pub target: String,
    pub kind: String,
    /// Holds only because a loop between them might never finish; a target that
    /// post-dominates the branch otherwise.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub termination: bool,
}

/// An execution edge: `source` is the nearest operation that always runs before `target`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionEdge {
    pub source: String,
    pub target: String,
}

/// A function's derived flow facts, in terms of the node IDs of its document.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Derived {
    /// Direct local reads, keyed by node, only for a fully checked scalar flow.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub local_initialization: BTreeMap<String, local_initialization::Read>,
    /// Last declared resource writes on a complete straight path to normal exit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_exit: Option<resources::ResourceExit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_readiness: Option<package_init::Readiness>,
    /// Reachable returns at the program boundary and their effect on pending asynchronous calls.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub program_return_exits: BTreeMap<String, String>,
    /// Asynchronous registrations with a forced unhandled panic from their entry function.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub async_panics: BTreeMap<String, panics::PanicPath>,
    /// Forced panic sources and the reachable outcomes of unwinding this frame.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub panic_paths: BTreeMap<String, panics::PanicPath>,
    /// Calls outside cleanup in which a direct handler cannot intercept an unwind.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inactive_handlers: BTreeMap<String, Vec<String>>,
    /// Language-guaranteed ordering of events within an operand expression.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub evaluation_orders: BTreeMap<String, evaluation_order::EvaluationOrder>,
    /// Channel operations and their possible completion conditions.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub communications: BTreeMap<String, channels::Communication>,
    /// Channel length and capacity observations.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub channel_observations: BTreeMap<String, channels::Observation>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub generic_comparisons: BTreeMap<String, generic_equality::Comparison>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub aggregate_comparisons: BTreeMap<String, aggregate_equality::Comparison>,
    /// Eligible communication alternatives and ordered receive destinations.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub select_cases: BTreeMap<String, selects::Selection>,
    /// Function-range callback argument transport and legal continuations.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub range_callbacks: BTreeMap<String, iterator_calls::Callback>,
    /// Deferred and asynchronous invocations, their saved operands and execution boundaries.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub scheduled_calls: BTreeMap<String, call_frames::Invocation>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub output: BTreeMap<String, output::Output>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub call_returns: BTreeMap<String, call_returns::CallReturn>,
    /// Result slots initialized on entry, and their explicit or implicit sources at return.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub result_slots: Vec<call_frames::ResultSlot>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub return_sources: BTreeMap<String, Vec<call_frames::ResultSource>>,
    /// Types and finite items offered by range iteration.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub range_items: BTreeMap<String, range_items::RangeItems>,
    /// Constant operands of repeats, by operand: how many times each evaluation of the repeat
    /// evaluates one. Any other operand is evaluated once, and has no entry.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub repeat_demands: BTreeMap<String, repeat_demand::Demand>,
    /// Reachable operations with no successor because execution permanently blocks.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub permanent_blocks: BTreeMap<String, String>,
    /// Ordered concrete type-case matches for local static call sites.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_switches: Vec<type_switch::TypeSwitch>,
    /// Counted loop declaration and renewal boundaries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub iteration_phases: Vec<iteration_storage::IterationPhase>,
    /// Address-taking and closure sites with a known loop binding lifetime.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub iteration_storage: Vec<iteration_storage::IterationStorage>,
    /// Closures made in this flow whose environment the producer's contract and the graph
    /// prove, by node: what each slot holds, the definitions a stored value comes from, and the
    /// reads of it in the closure's body. Data edges and every other field are as without it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub capture_sources: BTreeMap<String, Vec<CaptureSource>>,
    /// Argument parts at the first operation, indexed by binding symbol.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameter_entries: BTreeMap<String, ParameterEntry>,
    pub standing: Standing,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    /// What the frontend leaves out of every function's flow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assumptions: Vec<String>,
    /// Each reached vertex and its immediate dominator.
    pub dominators: BTreeMap<String, String>,
    /// Each reached vertex and its immediate post-dominator, when one is not the virtual exit.
    pub post_dominators: BTreeMap<String, String>,
    /// Absent when the frontend records no accesses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Vec<DataEdge>>,
    pub control: Vec<ControlEdge>,
    pub execution: Vec<ExecutionEdge>,
    /// Explicit return operands delivered to the normal exit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<ResultEdge>,
    /// Each loop head, with the vertices that repeat it.
    pub loops: BTreeMap<String, Vec<String>>,
    /// The same of each closure written in the function, by the closure's node. Its body runs
    /// when it's called, so it is a flow of its own, and none of the above holds any of it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub closures: BTreeMap<String, Derived>,
}

impl Derived {
    fn unknown(reason: String) -> Self {
        Self {
            reasons: vec![reason],
            ..Self::default()
        }
    }
}

/// Apply a unit-level query to each separately executed flow, restricted to
/// statements reachable from its own entry.
fn each_reached<'f>(
    function: &'f Function,
    derived: &mut Derived,
    mut apply: impl FnMut(&Flow<'f>, HashSet<&'f str>, &mut Derived),
) {
    if let Some(flow) = Flow::of(function) {
        apply(&flow, flow.reached(), derived);
    }
    for closure in &function.cfg.closures {
        let Some(flow) = Flow::of_closure(closure) else {
            continue;
        };
        let Some(own) = derived.closures.get_mut(&closure.node) else {
            continue;
        };
        let reached = flow.reached();
        apply(&flow, reached, own);
    }
}

/// The status a document or the function itself declares of a coverage entry.
pub(super) fn declared((document, function): Entries<'_>, name: &str) -> Option<Status> {
    function
        .and_then(|declarations| declarations.get(name))
        .or_else(|| document.get(name))
        .map(|capability| capability.status)
}

pub(super) fn usable(status: Option<Status>) -> bool {
    matches!(status, Some(Status::Supported | Status::Approximated))
}

/// Symbols something other than their name can change: borrowed exclusively, reached by a
/// raw pointer, captured to be changed, or written with what was there kept, which is what a
/// read and write at one node says unless it replaces the value. Their data edges say what
/// the names do, not everything that happens. What a lowering does to run the construct it
/// stands for says nothing of this.
pub fn changed_elsewhere<'f>(function: &'f Function, flow: &Flow<'f>) -> BTreeSet<&'f str> {
    let strong = whole_updates(function);
    let written: HashSet<&str> = function
        .nodes
        .iter()
        .filter(|node| node.provenance.origin != Origin::Desugaring)
        .filter(|node| flow.vertex(&node.id).is_some())
        .map(|node| node.id.as_str())
        .collect();
    let borrowed = function
        .places
        .iter()
        .filter(|place| matches!(place.mode, PlaceMode::Exclusive | PlaceMode::Raw))
        .filter(|place| written.contains(place.node.as_str()))
        .filter_map(|place| place.root.symbol.as_deref());
    let captured = function
        .nodes
        .iter()
        .filter(|node| written.contains(node.id.as_str()))
        .flat_map(|node| node.captures.iter().flatten())
        .filter(|capture| matches!(capture.mode.as_str(), "exclusive" | "unique"))
        .map(|capture| capture.symbol.as_str());
    let kept = function
        .accesses
        .iter()
        .filter(|access| access.mode == AccessMode::ReadWrite)
        .filter(|access| written.contains(access.node.as_str()))
        .filter(|access| !strong.contains(access.node.as_str()))
        .map(|access| access.symbol.as_str());

    borrowed.chain(captured).chain(kept).collect()
}

/// Symbols written in part: data edges treat a place as a whole, so a read of one field
/// can show an edge from a write of another.
fn written_in_part<'f>(function: &'f Function, flow: &Flow<'f>) -> BTreeSet<&'f str> {
    function
        .places
        .iter()
        .filter(|place| !place.path.is_empty() && flow.vertex(&place.node).is_some())
        .filter_map(|place| place.root.symbol.as_deref())
        .collect()
}

/// A coverage table and the function's own override of it.
pub(super) type Entries<'c> = (&'c Declarations, Option<&'c Declarations>);

/// The layers and capabilities a function is covered by.
pub(super) fn entries<'c>(
    coverage: &'c Coverage,
    function: &'c Function,
) -> (Entries<'c>, Entries<'c>) {
    let own = function.coverage.as_ref();
    let layers = (&coverage.layers, own.and_then(|own| own.layers.as_ref()));
    let capabilities = (
        &coverage.capabilities,
        own.and_then(|own| own.capabilities.as_ref()),
    );
    (layers, capabilities)
}

/// A function's flow, or why it has none to read.
fn declared_flow<'f>(coverage: &Coverage, function: &'f Function) -> Result<Flow<'f>, String> {
    let (layers, _) = entries(coverage, function);
    if !usable(declared(layers, "cfg")) {
        return Err("The frontend does not emit this function's control flow".into());
    }
    Flow::of(function).ok_or_else(|| "The function records no control flow".to_owned())
}

/// Whether a function's accesses can be taken as all of them. A frontend that declares its
/// accesses complete can have none to record.
fn accesses_recorded(coverage: &Coverage, function: &Function) -> bool {
    let (layers, _) = entries(coverage, function);
    !function.accesses.is_empty()
        || function.symbols.is_empty()
        || declared(layers, "symbol") == Some(Status::Supported)
}

/// Why a function's tree isn't all of it, when it isn't. What's missing could do anything.
pub fn syntax_gap(coverage: &Coverage, function: &Function) -> Option<&'static str> {
    let (layers, _) = entries(coverage, function);
    if declared(layers, "ast") != Some(Status::Supported) {
        return Some(PARTIAL_SYNTAX);
    }
    function
        .nodes
        .iter()
        .any(|node| node.kind == NodeKind::Unsupported)
        .then_some(UNMODELED_SYNTAX)
}

/// Whether a frontend holds a function's whole tree with its children in the order they're
/// evaluated, and gives its control flow. Like the flow facts, this accepts an approximated
/// flow: an edge that is missing or wrong is for the reader to rule out.
pub fn whole(coverage: &Coverage, function: &Function) -> bool {
    let (layers, capabilities) = entries(coverage, function);
    syntax_gap(coverage, function).is_none()
        && usable(declared(layers, "cfg"))
        && declared(capabilities, "evaluation-order") == Some(Status::Supported)
}

/// Why a function's tree isn't all of it, written as the reason's own text. Spelled as an
/// alias, so deriving `Deserialize` doesn't borrow from what's read.
pub type SyntaxGap = Option<&'static str>;

const PARTIAL_SYNTAX: &str = "The frontend does not hold all of this function's syntax";
const UNMODELED_SYNTAX: &str = "The function holds a construct the frontend does not model";
/// Every reason a function's tree can fall short of it.
const SYNTAX_GAPS: [&str; 2] = [PARTIAL_SYNTAX, UNMODELED_SYNTAX];

/// A syntax gap as a store keeps it: its text, read back as the reason's own.
pub mod syntax_gap_text {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(
        gap: &Option<&'static str>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serde::Serialize::serialize(gap, serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<&'static str>, D::Error> {
        let Some(gap) = Option::<String>::deserialize(deserializer)? else {
            return Ok(None);
        };
        let known = super::SYNTAX_GAPS.iter().find(|known| **known == gap);
        let known = known.ok_or_else(|| D::Error::custom(format!("no syntax gap reads {gap}")));
        known.copied().map(Some)
    }
}

/// A function's flow when all of its syntax, what reads and writes each binding and what its calls
/// resolve to are known too, or why they aren't. Whatever isn't in the tree, such as code a
/// compiler couldn't parse or a construct a frontend doesn't model, can do anything, so nothing can
/// be said to be unused.
pub fn with_accesses<'f>(coverage: &Coverage, function: &'f Function) -> Result<Flow<'f>, String> {
    let flow = declared_flow(coverage, function)?;
    complete_accesses(coverage, function)?;
    Ok(flow)
}

/// Why a function's syntax, accesses, aliasing or call resolution are not all known, if not.
fn complete_accesses(coverage: &Coverage, function: &Function) -> Result<(), String> {
    let (_, capabilities) = entries(coverage, function);
    if let Some(gap) = syntax_gap(coverage, function) {
        return Err(gap.into());
    }

    if !accesses_recorded(coverage, function) {
        return Err("The frontend records no accesses for this function".into());
    }
    if !usable(declared(capabilities, "aliasing")) {
        return Err("The frontend does not say what can alias in this function".into());
    }
    if !usable(declared(capabilities, "resolution")) {
        return Err("The frontend does not say what this function's calls resolve to".into());
    }
    Ok(())
}

/// Everything derived of a function under this coverage. Unknown where the frontend emits
/// no flow, whatever the reason: the same function becomes known as its coverage grows.
pub fn derive(coverage: &Coverage, function: &Function, tables: &Tables<'_>) -> Derived {
    let flow = match declared_flow(coverage, function) {
        Ok(flow) => flow,
        Err(reason) => return Derived::unknown(reason),
    };
    let closures = function.cfg.closures.iter().filter_map(|closure| {
        let flow = Flow::of_closure(closure)?;
        let derived = derived_of(coverage, (function, &flow), tables);
        Some((closure.node.clone(), derived))
    });
    let derived = Derived {
        closures: closures.collect(),
        ..derived_of(coverage, (function, &flow), tables)
    };
    let reads = local_initialization::inspect((coverage, function), tables, &flow, &derived);
    Derived {
        local_initialization: reads.unwrap_or_default(),
        ..derived
    }
}

/// What one flow of a function establishes: its own, or a closure's.
fn derived_of(
    coverage: &Coverage,
    (function, flow): (&Function, &Flow<'_>),
    tables: &Tables<'_>,
) -> Derived {
    let (_, capabilities) = entries(coverage, function);
    let (dominators, post) = (flow.dominators(), flow.post_dominators());

    let aliased = changed_elsewhere(function, flow);
    let late = written_late(function, flow);
    let unshown: BTreeSet<&str> = aliased.union(&late).copied().collect();
    let reaching =
        accesses_recorded(coverage, function).then(|| Reaching::of(function, flow, tables));
    let data = reaching
        .as_ref()
        .map(|reaching| data_edges((function, flow), reaching, &unshown, tables));

    let (control, too_large) = control_edges(flow, &post);
    let read = (data.is_some(), capabilities, tables.wording());
    let mut reasons = limits((function, flow), read, (&aliased, &late));
    reasons.extend(too_large);
    let (iteration_storage, iteration_phases) =
        iteration_storage::derive(tables, function, flow, &dominators);

    let inputs = reaching.as_ref().zip(data.as_deref());
    Derived {
        parameter_entries: parameter_entries::derive((function, flow), tables, inputs, &reasons),
        dominators: tree_map(flow, &dominators),
        post_dominators: tree_map(flow, &post),
        data,
        control,
        execution: execution_edges(flow, &dominators),
        results: results::derive(function, (flow, &dominators, &post), tables),
        iteration_storage,
        iteration_phases,
        loops: loops(flow),
        permanent_blocks: permanent_blocks(tables, function, flow),
        capture_sources: capture_sources::derive(
            (coverage, tables),
            (function, flow),
            (reaching.as_ref(), &unshown),
        ),
        ..coverage_summary(reasons, capabilities)
    }
}

fn coverage_summary(reasons: Vec<String>, capabilities: Entries<'_>) -> Derived {
    Derived {
        standing: match reasons.is_empty() {
            true => Standing::Known,
            false => Standing::Approximated,
        },
        reasons,
        assumptions: match declared(capabilities, "exceptional-flow") {
            Some(Status::Supported) => Vec::new(),
            _ => vec!["Unwinding and exceptions are not transfers here".into()],
        },
        ..Derived::default()
    }
}

// rstyle-allow(mutation_per_target): adds each limit that applies
/// Where the recorded facts stop short of the whole function.
fn limits<'f>(
    (function, flow): (&'f Function, &Flow<'f>),
    (has_data, capabilities, wording): (bool, Entries<'_>, Wording),
    (aliased, late): (&BTreeSet<&str>, &BTreeSet<&str>),
) -> Vec<String> {
    let mut reasons = Vec::new();
    if !has_data {
        reasons.push("The frontend records no accesses, so data dependence is unknown".into());
    }
    if !usable(declared(capabilities, "aliasing")) {
        reasons.push("The frontend does not say what can alias".into());
    }

    if !aliased.is_empty() {
        let variables = names(function, aliased);
        let reason = wording.say(Message::ChangedElsewhere, &[("variables", &variables)]);
        reasons.push(reason);
    }
    if !late.is_empty() {
        reasons.push(format!(
            "{} is written in lazy code, which runs where its value is consumed",
            names(function, late)
        ));
    }
    let partial = written_in_part(function, flow);
    if !partial.is_empty() {
        reasons.push(format!(
            "{} is written in part, and data edges treat a place as a whole",
            names(function, &partial)
        ));
    }

    reasons
}

fn names(function: &Function, symbols: &BTreeSet<&str>) -> String {
    let written: BTreeSet<&str> = function
        .symbols
        .iter()
        .filter(|symbol| symbols.contains(symbol.id.as_str()))
        .map(|symbol| symbol.name.as_str())
        .collect();
    written.into_iter().collect::<Vec<_>>().join(", ")
}

fn tree_map(flow: &Flow<'_>, tree: &Tree) -> BTreeMap<String, String> {
    flow.order()
        .into_iter()
        .filter_map(|vertex| {
            let parent = tree.parent(vertex)?;
            Some((flow.id(vertex).to_owned(), flow.id(parent).to_owned()))
        })
        .collect()
}

/// Each read with each write it can see; one of a symbol something else can change too is
/// approximate. A closure's change confined to one scalar item of a tuple binding that a read
/// provably doesn't see gives that read no edge.
fn data_edges(
    (function, flow): (&Function, &Flow<'_>),
    reaching: &Reaching<'_>,
    unshown: &BTreeSet<&str>,
    tables: &Tables<'_>,
) -> Vec<DataEdge> {
    let parts = projections::Parts::of(function, tables);
    reaching
        .data_dependence()
        .into_iter()
        .filter(|&(source, target, symbol)| !parts.apart(flow.id(source), flow.id(target), symbol))
        .map(|(source, target, symbol)| DataEdge {
            source: flow.id(source).to_owned(),
            target: flow.id(target).to_owned(),
            symbol: symbol.to_owned(),
            approximate: unshown.contains(symbol),
        })
        .collect()
}

/// A vertex that is not the entry or an exit is an operation of the body.
fn operation(flow: &Flow<'_>, vertex: Vertex) -> bool {
    vertex != flow.entry && !flow.exits.contains(&vertex)
}

/// What each branch decides. A function too large to say what depends on its loops
/// finishing states that, and keeps what post-dominance gives it.
fn control_edges(flow: &Flow<'_>, post: &Tree) -> (Vec<ControlEdge>, Option<String>) {
    let classic: BTreeSet<_> = flow.control_dependence(post).into_iter().collect();
    let extra = flow.termination_dependence(&classic);
    let limit = extra
        .is_none()
        .then(|| "Too large to say what depends on its loops finishing".to_owned());

    let marked = classic.into_iter().map(|edge| (edge, false));
    let edges = marked
        .chain(extra.into_iter().flatten().map(|edge| (edge, true)))
        .filter(|&((source, target, _), _)| operation(flow, source) && operation(flow, target))
        .map(|((source, target, kind), termination)| ControlEdge {
            source: flow.id(source).to_owned(),
            target: flow.id(target).to_owned(),
            kind: kind.to_owned(),
            termination,
        })
        .collect();
    (edges, limit)
}

fn execution_edges(flow: &Flow<'_>, dominators: &Tree) -> Vec<ExecutionEdge> {
    flow.order()
        .into_iter()
        .filter(|&vertex| operation(flow, vertex))
        .filter_map(|vertex| {
            let source = dominators
                .parent(vertex)
                .filter(|&parent| operation(flow, parent))?;
            Some(ExecutionEdge {
                source: flow.id(source).to_owned(),
                target: flow.id(vertex).to_owned(),
            })
        })
        .collect()
}

fn permanent_blocks(
    tables: &Tables<'_>,
    function: &Function,
    flow: &Flow<'_>,
) -> BTreeMap<String, String> {
    let Some(profile) = tables.flow_profile() else {
        return BTreeMap::new();
    };
    let Some(facts) = function
        .extensions
        .as_ref()
        .and_then(|ext| ext.get(&profile.permanent_blocks))
        .and_then(|rows| rows.as_object())
    else {
        return BTreeMap::new();
    };
    facts
        .iter()
        .filter_map(|(id, why)| {
            let node = flow.vertex(id)?;
            let reason = why.as_str()?;
            (flow.forward.successors[node].is_empty()
                && profile.blocking_reasons.iter().any(|r| r == reason))
            .then(|| (id.clone(), reason.to_owned()))
        })
        .collect()
}

fn loops(flow: &Flow<'_>) -> BTreeMap<String, Vec<String>> {
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (source, head) in flow.back_edges() {
        found
            .entry(flow.id(head).to_owned())
            .or_default()
            .push(flow.id(source).to_owned());
    }
    found
}
