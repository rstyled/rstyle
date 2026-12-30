//! A destructured argument can supply several definitions at entry, including a
//! name overwritten before its first read. Match each to the producer's field
//! positions, then query the same reaching solution used for data dependence.
//! Types check each step but cannot distinguish two fields of the same type.
//! Omit the entire group if any parameter or binding is unaccounted for.

#[cfg(test)]
mod tests;

use super::super::model::{Function, Parameter, TypeKind};
use super::super::tree::{Body, Tables};
use super::{DataEdge, Flow, Reaching, Vertex};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The extension and field on the function root that describe argument parts
/// by parameter pattern ID.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observed {
    pub extension: String,
    pub parts: String,
    /// Name of an argument placeholder with no binding of its own.
    pub anonymous: String,
}

/// The definition of one argument binding and the operations it can reach.
/// Reads and overwrites are in graph traversal order. They can be alternatives.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParameterEntry {
    pub position: usize,
    /// Zero-based tuple and record field positions. Empty for the whole argument.
    pub path: Vec<u32>,
    /// The flow's entry, where the binding takes its value.
    pub definition: String,
    /// The first operation, reached with that definition in effect.
    pub before: String,
    pub reads: Vec<String>,
    pub overwritten: Vec<String>,
}

type Entries = BTreeMap<String, ParameterEntry>;

pub(super) fn derive(
    (function, flow): (&Function, &Flow<'_>),
    tables: &Tables<'_>,
    inputs: Option<(&Reaching<'_>, &[DataEdge])>,
    reasons: &[String],
) -> Entries {
    let profile = tables
        .projection_profile()
        .and_then(|p| p.parameter_parts.as_ref());
    let Some((reaching, data)) = inputs.filter(|_| reasons.is_empty() && flow.closure.is_none())
    else {
        return Entries::new();
    };
    let Some((p, rows)) = profile.and_then(|p| Some((p, p.rows(function)?))) else {
        return Entries::new();
    };
    if function.nodes.iter().any(super::capture_sources::uncertain) {
        return Entries::new();
    }
    let built = Context::new((function, flow), tables, reaching);
    let entries = built.and_then(|c| c.entries(rows, data, &p.anonymous));
    entries.unwrap_or_default()
}

impl Observed {
    fn rows<'f>(&self, function: &'f Function) -> Option<&'f serde_json::Map<String, Value>> {
        let observations = function.extensions.as_ref()?.get(&self.extension)?;
        let row = observations.get(&function.root)?;
        row.get(&self.parts)?.as_object()
    }
}

struct Context<'a, 'f> {
    body: Body<'f>,
    flow: &'a Flow<'f>,
    tables: &'a Tables<'a>,
    reaching: &'a Reaching<'f>,
    definitions: BTreeMap<&'f str, usize>,
    first: Vertex,
}

impl<'a, 'f> Context<'a, 'f> {
    fn new(
        (function, flow): (&'f Function, &'a Flow<'f>),
        tables: &'a Tables<'a>,
        reaching: &'a Reaching<'f>,
    ) -> Option<Self> {
        let [first] = flow.forward.successors[flow.entry][..] else {
            return None;
        };
        let body = Body::new(function).ok()?;
        body.node(flow.id(first)).ok()?;
        super::operation(flow, first).then_some(())?;
        let initial = reaching.definitions.iter().enumerate();
        let definitions = initial
            .filter(|(_, d)| d.vertex == flow.entry)
            .map(|(i, d)| (d.symbol, i))
            .collect();
        Some(Self {
            body,
            flow,
            tables,
            reaching,
            definitions,
            first,
        })
    }

    fn entries(
        &self,
        rows: &serde_json::Map<String, Value>,
        data: &[DataEdge],
        anonymous: &str,
    ) -> Option<Entries> {
        let parameters = &self.body.function.signature.parameters;
        (rows.len() == parameters.len()).then_some(())?;
        let mut patterns = BTreeSet::new();
        let mut entries = Entries::new();
        for (position, param) in parameters.iter().enumerate() {
            let key = param.pattern.as_ref()?;
            (position == param.position && patterns.insert(key) && !key.is_empty()).then_some(())?;
            let parts = rows.get(key)?.as_array()?;
            self.parameter(param, parts, &mut entries)?;
        }
        self.ownership(&entries, anonymous)?;
        self.uses(&mut entries, data);
        Some(entries)
    }

    /// A whole argument can itself be a named binding or a placeholder.
    /// Every other formal symbol must occur in exactly one pattern.
    fn ownership(&self, entries: &Entries, anonymous: &str) -> Option<()> {
        let f = self.body.function;
        let mut receivers = f.symbols.iter().filter(|s| s.kind == "receiver");
        if let Some(declared) = &f.signature.receiver {
            let symbol = receivers.next()?;
            (symbol.id == declared.symbol
                && symbol.node.is_none()
                && symbol.ty.as_ref() == Some(&declared.ty))
            .then_some(())?;
        }
        receivers.next().is_none().then_some(())?;
        let mut whole = BTreeSet::new();
        for param in &self.body.function.signature.parameters {
            whole.insert(&param.symbol).then_some(())?;
            let named = self.body.symbol(&param.symbol).ok()?.name != anonymous;
            let row = entries.get(&param.symbol);
            (named == row.is_some()).then_some(())?;
            if let Some(row) = row {
                (row.position == param.position && row.path.is_empty()).then_some(())?;
            }
        }
        let formals = self
            .body
            .function
            .symbols
            .iter()
            .filter(|s| s.kind == "parameter");
        for symbol in formals {
            let bound = entries.contains_key(&symbol.id);
            (bound == (symbol.name != anonymous)).then_some(())?;
            (bound || whole.contains(&symbol.id)).then_some(())?;
        }
        Some(())
    }

    fn parameter(&self, param: &Parameter, parts: &[Value], entries: &mut Entries) -> Option<()> {
        let bindings = param.bindings.as_ref()?;
        let whole = self.parameter_type(&param.symbol)?;
        (whole == param.ty && parts.len() == bindings.len()).then_some(())?;
        if bindings.iter().any(|name| entries.contains_key(name)) {
            return None;
        }
        self.declarations(param, bindings)?;
        let mut paths = BTreeSet::new();
        let mut tuples = BTreeMap::new();
        for (symbol, row) in bindings.iter().zip(parts) {
            let path = part(row, symbol)?;
            (path.is_empty() == (*symbol == param.symbol)).then_some(())?;
            paths.insert(path.clone()).then_some(())?;
            let held = self.parameter_type(symbol)?;
            (self.part_type(&param.ty, &path, &mut tuples)? == held).then_some(())?;
            let entry = self.entry(param, symbol, path)?;
            entries.insert(symbol.clone(), entry);
        }
        Some(())
    }

    /// Each name is written once inside this parameter, in pattern order.
    fn declarations(&self, param: &Parameter, bindings: &[String]) -> Option<()> {
        let owner = param.span.as_ref()?;
        let mut start = owner.start;
        for name in bindings {
            let span = self.body.symbol(name).ok()?.declared.as_ref()?;
            (span.file == owner.file
                && start <= span.start
                && span.start < span.end
                && span.end <= owner.end)
                .then_some(())?;
            start = span.end;
        }
        Some(())
    }

    fn parameter_type(&self, symbol: &str) -> Option<&'f str> {
        let record = self.body.symbol(symbol).ok()?;
        (record.kind == "parameter" && record.node.is_none()).then_some(())?;
        record.ty.as_deref()
    }

    fn entry(&self, param: &Parameter, symbol: &str, path: Vec<u32>) -> Option<ParameterEntry> {
        let definition = *self.definitions.get(symbol)?;
        self.reaching
            .reaches(definition, self.first)
            .then_some(())?;
        Some(ParameterEntry {
            position: param.position,
            path,
            definition: self.flow.id(self.flow.entry).to_owned(),
            before: self.flow.id(self.first).to_owned(),
            reads: Vec::new(),
            overwritten: Vec::new(),
        })
    }

    /// Siblings from a tuple must occur in positional order, even across gaps.
    /// A record pattern may name its fields in any order.
    fn part_type<'t>(
        &'t self,
        root: &'t str,
        path: &[u32],
        seen: &mut BTreeMap<Vec<u32>, u32>,
    ) -> Option<&'t str> {
        path.iter()
            .enumerate()
            .try_fold(root, |ty, (depth, &step)| {
                let record = self.tables.ty(ty).ok()?;
                let at = usize::try_from(step).ok()?;
                match record.kind {
                    TypeKind::Tuple => {
                        if seen
                            .insert(path[..depth].to_vec(), step)
                            .is_some_and(|prior| prior > step)
                        {
                            return None;
                        }
                        record.items.as_ref()?.get(at).map(String::as_str)
                    }
                    TypeKind::Record => {
                        let field = record.fields.as_ref()?.get(at)?;
                        (!field.embedded).then_some(field.ty.as_str())
                    }
                    _ => None,
                }
            })
    }

    fn uses(&self, entries: &mut Entries, data: &[DataEdge]) {
        let entry = self.flow.id(self.flow.entry);
        let mut reads: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for edge in data.iter().filter(|edge| edge.source == entry) {
            reads.entry(&edge.target).or_default().push(&edge.symbol);
        }
        for vertex in self.flow.order() {
            let id = self.flow.id(vertex);
            for &symbol in reads.get(id).into_iter().flatten() {
                if let Some(row) = entries.get_mut(symbol) {
                    row.reads.push(id.to_owned());
                }
            }
            self.kills(vertex, entries);
        }
    }

    fn kills(&self, vertex: Vertex, entries: &mut Entries) {
        for &symbol in self.reaching.overwrites.get(&vertex).into_iter().flatten() {
            if let Some(row) = entries.get_mut(symbol)
                && self.reaching.reaches(self.definitions[symbol], vertex)
            {
                row.overwritten.push(self.flow.id(vertex).to_owned());
            }
        }
    }
}

fn part(row: &Value, symbol: &str) -> Option<Vec<u32>> {
    let part = row.as_object()?;
    (part.len() == 2 && part.get("symbol")?.as_str()? == symbol).then_some(())?;
    let path = part.get("path")?.as_array()?;
    (path.len() <= 32).then_some(())?;
    let steps = path.iter();
    steps
        .map(|step| u32::try_from(step.as_u64()?).ok())
        .collect()
}
