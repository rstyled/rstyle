//! Attribute forced exceptional transfers to their source, then follow unwinding
//! inside each execution frame. Dynamic dispatch and unknown callees stay opaque.
use super::{Derived, Flow, Vertex};
use crate::cpg::model::{Dispatch, Exit, Function, Ref};
use crate::cpg::tree::{Body, Tables};
use crate::runtime_bounds::contracts::{CallRoles, CallRule};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PanicPath {
    pub cause: String,
    pub origin_function: String,
    pub origin_node: String,
    pub payload: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub argument: Option<String>,
    pub cleanups: BTreeSet<String>,
    pub callee_cleanups: Vec<String>,
    /// Candidate direct recovery sites in the first applicable deferred call.
    pub direct_handlers: BTreeMap<String, String>,
    pub exits: BTreeMap<String, String>,
    pub unhandled_program_exit: bool,
    /// The runtime reports this panic payload when it escapes the top-level task.
    pub report_payload: bool,
}

fn fact<'a>(f: &'a Function, key: &str) -> Option<&'a Value> {
    f.extensions.as_ref()?.get(key)
}

fn direct(f: &Function, id: &str, roles: &CallRoles) -> Option<PanicPath> {
    let unwind = &roles.unwind;
    let evidence = fact(f, &unwind.causes)?.get(id)?;
    let cause = evidence.get(&unwind.cause_field)?.as_str()?;
    let payload = if cause != unwind.explicit_cause {
        &unwind.runtime_payload
    } else if evidence.get(&unwind.null_marker).and_then(Value::as_bool) == Some(true) {
        &unwind.null_payload
    } else {
        &unwind.argument_payload
    };
    Some(PanicPath {
        cause: cause.into(),
        origin_function: f.id.clone(),
        origin_node: id.into(),
        payload: payload.clone(),
        argument: evidence
            .get(&unwind.argument_field)
            .and_then(Value::as_str)
            .map(str::to_owned),
        cleanups: BTreeSet::new(),
        callee_cleanups: Vec::new(),
        direct_handlers: BTreeMap::new(),
        exits: BTreeMap::new(),
        unhandled_program_exit: false,
        report_payload: false,
    })
}

fn callee<'a>(tables: &Tables<'a>, r: &Ref) -> Option<&'a Function> {
    if r.dispatch != Some(Dispatch::Static) {
        return None;
    }
    tables.function(r.target.as_ref()?.id.as_deref()?)
}

fn forced(g: &Flow<'_>, at: Vertex) -> bool {
    !g.edges[at].is_empty() && g.edges[at].iter().all(|(_, kind, _)| *kind == "exception")
}

fn unique<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

// A static wrapper with one forced source and nowhere to return normally.
fn escaping(tables: &Tables<'_>, f: &Function, roles: &CallRoles) -> Option<PanicPath> {
    let causes = fact(f, &roles.unwind.causes)?.as_object()?;
    let graph = Flow::of(f)?;
    let reached = graph.reached();
    let exit = unique(
        f.cfg
            .exits
            .iter()
            .filter(|x| reached.contains(x.id.as_str())),
    )?;
    if exit.kind != "exceptional" {
        return None;
    }
    let src = unique(causes.keys().filter(|s| reached.contains(s.as_str())))?;
    let at = graph.vertex(src)?;
    if !forced(&graph, at) {
        return None;
    }
    let body = Body::new(f).ok()?;
    let mut path = direct(f, src, roles)?;
    let mut cursor = at;
    let mut seen = HashSet::new();
    loop {
        let [next] = graph.forward.successors[cursor].as_slice() else {
            return None;
        };
        if graph.id(*next) == exit.id {
            return Some(path);
        }
        let id = graph.id(*next);
        if !seen.insert(id) || !preserves_unwind(tables, body.reference(id)?, roles) {
            return None;
        }
        path.callee_cleanups.push(id.into());
        cursor = *next;
    }
}

fn preserves_unwind(tables: &Tables<'_>, r: &Ref, roles: &CallRoles) -> bool {
    r.dispatch == Some(Dispatch::Builtin)
        && tables
            .named_definition(r.target.as_ref().and_then(|t| t.id.as_deref()))
            .and_then(|d| d.operation.as_deref())
            .is_some_and(|op| roles.unwind.transparent_operations.contains(op))
}

fn recovers(f: &Function, graph: &Flow<'_>, roles: &CallRoles) -> Vec<String> {
    let Some(sites) = fact(f, &roles.unwind.recovery_sites).and_then(Value::as_array) else {
        return Vec::new();
    };
    let reached = graph.reached();
    sites
        .iter()
        .filter_map(Value::as_str)
        .filter(|id| reached.contains(id))
        .map(str::to_owned)
        .collect()
}

fn handler(tables: &Tables<'_>, f: &Function, r: &Ref, roles: &CallRoles) -> Option<Vec<String>> {
    if let Some(id) = &r.closure {
        let closure = f.cfg.closures.iter().find(|c| c.node == *id)?;
        return Some(recovers(f, &Flow::of_closure(closure)?, roles));
    }
    let target = callee(tables, r)?;
    Some(recovers(target, &Flow::of(target)?, roles))
}

fn is_entry(tables: &Tables<'_>, f: &Function, roles: &CallRoles) -> bool {
    let entry = &roles.entry;
    f.name == entry.function
        && f.signature.receiver.is_none()
        && tables
            .extension(&entry.package_declarations)
            .and_then(|m| m.get(&f.span.file))
            .and_then(|v| v.get(&entry.package_name_field))
            .and_then(Value::as_str)
            == Some(entry.package.as_str())
}

struct Frame<'a> {
    tables: &'a Tables<'a>,
    function: &'a Function,
    body: Body<'a>,
    roles: &'a CallRoles,
    entry: bool,
}

impl PanicPath {
    fn record_exit(&mut self, exit: &Exit, entry: bool, report: bool) {
        self.exits.insert(exit.id.clone(), exit.kind.clone());
        let escaped = entry && exit.kind == "exceptional";
        self.unhandled_program_exit |= escaped;
        self.report_payload |= escaped && report;
    }
}

impl Frame<'_> {
    fn visit_cleanup(&self, path: &mut PanicPath, id: &str, active: bool) -> bool {
        path.cleanups.insert(id.into());
        if !active {
            return false;
        }
        let Some(reference) = self.body.reference(id) else {
            return false;
        };
        if self.roles.rules.contains(&CallRule::DirectCleanupHandlers)
            && let Some(sites) = handler(self.tables, self.function, reference, self.roles)
            && let [single] = sites.as_slice()
        {
            path.direct_handlers.insert(id.into(), single.clone());
        }
        // A handler may consume this panic or start another. Avoid carrying
        // the same payload through an unmodelled deferred invocation.
        preserves_unwind(self.tables, reference, self.roles)
    }

    fn fill_path(
        &self,
        flow: (&Flow<'_>, &[Exit]),
        start: (Vertex, &Derived),
        path: &mut PanicPath,
    ) {
        let (graph, exits) = flow;
        let (at, own) = start;
        let cleanups: HashSet<_> = own
            .scheduled_calls
            .values()
            .filter(|s| s.mode == self.roles.cleanup.mode)
            .map(|s| s.call.as_str())
            .collect();
        let terminals: BTreeMap<_, _> = exits.iter().map(|x| (x.id.as_str(), x)).collect();
        let mut pending: Vec<_> = graph.forward.successors[at]
            .iter()
            .map(|&v| (v, true))
            .collect();
        let mut seen = HashSet::new();
        while let Some((v, active)) = pending.pop() {
            if !seen.insert((v, active)) {
                continue;
            }
            let id = graph.id(v);
            if let Some(exit) = terminals.get(id) {
                path.record_exit(
                    exit,
                    self.entry && graph.closure.is_none(),
                    active && self.roles.rules.contains(&CallRule::ReportUnhandledPayload),
                );
            }
            let active = if cleanups.contains(id) {
                self.visit_cleanup(path, id, active)
            } else {
                active
            };
            pending.extend(graph.forward.successors[v].iter().map(|&to| (to, active)));
        }
    }

    fn boundaries(
        &self,
        boundary: (&Flow<'_>, &[Exit]),
        reached: &HashSet<&str>,
        own: &mut Derived,
    ) {
        let (graph, exits) = boundary;
        if self.entry && graph.closure.is_none() {
            for e in exits
                .iter()
                .filter(|e| e.kind == "normal" && reached.contains(e.id.as_str()))
            {
                own.program_return_exits
                    .insert(e.id.clone(), self.roles.entry.normal_return.clone());
            }
        }
        for (site, registered) in &own.scheduled_calls {
            if self.roles.rules.contains(&CallRule::FatalDetachedFailure)
                && registered.mode == self.roles.detached.mode
                && let Some(mut path) = self
                    .body
                    .reference(&registered.call)
                    .and_then(|r| callee(self.tables, r))
                    .and_then(|f| escaping(self.tables, f, self.roles))
            {
                path.unhandled_program_exit = true;
                path.report_payload = self.roles.rules.contains(&CallRule::ReportUnhandledPayload);
                own.async_panics.insert(site.clone(), path);
            }
        }
    }

    fn attach(&self, graph: &Flow<'_>, reached: HashSet<&str>, own: &mut Derived) {
        let exits = graph
            .closure
            .and_then(|id| {
                self.function
                    .cfg
                    .closures
                    .iter()
                    .find(|c| c.node == id)
                    .map(|c| c.exits.as_slice())
            })
            .unwrap_or(&self.function.cfg.exits);
        self.boundaries((graph, exits), &reached, own);
        let scheduled: HashSet<_> = own
            .scheduled_calls
            .values()
            .map(|s| s.call.clone())
            .collect();
        for id in reached {
            let Some(at) = graph.vertex(id) else { continue };
            let target = self.body.reference(id).and_then(|r| callee(self.tables, r));
            if self.roles.rules.contains(&CallRule::DirectCleanupHandlers)
                && !scheduled.contains(id)
                && let Some(t) = target
                && fact(t, &self.roles.unwind.recovery_sites).is_some()
                && let Some(g) = Flow::of(t)
            {
                let sites = recovers(t, &g, self.roles);
                if !sites.is_empty() {
                    own.inactive_handlers.insert(id.into(), sites);
                }
            }
            if !forced(graph, at) {
                continue;
            }
            if let Some(mut path) = direct(self.function, id, self.roles)
                .or_else(|| escaping(self.tables, target?, self.roles))
            {
                self.fill_path((graph, exits), (at, own), &mut path);
                own.panic_paths.insert(id.into(), path);
            }
        }
    }
}

pub(crate) fn attach(tables: &Tables<'_>, f: &Function, derived: &mut Derived) {
    let Some(profile) = tables.flow_profile() else {
        return;
    };
    let roles = &profile.calls;
    // Without registration semantics a cleanup could be mistaken for an
    // ordinary call, or a handler could be skipped when tracing a payload.
    if !roles.rules.contains(&CallRule::SaveOperandsAtRegistration)
        && f.nodes
            .iter()
            .any(|n| roles.scheduled_mode(n.extension.as_deref()).is_some())
    {
        return;
    }
    let entry = is_entry(tables, f, roles);
    if !(entry
        || fact(f, &roles.unwind.causes).is_some()
        || f.refs.iter().any(|r| {
            callee(tables, r).is_some_and(|t| {
                fact(t, &roles.unwind.causes).is_some()
                    || fact(t, &roles.unwind.recovery_sites).is_some()
            })
        }))
    {
        return;
    }
    let Ok(body) = Body::new(f) else { return };
    let frame = Frame {
        tables,
        function: f,
        body,
        roles,
        entry,
    };
    super::each_reached(f, derived, |g, r, own| frame.attach(g, r, own));
}

#[cfg(test)]
mod tests {
    use super::{Exit, PanicPath};

    #[test]
    fn a_normal_exit_cannot_report_another_paths_lost_payload() {
        let mut path = PanicPath {
            cause: "fault".into(),
            origin_function: "entry".into(),
            origin_node: "source".into(),
            payload: "input".into(),
            argument: None,
            cleanups: Default::default(),
            callee_cleanups: Vec::new(),
            direct_handlers: Default::default(),
            exits: Default::default(),
            unhandled_program_exit: false,
            report_payload: false,
        };
        let exceptional = Exit {
            id: "first".into(),
            kind: "exceptional".into(),
        };
        let normal = Exit {
            id: "second".into(),
            kind: "normal".into(),
        };
        path.record_exit(&exceptional, true, false);
        path.record_exit(&normal, true, true);
        assert!(path.unhandled_program_exit);
        assert!(!path.report_payload);
        path.record_exit(&exceptional, true, true);
        assert!(path.report_payload);
    }
}
