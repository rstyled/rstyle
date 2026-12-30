//! Per-function and per-unit indexes, with the tree checks the derivations rely on.

use super::model::{
    Definition, DefinitionKind, Dispatch, FileSpan, Function, Node, NodeKind, Origin, Producer,
    Ref, RefStatus, Spread, Symbol, TargetKind, Type, TypeKind, Unit,
};
use crate::runtime_bounds::contracts::{
    Contracts, FlowProfile, Profiles, PureExpressions, ResourceProfile, ScalarProfile,
};
use crate::wording::Wording;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Unit tables by ID.
pub struct Tables<'a> {
    definitions: BTreeMap<&'a str, &'a Definition>,
    types: BTreeMap<&'a str, &'a Type>,
    values: BTreeMap<&'a str, Option<&'a super::model::Value>>,
    unbounded_integers: bool,
    /// The target's data layout as the producer states it.
    data_layout: Option<&'a str>,
    wording: Wording,
    /// The unit's language, the namespace of its contracts.
    language: &'a str,
    flow_profile: Option<&'a FlowProfile>,
    resource_profile: Option<&'a ResourceProfile>,
    scalar_profile: Option<&'a ScalarProfile>,
    pure_expressions: Option<&'a PureExpressions>,
    storage_profile: Option<&'a super::storage::Profile>,
    targets_profile: Option<&'a super::targets::Profile>,
    projection_profile: Option<&'a super::flow::ProjectionProfile>,
    extensions: Option<&'a serde_json::Map<String, serde_json::Value>>,
    functions: BTreeMap<&'a str, Option<&'a Function>>,
}

impl<'a> Tables<'a> {
    /// An isolated unit has no producer identity. Keep only generic graph facts.
    pub fn new(unit: &'a Unit) -> Result<Self, String> {
        Self::index_unit(unit, Profiles::default())
    }

    pub fn for_producer(unit: &'a Unit, producer: &Producer) -> Result<Self, String> {
        Self::index_unit(
            unit,
            Contracts::embedded().profiles(&unit.language.name, producer),
        )
    }

    /// Isolate a transfer function with the test's explicitly supplied profiles.
    #[cfg(test)]
    pub(crate) fn with_contracts(unit: &'a Unit, contracts: &'a Contracts) -> Result<Self, String> {
        Self::index_unit(
            unit,
            Profiles {
                scalar: contracts.scalar(&unit.language.name),
                pure_expressions: contracts.pure_expressions(&unit.language.name),
                flow: contracts.flow(&unit.language.name),
                resources: contracts.resources(&unit.language.name),
                storage: contracts.storage(&unit.language.name),
                targets: contracts.targets(&unit.language.name),
                projected_flow: contracts.projected_flow(&unit.language.name),
            },
        )
    }

    fn index_unit(unit: &'a Unit, profiles: Profiles<'a>) -> Result<Self, String> {
        let mut functions = BTreeMap::new();
        for function in unit.functions.as_deref().unwrap_or_default() {
            // More than one body for a definition (e.g. specialization) is ambiguous.
            functions
                .entry(function.definition.as_str())
                .and_modify(|slot| *slot = None)
                .or_insert(Some(function));
        }
        let mut values = BTreeMap::new();
        for value in &unit.values {
            if let Some(id) = value.definition.as_deref() {
                values
                    .entry(id)
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(value));
            }
        }
        Ok(Self {
            values,
            definitions: index("definition", &unit.definitions, |d| &d.id)?,
            types: index("type", &unit.types, |t| &t.id)?,
            unbounded_integers: unit.semantics.integer_overflow == "unbounded",
            data_layout: unit.target.data_layout.as_deref(),
            wording: Wording::of(&unit.language.name),
            language: &unit.language.name,
            flow_profile: profiles.flow,
            resource_profile: profiles.resources,
            scalar_profile: profiles.scalar,
            pure_expressions: profiles.pure_expressions,
            storage_profile: profiles.storage,
            targets_profile: profiles.targets,
            projection_profile: profiles.projected_flow,
            extensions: unit.extensions.as_ref(),
            functions,
        })
    }

    /// The unit's language, such as `cxx`, which keys its contracts.
    pub fn language(&self) -> &'a str {
        self.language
    }

    pub(crate) fn flow_profile(&self) -> Option<&'a FlowProfile> {
        self.flow_profile
    }

    pub(crate) fn resource_profile(&self) -> Option<&'a ResourceProfile> {
        self.resource_profile
    }

    pub(crate) fn scalar_profile(&self) -> Option<&'a ScalarProfile> {
        self.scalar_profile
    }

    pub(crate) fn pure_expressions(&self) -> Option<&'a PureExpressions> {
        self.pure_expressions
    }

    pub(crate) fn storage_profile(&self) -> Option<&'a super::storage::Profile> {
        self.storage_profile
    }

    pub(crate) fn targets_profile(&self) -> Option<&'a super::targets::Profile> {
        self.targets_profile
    }

    /// Which projections the producer records as disjoint parts of their base, if any.
    pub(crate) fn projection_profile(&self) -> Option<&'a super::flow::ProjectionProfile> {
        self.projection_profile
    }

    /// Only an unambiguous declaration fact can supply a constant at its uses.
    pub(crate) fn constant(&self, id: &str, ty: &str) -> Option<&'a super::model::Literal> {
        let value = (*self.values.get(id)?)?;
        if value.node.is_some()
            || value.ty.as_deref()? != ty
            || self.definition(id).ok()?.kind != DefinitionKind::Constant
        {
            return None;
        }
        Some(&value.value)
    }

    /// The unique body of a resolved definition in this unit.
    pub fn function(&self, id: &str) -> Option<&'a Function> {
        *self.functions.get(id)?
    }

    /// An ID can survive an unresolved call or name a different kind of entity.
    pub(super) fn resolved_function(
        &self,
        reference: &Ref,
        dispatch: Dispatch,
    ) -> Option<&'a Definition> {
        let target = reference.target.as_ref()?;
        if reference.status != RefStatus::Resolved
            || reference.dispatch != Some(dispatch)
            || target.kind != TargetKind::Definition
        {
            return None;
        }
        let def = self.named_definition(target.id.as_deref())?;
        (def.kind == DefinitionKind::Function).then_some(def)
    }

    pub(super) fn static_callee(&self, reference: &Ref) -> Option<&'a Function> {
        self.function(&self.resolved_function(reference, Dispatch::Static)?.id)
    }

    pub(super) fn builtin_operation(&self, reference: &Ref) -> Option<&'a str> {
        let def = self.resolved_function(reference, Dispatch::Builtin)?;
        def.operation.as_deref().filter(|_| def.standard)
    }

    /// Only opaque types can acquire a channel interpretation from a frontend.
    pub(super) fn channel_type(&self, key: &str, ty: &Type) -> Option<(&'a str, &'a Type)> {
        if ty.kind != TypeKind::Opaque {
            return None;
        }
        let row = self.extension(key)?.get(&ty.id)?;
        let direction = row.get("direction")?.as_str()?;
        let element = self.ty(row.get("element")?.as_str()?).ok()?;
        Some((direction, element))
    }

    /// A registered, namespaced unit fact, if this producer emitted it.
    pub fn extension(&self, key: &str) -> Option<&'a serde_json::Value> {
        self.extensions?.get(key)
    }

    /// The terms the unit's messages use.
    pub fn wording(&self) -> Wording {
        self.wording
    }

    /// Whether the unit's integers have no width, so an integer type needs no `bits`.
    pub(crate) fn data_layout(&self) -> Option<&'a str> {
        self.data_layout
    }

    pub fn unbounded_integers(&self) -> bool {
        self.unbounded_integers
    }

    pub fn definition(&self, id: &str) -> Result<&'a Definition, String> {
        lookup(&self.definitions, id, || format!("Unknown definition {id}"))
    }

    /// The definition something optionally names, when it names one the unit holds.
    pub fn named_definition(&self, id: Option<&str>) -> Option<&'a Definition> {
        self.definition(id?).ok()
    }

    /// A member of an interface (Rust trait) rather than of an implementation.
    pub fn interface_member(&self, definition: &Definition) -> bool {
        self.named_definition(definition.owner.as_deref())
            .is_some_and(|owner| owner.kind == DefinitionKind::Trait)
    }

    /// Interpret only constants explicitly registered by this producer's scalar contract.
    pub fn boolean_constant(&self, def: &Definition) -> Option<bool> {
        let profile = self.scalar_profile()?;
        if !def.standard || def.kind != DefinitionKind::Constant {
            return None;
        }
        let op = def.operation.as_deref()?;
        if op == profile.true_constant {
            return Some(true);
        }
        (op == profile.false_constant).then_some(false)
    }

    /// A producer-registered null constant, distinct from a same-named local.
    pub fn nil_constant(&self, def: &Definition) -> bool {
        def.standard
            && def.kind == DefinitionKind::Constant
            && self
                .scalar_profile()
                .is_some_and(|profile| def.operation.as_deref() == Some(profile.nil.as_str()))
    }

    pub fn ty(&self, id: &str) -> Result<&'a Type, String> {
        lookup(&self.types, id, || format!("Unknown type {id}"))
    }

    /// Checks the type's own destructor declaration; owned members need separate checks.
    /// Records and sums require a resolved nominal type declaration.
    pub fn no_own_destructor(&self, ty: &Type) -> bool {
        if ty.definition.is_none() {
            return !matches!(ty.kind, TypeKind::Record | TypeKind::Sum);
        }
        self.type_without_destructor(ty).is_some()
    }

    /// Retain the checked owner for callers that also need its members or identity.
    pub(super) fn type_without_destructor(&self, ty: &Type) -> Option<&'a Definition> {
        let definition = self.definition(ty.definition.as_deref()?).ok()?;
        (definition.kind == DefinitionKind::Type && !definition.destructor).then_some(definition)
    }
}

/// A record by ID, or the error `missing` describes.
pub fn lookup<V: Copy>(
    table: &BTreeMap<&str, V>,
    id: &str,
    missing: impl FnOnce() -> String,
) -> Result<V, String> {
    table.get(id).copied().ok_or_else(missing)
}

fn index<'a, T>(
    kind: &str,
    records: &'a [T],
    id: impl Fn(&'a T) -> &'a String,
) -> Result<BTreeMap<&'a str, &'a T>, String> {
    let mut table = BTreeMap::new();
    for record in records {
        if table.insert(id(record).as_str(), record).is_some() {
            return Err(format!("Duplicate {kind} ID {}", id(record)));
        }
    }
    Ok(table)
}

/// One of a call's arguments: the node written, the node holding what it passes, and the
/// parameter it binds to.
#[derive(Clone, Copy, Debug)]
pub struct Argument<'a> {
    pub node: &'a Node,
    pub value: &'a Node,
    /// What a positional argument for its parameter would be numbered, as a call's arguments
    /// are: a receiver is 0. None where the frontend can't know, as for a spread.
    pub position: Option<usize>,
    pub parameter: Option<&'a str>,
}

/// How the argument at `at` of a call unpacks into its parameters, as its reference binds it.
pub(super) fn spread_of(reference: &Ref, at: usize) -> Option<Spread> {
    reference.arguments.as_ref()?.get(at)?.spread
}

/// Whether no argument of a call but the one at `at` passes values by position. A receiver
/// doesn't, nor does a keyword, which holds what it passes, or an argument that unpacks a mapping.
pub(super) fn passes_alone(reference: &Ref, arguments: &[Argument<'_>], at: usize) -> bool {
    let receiver = matches!(
        reference.dispatch,
        Some(Dispatch::Method | Dispatch::Dynamic)
    );
    let positional = |(other, argument): (usize, &Argument<'_>)| {
        let named = argument.value.id != argument.node.id;
        other != at && !named && spread_of(reference, other) != Some(Spread::Mapping)
    };
    !arguments
        .iter()
        .enumerate()
        .skip(usize::from(receiver))
        .any(positional)
}

/// Each node's parent, by the node's ID.
pub(super) fn parents(function: &Function) -> HashMap<&str, &Node> {
    let nodes = function.nodes.iter();
    nodes
        .flat_map(|node| {
            node.children
                .iter()
                .map(move |child| (child.as_str(), node))
        })
        .collect()
}

/// One function body: its nodes form a tree under the root.
pub struct Body<'a> {
    pub function: &'a Function,
    nodes: BTreeMap<&'a str, &'a Node>,
    symbols: BTreeMap<&'a str, &'a Symbol>,
    refs: BTreeMap<&'a str, &'a Ref>,
}

impl<'a> Body<'a> {
    pub fn new(function: &'a Function) -> Result<Self, String> {
        let body = Self {
            function,
            nodes: index("node", &function.nodes, |n| &n.id)?,
            symbols: index("symbol", &function.symbols, |s| &s.id)?,
            refs: index("ref", &function.refs, |r| &r.node)?,
        };
        body.check_tree()?;
        Ok(body)
    }

    fn check_tree(&self) -> Result<(), String> {
        let mut parented = BTreeSet::new();
        for node in self.nodes.values() {
            for child in &node.children {
                self.node(child)?;
                if !parented.insert(child.as_str()) {
                    return Err(format!("Node {child} has two parents"));
                }
            }
        }
        if parented.contains(self.function.root.as_str()) {
            return Err(format!("Function {}: root has a parent", self.function.id));
        }
        self.node(&self.function.root).map(|_| ())
    }

    pub fn node(&self, id: &str) -> Result<&'a Node, String> {
        let unknown = || format!("Function {}: unknown node {id}", self.function.id);
        lookup(&self.nodes, id, unknown)
    }

    pub fn symbol(&self, id: &str) -> Result<&'a Symbol, String> {
        let unknown = || format!("Function {}: unknown symbol {id}", self.function.id);
        lookup(&self.symbols, id, unknown)
    }

    pub fn reference(&self, node: &str) -> Option<&'a Ref> {
        self.refs.get(node).copied()
    }

    pub fn root(&self) -> Result<&'a Node, String> {
        self.node(&self.function.root)
    }

    pub fn children(&self, node: &Node) -> Result<Vec<&'a Node>, String> {
        node.children.iter().map(|child| self.node(child)).collect()
    }

    pub fn child(&self, node: &Node, index: usize) -> Result<&'a Node, String> {
        let id = node
            .children
            .get(index)
            .ok_or_else(|| format!("Node {} has no child {index}", node.id))?;
        self.node(id)
    }

    /// A call's arguments, from its receiver when its dispatch is `method` or `dynamic` and
    /// otherwise after its callee. Where its reference binds them, each is numbered by the
    /// parameter it binds to, and otherwise by where it's written.
    pub fn arguments(&self, call: &Node) -> Result<Vec<Argument<'a>>, String> {
        let reference = self.reference(&call.id);
        let dispatch = reference.and_then(|it| it.dispatch);
        let receiver = matches!(dispatch, Some(Dispatch::Method | Dispatch::Dynamic));
        let written = self
            .children(call)?
            .into_iter()
            .skip(usize::from(!receiver));
        let Some(bindings) = reference.and_then(|it| it.arguments.as_ref()) else {
            let positional = written.enumerate().map(|(at, node)| Argument {
                node,
                value: node,
                position: Some(at),
                parameter: None,
            });
            return Ok(positional.collect());
        };

        let written: Vec<&Node> = written.collect();
        if written.len() != bindings.len() {
            let (bound, has) = (bindings.len(), written.len());
            return Err(format!(
                "Call {}: binds {bound} arguments, and has {has}",
                call.id
            ));
        }
        let bound = written.into_iter().zip(bindings);
        bound
            .map(|(node, binding)| {
                let value = match binding.value.as_deref() {
                    None => node,
                    Some(id) if node.children.iter().any(|child| child == id) => self.node(id)?,
                    Some(id) => {
                        let at = &call.id;
                        return Err(format!("Call {at}: {id} isn't a child of its argument"));
                    }
                };
                Ok(Argument {
                    node,
                    value,
                    position: binding.position,
                    parameter: binding.parameter.as_deref(),
                })
            })
            .collect()
    }

    /// An assignment whose target a destructuring rebuilt from its pattern.
    pub fn destructures(&self, assignment: &Node) -> Result<bool, String> {
        let target = self.child(assignment, 0)?;
        Ok(matches!(
            target.kind,
            NodeKind::Tuple
                | NodeKind::Array
                | NodeKind::RecordConstruction
                | NodeKind::PatternWildcard
        ))
    }

    /// The places a destructuring target names, left to right.
    pub fn places(&self, target: &'a Node) -> Result<Vec<&'a Node>, String> {
        let mut found = Vec::new();
        self.collect_places(target, &mut found)?;
        Ok(found)
    }

    fn collect_places(&self, target: &'a Node, found: &mut Vec<&'a Node>) -> Result<(), String> {
        match target.kind {
            NodeKind::Tuple | NodeKind::Array | NodeKind::RecordConstruction => {
                for part in self.children(target)? {
                    self.collect_places(part, found)?;
                }
            }
            NodeKind::PatternWildcard => {}
            _ => found.push(target),
        }
        Ok(())
    }

    /// Children that are source nodes or synthetic wrappers of one (the profile's child order).
    pub fn source_children(&self, node: &Node) -> Result<Vec<&'a Node>, String> {
        let mut sources = Vec::new();
        for child in self.children(node)? {
            if self.has_source(child)? {
                sources.push(child);
            }
        }
        Ok(sources)
    }

    pub fn has_source(&self, node: &Node) -> Result<bool, String> {
        if !node.synthetic {
            return Ok(true);
        }
        let mut pending = self.children(node)?;
        let mut seen = BTreeSet::new();
        while let Some(child) = pending.pop() {
            if !seen.insert(child.id.as_str()) {
                return Err(format!("Repeated synthetic subtree at {}", child.id));
            }
            if !child.synthetic {
                return Ok(true);
            }
            pending.extend(self.children(child)?);
        }
        Ok(false)
    }

    /// Scope calls without source children run on the way out. A wrapper around
    /// a source expression still occupies that expression's operand position.
    pub fn return_operand(&self, child: &Node) -> Result<bool, String> {
        Ok(!scope_end(child) || self.has_source(child)?)
    }
}

/// What the language runs as a scope ends, such as a destructor, wherever the scope was written.
pub fn scope_end(node: &Node) -> bool {
    node.synthetic
        && node.provenance.origin == Origin::Desugaring
        && node.provenance.construct.as_deref() == Some("scope")
}

/// Macro-expanded or desugared: code the developer did not write at this node.
pub fn generated(node: &Node) -> bool {
    matches!(
        node.provenance.origin,
        Origin::MacroExpansion | Origin::Desugaring
    )
}

/// Where a node is reported: its own span, or its call site when generated or spanless.
pub fn anchor(node: &Node) -> Result<&FileSpan, String> {
    let call_site = node.provenance.call_site.as_ref();
    let own = node.span.as_ref();
    let chosen = if generated(node) {
        call_site.or(own)
    } else {
        own.or(call_site)
    };
    chosen.ok_or_else(|| format!("Node {} has neither a span nor a call site", node.id))
}

/// The line of a node's location.
pub fn line(sources: &super::source::Sources<'_>, node: &Node) -> Result<usize, String> {
    Ok(sources.location(anchor(node)?)?.0)
}

pub fn is_kind(node: &Node, kinds: &[NodeKind]) -> bool {
    kinds.contains(&node.kind)
}
