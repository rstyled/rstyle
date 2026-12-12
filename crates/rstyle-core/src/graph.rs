//! Call graph over `FnFacts` and transitive effect propagation. Pure: no IO, no compiler types.
//!
//! Propagation rules (deliberately conservative, see `exported`):
//! - Only config-free "outward" kinds travel up an edge: io, network, global, time, random.
//!   `unsafe` and `unknown` describe the callee's own body, so callers do not inherit them.
//! - Writes travel only across a delegated `&mut` reborrow (`self.helper()`), as a single
//!   synthetic mutation effect, because that is the one case where the callee writes to
//!   the caller's own state.
//! - A function whose `side_effect_density` is suppressed (with a reason) is a declared
//!   boundary: it absorbs its effects and callers do not inherit them.
//! - Trait-method calls resolve to every impl (and the default body); the caller inherits only
//!   what *every* possible target does, so one expensive impl does not taint all generic callers.
//! - A callee's effects are collapsed to one per kind ("io: open +3 more"), so a caller's
//!   score reflects how many effectful callees it has, not how deep their bodies are.
//! - Effects go at most `depth` hops up. Rounds are synchronous, so cycles terminate and
//!   the result does not depend on iteration order.

use crate::facts::{ArgSource, Edge, EffectKind, FnFacts, MutationEvent};
use crate::rules::Effect;
use crate::suppress;
use crate::wording::{Message, Wording};
use std::{
    borrow::Borrow,
    collections::{BTreeMap, BTreeSet, HashSet},
};

/// Source-independent owner facts read by graph construction and propagation.
#[derive(Clone, Copy)]
pub struct EffectOwner<'a> {
    pub name: &'a str,
    pub mutations: &'a [MutationEvent],
    pub edges: &'a [Edge],
    /// The terms its language's labels use.
    pub wording: Wording,
}

/// Borrow just the graph inputs, without manufacturing authored function metrics.
pub trait EffectInput {
    fn effect_owner(&self) -> EffectOwner<'_>;
}

impl<F: Borrow<FnFacts>> EffectInput for F {
    fn effect_owner(&self) -> EffectOwner<'_> {
        let facts = self.borrow();
        EffectOwner {
            name: &facts.name,
            mutations: &facts.mutations,
            edges: &facts.edges,
            wording: facts.wording,
        }
    }
}

impl EffectInput for EffectOwner<'_> {
    fn effect_owner(&self) -> EffectOwner<'_> {
        *self
    }
}

/// A resolved call: one of `targets` runs at `line` of the caller. Several targets
/// mean a trait-method call (any impl, or the default body).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Callee {
    pub line: usize,
    pub targets: Vec<usize>,
    /// Provenance of each argument (see `Edge::args`).
    pub args: Vec<ArgSource>,
}

/// A call to a method a trait declares without a body, with no implementation to go to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct OpenCall {
    pub line: usize,
    pub callee: String,
}

/// `callees[i]` are the resolved calls out of `facts[i]`, sorted by (line, target).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Graph {
    pub callees: Vec<Vec<Callee>>,
    /// `open[i]` are the calls out of `facts[i]` that no implementation can answer, sorted.
    pub open: Vec<Vec<OpenCall>>,
}

impl Graph {
    /// `callers()[i]`: the functions with a resolved call into `facts[i]`, sorted.
    pub fn callers(&self) -> Vec<Vec<usize>> {
        let mut out: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); self.callees.len()];
        for (caller, calls) in self.callees.iter().enumerate() {
            for target in calls.iter().flat_map(|c| &c.targets) {
                out[*target].insert(caller);
            }
        }
        out.into_iter().map(|s| s.into_iter().collect()).collect()
    }

    /// What runs at an open call is unknown to its caller, once per callee, unless the
    /// caller's own events already account for it.
    pub fn add_open_calls(&self, direct: &mut [Vec<Effect>]) {
        for (effects, open) in direct.iter_mut().zip(&self.open) {
            if open.len() > 8 {
                add_many_open_calls(effects, open);
                continue;
            }
            for call in open {
                if effects.iter().all(|effect| effect.label != call.callee) {
                    effects.push(unknown_call(call));
                }
            }
        }
    }
}

/// Index labels only for longer lists. Keep the first call line and encounter order.
fn add_many_open_calls(effects: &mut Vec<Effect>, open: &[OpenCall]) {
    let mut seen = HashSet::with_capacity(effects.len() + open.len());
    seen.extend(effects.iter().map(|effect| effect.label.as_str()));
    let missing: Vec<_> = open
        .iter()
        .filter(|call| seen.insert(call.callee.as_str()))
        .collect();
    effects.extend(missing.into_iter().map(unknown_call));
}

fn unknown_call(call: &OpenCall) -> Effect {
    Effect {
        kind: EffectKind::Unknown,
        label: call.callee.clone(),
        line: call.line,
        via: None,
    }
}

pub fn build(facts: &[FnFacts]) -> Graph {
    build_identified(facts, |f| (f.id.as_str(), f.implements.as_deref()))
}

/// A graph over any owners, resolving a callee by each one's identity and the trait
/// function it implements.
pub fn build_identified<'a, F: EffectInput>(
    facts: &'a [F],
    identity: impl Fn(&'a F) -> (&'a str, Option<&'a str>),
) -> Graph {
    let mut by_id: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, f) in facts.iter().enumerate() {
        let (id, implements) = identity(f);
        by_id.entry(id).or_default().push(index);
        if let Some(trait_fn) = implements {
            by_id.entry(trait_fn).or_default().push(index);
        }
    }
    build_resolved(facts, |_, edge| {
        by_id
            .get(edge.callee.as_str())
            .into_iter()
            .flatten()
            .copied()
    })
}

/// Reuse graph construction with a consumer's scoped target indices, borrowing its owners.
pub fn build_resolved<F: EffectInput, T: IntoIterator<Item = usize>>(
    facts: &[F],
    mut targets: impl FnMut(usize, &crate::facts::Edge) -> T,
) -> Graph {
    let mut graph = Graph::default();
    for (caller, fact) in facts.iter().enumerate() {
        let (resolved, open) = caller_calls(caller, fact.effect_owner().edges, &mut targets);
        graph.callees.push(resolved);
        graph.open.push(open);
    }
    graph
}

/// One caller's calls with a target, and those with none that only an implementation can answer.
fn caller_calls<T: IntoIterator<Item = usize>>(
    caller: usize,
    edges: &[crate::facts::Edge],
    targets: &mut impl FnMut(usize, &crate::facts::Edge) -> T,
) -> (Vec<Callee>, Vec<OpenCall>) {
    let mut resolved = BTreeSet::new();
    let mut open = BTreeSet::new();
    for edge in edges {
        let mut targets: BTreeSet<_> = targets(caller, edge).into_iter().collect();
        if targets.is_empty() && edge.required {
            open.insert(OpenCall {
                line: edge.line,
                callee: edge.callee.clone(),
            });
        }
        targets.remove(&caller);
        if !targets.is_empty() {
            resolved.insert(Callee {
                line: edge.line,
                targets: targets.into_iter().collect(),
                args: edge.args.clone(),
            });
        }
    }
    (resolved.into_iter().collect(), open.into_iter().collect())
}

/// True for functions that declared themselves a side-effect boundary.
pub fn boundaries(facts: &[FnFacts]) -> Vec<bool> {
    facts.iter().map(is_boundary).collect()
}

/// The existing suppression policy over one borrowed owner.
pub fn is_boundary(facts: &FnFacts) -> bool {
    suppress::allows(&facts.preceding_line, "side_effect_density")
}

fn outward(kind: EffectKind) -> bool {
    matches!(
        kind,
        EffectKind::Io
            | EffectKind::Network
            | EffectKind::Global
            | EffectKind::Time
            | EffectKind::Random
    )
}

/// What one `target` hands to a caller that calls it at `line` (`delegated`: a `&mut self`-style call).
/// `"std::fs::open +3 more"` -> (`"std::fs::open"`, 3); labels without a suffix -> (label, 0).
fn split_more(label: &str) -> (&str, usize) {
    label
        .rsplit_once(" +")
        .and_then(|(base, tail)| {
            let count = tail.strip_suffix(" more")?.parse().ok()?;
            Some((base, count))
        })
        .unwrap_or((label, 0))
}

/// `delegated` is the caller's wording when the call hands it the caller's own state.
fn exported_by(
    target: EffectOwner<'_>,
    theirs: &[Effect],
    line: usize,
    delegated: Option<Wording>,
) -> Vec<Effect> {
    let via = Some(target.name.to_owned());

    // One effect per kind: a callee that opens twenty files is one unit of IO for its
    // caller, otherwise orchestrators would score by how deep the call tree is.
    let mut by_kind: BTreeMap<EffectKind, Vec<&Effect>> = BTreeMap::new();
    for effect in theirs.iter().filter(|e| outward(e.kind)) {
        by_kind.entry(effect.kind).or_default().push(effect);
    }
    let mut out: Vec<Effect> = by_kind
        .into_iter()
        .map(|(kind, group)| {
            let (base, _) = split_more(&group[0].label);
            let total: usize = group.iter().map(|e| 1 + split_more(&e.label).1).sum();
            let label = match total - 1 {
                0 => base.to_string(),
                more => format!("{base} +{more} more"),
            };
            Effect {
                kind,
                label,
                line,
                via: via.clone(),
            }
        })
        .collect();
    let writes = theirs.iter().any(|e| e.kind == EffectKind::Mutation);
    if let Some(wording) = delegated.filter(|_| writes) {
        out.push(Effect {
            kind: EffectKind::Mutation,
            label: wording.text(Message::DelegatedMutation).into(),
            line,
            via,
        });
    }
    out
}

/// What a call hands to its caller: the effects every possible target exports.
fn exported<F: EffectInput>(
    inputs: &Inputs<'_, F>,
    caller: EffectOwner<'_>,
    callee: &Callee,
    current: &[Vec<Effect>],
) -> Vec<Effect> {
    let delegated = caller
        .mutations
        .iter()
        .any(|m| m.delegated && m.line == callee.line)
        .then_some(caller.wording);
    let mut per_target = callee.targets.iter().map(|&t| {
        if inputs.boundary[t] {
            return Vec::new();
        }
        exported_by(
            inputs.facts[t].effect_owner(),
            &current[t],
            callee.line,
            delegated,
        )
    });
    let first = per_target.next().unwrap_or_default();
    let rest: Vec<Vec<Effect>> = per_target.collect();

    first
        .into_iter()
        .filter(|e| {
            rest.iter().all(|other| {
                other
                    .iter()
                    .any(|o| (o.kind, &o.label) == (e.kind, &e.label))
            })
        })
        .collect()
}

/// Everything propagation reads. `direct[i]` and `boundary[i]` belong to `facts[i]`.
pub struct Inputs<'a, F = FnFacts> {
    pub facts: &'a [F],
    pub graph: &'a Graph,
    pub direct: &'a [Vec<Effect>],
    pub boundary: &'a [bool],
}

/// One synchronous round for `facts[index]`: its direct effects plus what its callees export.
fn round<F: EffectInput>(
    inputs: &Inputs<'_, F>,
    index: usize,
    current: &[Vec<Effect>],
) -> Vec<Effect> {
    let direct = &inputs.direct[index];
    let mut out = direct.clone();
    let mut seen: BTreeSet<(EffectKind, String)> =
        direct.iter().map(|e| (e.kind, e.label.clone())).collect();
    let inherited = inputs.graph.callees[index]
        .iter()
        .flat_map(|callee| exported(inputs, inputs.facts[index].effect_owner(), callee, current));

    for effect in inherited {
        if seen.insert((effect.kind, effect.label.clone())) {
            out.push(effect);
        }
    }
    out
}

/// Direct effects plus effects inherited up to `depth` hops.
pub fn propagate<F: EffectInput>(inputs: &Inputs<'_, F>, depth: usize) -> Vec<Vec<Effect>> {
    let mut current = inputs.direct.to_vec();
    for _ in 0..depth {
        let next: Vec<Vec<Effect>> = (0..inputs.facts.len())
            .map(|i| round(inputs, i, &current))
            .collect();
        if next == current {
            break;
        }
        current = next;
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::{Edge, MutationEvent, sample};

    fn edge(callee: &str, line: usize) -> Edge {
        Edge {
            callee: callee.into(),
            line,
            dynamic: false,
            required: false,
            args: vec![],
        }
    }

    fn required(callee: &str, line: usize) -> Edge {
        Edge {
            required: true,
            ..edge(callee, line)
        }
    }

    fn unknown(label: &str) -> Effect {
        Effect {
            kind: EffectKind::Unknown,
            label: label.into(),
            line: 5,
            via: None,
        }
    }

    #[test]
    fn a_required_call_with_no_implementation_is_unknown_once_per_callee() {
        let mut caller = sample("caller");
        caller.edges = vec![
            required("krate::Read::read", 5),
            required("krate::Read::read", 9),
        ];
        let graph = build(&[caller]);
        let mut direct = vec![vec![]];

        graph.add_open_calls(&mut direct);

        assert_eq!(direct, [vec![unknown("krate::Read::read")]]);
    }

    #[test]
    fn a_required_call_with_an_implementation_is_not_open() {
        let mut caller = sample("caller");
        caller.edges = vec![required("krate::Read::read", 5)];
        let mut implementation = sample("implementation");
        implementation.implements = Some("krate::Read::read".into());

        let graph = build(&[caller, implementation]);

        assert_eq!(graph.open, [vec![], vec![]]);
        assert_eq!(graph.callees[0][0].targets, [1]);
    }

    #[test]
    fn a_required_call_that_only_reaches_its_caller_is_not_open() {
        let mut implementation = sample("implementation");
        implementation.implements = Some("krate::Read::read".into());
        implementation.edges = vec![required("krate::Read::read", 5)];

        let graph = build(&[implementation]);

        assert_eq!(graph.open, [vec![]]);
        assert_eq!(graph.callees, [vec![]]);
    }

    #[test]
    fn an_open_call_the_callers_own_events_name_adds_nothing() {
        let mut caller = sample("caller");
        caller.edges = vec![required("krate::Read::read", 5)];
        let graph = build(&[caller]);
        let mut direct = vec![vec![unknown("krate::Read::read")]];

        graph.add_open_calls(&mut direct);

        assert_eq!(direct, [vec![unknown("krate::Read::read")]]);
    }

    #[test]
    fn many_open_calls_keep_the_first_line_and_existing_effects() {
        let calls = ["z", "a", "a", "b", "z", "c", "b", "a", "d", "c"];
        let open = calls
            .iter()
            .enumerate()
            .map(|(line, label)| OpenCall {
                line,
                callee: (*label).into(),
            })
            .collect();
        let graph = Graph {
            open: vec![open],
            ..Graph::default()
        };
        let mut direct = [vec![unknown("b")]];
        graph.add_open_calls(&mut direct);
        graph.add_open_calls(&mut direct);
        let actual: Vec<_> = direct[0]
            .iter()
            .map(|e| (e.label.as_str(), e.line))
            .collect();
        assert_eq!(actual, [("b", 5), ("z", 0), ("a", 1), ("c", 5), ("d", 8)]);
    }

    #[test]
    fn an_ordinary_call_with_no_target_is_not_open() {
        let mut caller = sample("caller");
        caller.edges = vec![edge("krate::missing", 5)];

        assert_eq!(build(&[caller]).open, [vec![]]);
    }

    fn io(line: usize) -> Effect {
        Effect {
            kind: EffectKind::Io,
            label: "std::fs::write".into(),
            line,
            via: None,
        }
    }

    /// `a -> b -> c`, where only `c` does IO.
    fn chain() -> (Vec<FnFacts>, Vec<Vec<Effect>>) {
        let (mut a, mut b, c) = (sample("a"), sample("b"), sample("c"));
        a.edges = vec![edge("krate::b", 5)];
        b.edges = vec![edge("krate::c", 7)];
        (vec![a, b, c], vec![vec![], vec![], vec![io(2)]])
    }

    fn run(
        facts: &[FnFacts],
        direct: &[Vec<Effect>],
        boundary: &[bool],
        depth: usize,
    ) -> Vec<Vec<Effect>> {
        let graph = build(facts);
        let owners: Vec<_> = facts.iter().map(EffectInput::effect_owner).collect();
        let borrowed_graph = build_resolved(&owners, |_, edge| {
            facts
                .iter()
                .enumerate()
                .filter_map(|(index, facts)| {
                    (facts.id == edge.callee || facts.implements.as_ref() == Some(&edge.callee))
                        .then_some(index)
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(borrowed_graph, graph);
        let expected = propagate(
            &Inputs {
                facts,
                graph: &graph,
                direct,
                boundary,
            },
            depth,
        );
        let borrowed = propagate(
            &Inputs {
                facts: &owners,
                graph: &borrowed_graph,
                direct,
                boundary,
            },
            depth,
        );
        assert_eq!(borrowed, expected);
        borrowed
    }

    #[test]
    fn source_independent_owners_reuse_resolved_targets_and_propagation() {
        let edges = [edge("generated", 7)];
        let owners = [
            EffectOwner {
                name: "caller",
                mutations: &[],
                edges: &edges,
                wording: Wording::of("rust"),
            },
            EffectOwner {
                name: "generated",
                mutations: &[],
                edges: &[],
                wording: Wording::of("rust"),
            },
        ];
        let graph = build_resolved(&owners, |_, edge| (edge.callee == "generated").then_some(1));
        let direct = [vec![], vec![io(3)]];
        let effects = propagate(
            &Inputs {
                facts: &owners,
                graph: &graph,
                direct: &direct,
                boundary: &[false; 2],
            },
            1,
        );
        assert_eq!(
            effects[0],
            [Effect {
                line: 7,
                via: Some("generated".into()),
                ..io(3)
            }]
        );
    }

    #[test]
    fn effects_travel_up_to_depth_hops() {
        let (facts, direct) = chain();
        let none = [false; 3];
        assert!(run(&facts, &direct, &none, 0)[1].is_empty());
        let one = run(&facts, &direct, &none, 1);
        assert_eq!(one[1][0].via.as_deref(), Some("c"));
        assert!(one[0].is_empty(), "two hops away needs depth 2");
        let two = run(&facts, &direct, &none, 2);
        assert_eq!(two[0][0].via.as_deref(), Some("b"));
        assert_eq!(two[0][0].line, 5, "inherited effects sit at the call site");
    }

    #[test]
    fn boundaries_absorb_effects() {
        let (facts, direct) = chain();
        let out = run(&facts, &direct, &[false, false, true], 3);
        assert!(out[1].is_empty() && out[0].is_empty());
    }

    #[test]
    fn cycles_terminate_and_share_effects() {
        let (mut a, mut b) = (sample("a"), sample("b"));
        a.edges = vec![edge("krate::b", 1)];
        b.edges = vec![edge("krate::a", 1)];
        let direct = vec![vec![], vec![io(1)]];
        let out = run(&[a, b], &direct, &[false; 2], 10);
        assert_eq!(out[0].len(), 1);
        assert_eq!(
            out[1].len(),
            1,
            "own io is not double counted via the cycle"
        );
    }

    #[test]
    fn trait_calls_inherit_only_what_every_impl_does() {
        let (mut caller, mut one, mut two) = (sample("caller"), sample("one"), sample("two"));
        caller.edges = vec![edge("krate::Shape::area", 3)];
        one.implements = Some("krate::Shape::area".into());
        two.implements = Some("krate::Shape::area".into());
        let direct = vec![vec![], vec![io(1)], vec![]];
        let facts = [caller, one, two];
        let graph = build(&facts);
        assert_eq!(graph.callees[0].len(), 1);
        assert_eq!(graph.callees[0][0].targets.len(), 2);
        // Only one impl does IO, so a caller that can't know which runs inherits nothing.
        assert!(run(&facts, &direct, &[false; 3], 1)[0].is_empty());
        // When every impl does the same IO, it is inherited.
        let all = vec![vec![], vec![io(1)], vec![io(1)]];
        assert_eq!(run(&facts, &all, &[false; 3], 1)[0].len(), 1);
    }

    #[test]
    fn unsafe_and_unknown_stay_local() {
        let (mut a, b) = (sample("a"), sample("b"));
        a.edges = vec![edge("krate::b", 1)];
        let local = |kind| Effect {
            kind,
            label: "x".into(),
            line: 1,
            via: None,
        };
        let direct = vec![
            vec![],
            vec![local(EffectKind::Unsafe), local(EffectKind::Unknown)],
        ];
        assert!(run(&[a, b], &direct, &[false; 2], 3)[0].is_empty());
    }

    fn write(line: usize, delegated: bool) -> MutationEvent {
        MutationEvent {
            origin: crate::facts::MutationOrigin::Source,
            root: "self".into(),
            field_path: String::new(),
            line,
            escapes: !delegated,
            delegated,
        }
    }

    #[test]
    fn delegated_mutation_is_inherited_only_when_callee_writes() {
        for origin in [
            crate::facts::MutationOrigin::Source,
            crate::facts::MutationOrigin::ForDesugaring,
        ] {
            let (mut a, mut b, c) = (sample("a"), sample("b"), sample("c"));
            a.edges = vec![edge("krate::b", 4), edge("krate::c", 5)];
            a.mutations = vec![write(4, true), write(5, true)];
            for event in &mut a.mutations {
                event.origin = origin;
            }
            b.mutations = vec![write(9, false)];
            let mutation = Effect {
                kind: EffectKind::Mutation,
                label: "self".into(),
                line: 9,
                via: None,
            };
            let direct = vec![vec![], vec![mutation], vec![]];
            let out = run(&[a, b, c], &direct, &[false; 3], 1);
            assert_eq!(out[0].len(), 1, "only the call to `b` brings a write");
            assert_eq!(out[0][0].line, 4);
        }
    }

    #[test]
    fn a_delegated_write_is_named_in_the_callers_terms() {
        let (mut caller, mut callee) = (sample("caller"), sample("callee"));
        caller.edges = vec![edge("krate::callee", 4)];
        caller.mutations = vec![write(4, true)];
        callee.mutations = vec![write(9, false)];
        let mutation = Effect {
            kind: EffectKind::Mutation,
            label: "self".into(),
            line: 9,
            via: None,
        };
        let direct = vec![vec![], vec![mutation]];
        for (wording, label) in [
            (Wording::of("rust"), "&mut state"),
            (Wording::of("cxx"), "state through a non-const reference"),
        ] {
            caller.wording = wording;
            let facts = [caller.clone(), callee.clone()];
            let out = run(&facts, &direct, &[false; 2], 1);
            assert_eq!(out[0][0].label, label);
        }
    }

    #[test]
    fn a_callee_exports_one_effect_per_kind() {
        let (mut a, b) = (sample("a"), sample("b"));
        a.edges = vec![edge("krate::b", 3)];
        let open = |label: &str| Effect {
            label: label.into(),
            ..io(1)
        };
        let direct = vec![
            vec![],
            vec![
                open("std::fs::open"),
                open("std::fs::read"),
                open("std::fs::write"),
            ],
        ];
        let out = run(&[a, b], &direct, &[false; 2], 1);
        assert_eq!(out[0].len(), 1, "three io effects collapse to one");
        assert_eq!(out[0][0].label, "std::fs::open +2 more");
    }

    #[test]
    fn collapsed_labels_accumulate_counts_across_hops() {
        assert_eq!(split_more("a::b +3 more"), ("a::b", 3));
        assert_eq!(split_more("a::b"), ("a::b", 0));
        let (mut a, mut b, c) = (sample("a"), sample("b"), sample("c"));
        a.edges = vec![edge("krate::b", 1)];
        b.edges = vec![edge("krate::c", 2)];
        let open = |label: &str| Effect {
            label: label.into(),
            ..io(1)
        };
        let direct = vec![
            vec![],
            vec![open("x::read")],
            vec![open("x::open"), open("x::stat")],
        ];
        let out = run(&[a, b, c], &direct, &[false; 3], 2);
        // b: own read + inherited "open +1 more" (distinct labels, both kept).
        assert_eq!(out[1].len(), 2);
        // a: b's two io effects collapse to one: 1 + (1 + 1) = 3 total -> "+2 more".
        assert_eq!(out[0][0].label, "x::read +2 more");
    }
}
