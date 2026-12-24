//! Scope cleanup is a synthetic call with a real static target. Reuse the
//! ordinary call evaluation and access walkers after inserting the subtrees.

use super::{Builder, Exit, Path, Release, Root, Step, owners};
use rustc_abi::FIRST_VARIANT;
use rustc_middle::ty::Ty;
use serde_json::{Value, json};
use std::collections::HashMap;

/// One release, resolved before the graph changes. The places lead from the
/// whole value to the released one.
struct Site<'tcx> {
    anchor: String,
    span: Value,
    symbol: String,
    path: Path,
    places: Vec<Ty<'tcx>>,
    method: owners::Method<'tcx>,
    exit: Exit,
}

/// The types and the definition of one call, as the unit names them.
struct Types {
    receiver: String,
    callee: String,
    result: String,
    definition: String,
    places: Vec<Place>,
}

/// The whole value has no step. Every other place has the step that leads to it.
struct Place {
    ty: String,
    step: Option<Named>,
}

/// A step in the words of a written access to the same place. Fields of two
/// variants can share a name, so the variant is recorded beside the node.
enum Named {
    Field {
        member: String,
        index: u32,
        variant: Option<Value>,
    },
    Element {
        index: u64,
        ty: String,
    },
}

impl Exit {
    /// The kind of the node that a call is attached to, and its written children.
    fn anchor(self) -> (&'static str, Option<usize>) {
        match self {
            Exit::Block => ("block", None),
            Exit::Return => ("return", Some(0)),
            Exit::Assignment => ("assignment", Some(2)),
        }
    }
}

/// Resolve every site before altering the graph.
fn sites<'tcx>(
    builder: &Builder<'_, 'tcx>,
    roots: &[Root<'tcx>],
    releases: Vec<Release>,
) -> Option<Vec<Site<'tcx>>> {
    let nodes: HashMap<_, _> = builder
        .nodes
        .iter()
        .filter_map(|node| Some((node["id"].as_str()?, node)))
        .collect();
    if nodes.len() != builder.nodes.len() {
        return None;
    }
    let mut sites = Vec::new();
    for release in releases {
        let anchor = builder.id(release.site);
        let node = nodes.get(anchor.as_str())?;
        let (kind, written) = release.exit.anchor();
        let children = node["children"].as_array()?.len();
        if node["kind"] != kind || written.is_some_and(|count| count != children) {
            return None;
        }
        let holder = release.holder;
        let root = roots.iter().find(|root| root.id == holder.root)?;
        let places = owners::along(builder.tcx, root.ty, &holder.path)?;
        sites.push(Site {
            anchor,
            span: node.get("span")?.clone(),
            symbol: root.symbol.clone(),
            path: holder.path,
            method: owners::method(builder.tcx, *places.last()?)?,
            places,
            exit: release.exit,
        });
    }
    Some(sites)
}

fn named<'tcx>(builder: &mut Builder<'_, 'tcx>, whole: Ty<'tcx>, step: Step) -> Named {
    let field = match step {
        Step::Element(index) => {
            let ty = builder.unit.ty(builder.tcx.types.usize);
            return Named::Element { index, ty };
        }
        Step::Field(field) | Step::Variant(_, field) => field,
    };
    let index = step.variant();
    let record = whole.ty_adt_def();
    let shape = record.map(|adt| adt.variant(index.unwrap_or(FIRST_VARIANT)));
    Named::Field {
        member: match shape {
            Some(shape) => shape.fields[field].name.as_str().to_owned(),
            None => field.as_u32().to_string(),
        },
        index: field.as_u32(),
        variant: index
            .zip(shape)
            .map(|(index, shape)| json!({"index":index.as_u32(), "name":shape.name.as_str()})),
    }
}

fn places<'tcx>(builder: &mut Builder<'_, 'tcx>, site: &Site<'tcx>) -> Vec<Place> {
    let mut places = Vec::new();
    for (depth, &ty) in site.places.iter().enumerate() {
        let above = depth.checked_sub(1);
        let step = above.map(|at| named(builder, site.places[at], site.path[at]));
        let ty = builder.unit.ty(ty);
        places.push(Place { ty, step });
    }
    places
}

fn types<'tcx>(builder: &mut Builder<'_, 'tcx>, site: &Site<'tcx>) -> Types {
    let places = places(builder, site);
    let ids = [
        site.method.receiver,
        site.method.callable,
        builder.tcx.types.unit,
    ];
    let [receiver, callee, result] = ids.map(|ty| builder.unit.ty(ty));
    Types {
        receiver,
        callee,
        result,
        definition: builder.unit.definition(site.method.target),
        places,
    }
}

fn suffix(step: Step) -> String {
    match step {
        Step::Field(field) => format!(".{}", field.as_u32()),
        Step::Variant(variant, field) => format!(".v{}.{}", variant.as_u32(), field.as_u32()),
        Step::Element(index) => format!(".e{index}"),
    }
}

impl Site<'_> {
    /// The stem comes from the symbol and the path in its value, independent of
    /// the cleanup order. A block or return releases each place at most once. An
    /// assignment releases one place at most, and its target already names that.
    fn stem(&self) -> String {
        let path: String = match self.exit {
            Exit::Block | Exit::Return => self.path.iter().copied().map(suffix).collect(),
            Exit::Assignment => String::new(),
        };
        format!("{}.cleanup.{}{path}", self.anchor, self.symbol)
    }

    fn node(&self, id: &str, shape: (&str, &str), children: &[&str]) -> Value {
        let (kind, original) = shape;
        json!({
            "id":id, "kind":kind, "original_kind":original, "children":children,
            "synthetic":true,
            "provenance":{"origin":"desugaring", "construct":"scope", "call_site":self.span}
        })
    }

    fn typed(&self, id: &str, shape: (&str, &str, &str), children: &[&str]) -> Value {
        let (kind, original, ty) = shape;
        let mut node = self.node(id, (kind, original), children);
        node["type"] = json!(ty);
        node
    }

    fn identifier(&self, id: &str, original: &str, ty: &str) -> Value {
        self.typed(id, ("identifier", original, ty), &[])
    }

    /// The node of one place with what it needs besides the node of the place
    /// above it.
    fn place(&self, id: &str, role: &str, place: &Place) -> Vec<Value> {
        let base = format!("{id}.base");
        match &place.step {
            None => vec![self.identifier(id, role, &place.ty)],
            Some(Named::Field { member, index, .. }) => {
                let mut node = self.typed(id, ("field_access", role, &place.ty), &[&base]);
                node["member"] = json!(member);
                node["member_index"] = json!(index);
                vec![node]
            }
            Some(Named::Element { index, ty }) => {
                let position = format!("{id}.index");
                let mut literal = self.typed(&position, ("literal", "scope_index", ty), &[]);
                literal["value"] = json!({"kind":"integer", "value":index.to_string()});
                let children = [base.as_str(), &position];
                let node = self.typed(id, ("index_access", role, &place.ty), &children);
                vec![literal, node]
            }
        }
    }

    fn receiver(&self, value: &str, types: &Types) -> Receiver {
        let depth = types.places.len() - 1;
        let id = |level: usize| format!("{value}{}", ".base".repeat(depth - level));
        let mut nodes = Vec::new();
        let mut variants = Vec::new();
        for (level, place) in types.places.iter().enumerate() {
            let role = match level {
                _ if level == depth => "scope_owner",
                0 => "scope_base",
                _ => "scope_part",
            };
            nodes.extend(self.place(&id(level), role, place));
            if let Some(Named::Field { variant, .. }) = &place.step {
                variants.extend(variant.clone().map(|variant| (id(level), variant)));
            }
        }
        // The language borrows the value to drop it. An explicit mutable
        // reference to the immutable source binding would be a different operation.
        if let Some(owner) = nodes.last_mut() {
            owner["adjustments"] = json!([{
                "kind":"auto_ref", "mode":"exclusive", "target":types.receiver
            }]);
        }
        Receiver {
            root: id(0),
            nodes,
            variants,
        }
    }

    fn subtree(&self, types: &Types) -> Call {
        let call = self.stem();
        let callee = format!("{call}.callee");
        let value = format!("{call}.value");
        let mut nodes = vec![self.identifier(&callee, "scope_callee", &types.callee)];
        let receiver = self.receiver(&value, types);
        nodes.extend(receiver.nodes);
        let invoke = ("call", "scope_call", types.result.as_str());
        nodes.push(self.typed(&call, invoke, &[&callee, &value]));
        let child = if self.exit == Exit::Block {
            let stmt = format!("{call}.statement");
            let statement = ("expression_statement", "scope_statement");
            nodes.push(self.node(&stmt, statement, &[&call]));
            stmt
        } else {
            call.clone()
        };
        let target = json!({"kind":"definition", "id":types.definition});
        let symbol = json!({"kind":"symbol", "id":self.symbol});
        let refs = vec![
            json!({"node":callee, "status":"resolved", "target":target}),
            json!({"node":receiver.root, "status":"resolved", "target":symbol}),
            json!({"node":call, "status":"resolved", "target":target, "dispatch":"static"}),
        ];
        let variants = receiver.variants;
        Call {
            child,
            records: Records {
                nodes,
                refs,
                variants,
            },
        }
    }
}

/// The released place, with the node that names its symbol and the variants on
/// the way.
struct Receiver {
    root: String,
    nodes: Vec<Value>,
    variants: Vec<(String, Value)>,
}

struct Call {
    child: String,
    records: Records,
}

#[derive(Default)]
struct Records {
    nodes: Vec<Value>,
    refs: Vec<Value>,
    variants: Vec<(String, Value)>,
}

#[derive(Default)]
struct Additions {
    children: HashMap<String, Vec<Value>>,
    records: Records,
}

fn subtrees<'tcx>(builder: &mut Builder<'_, 'tcx>, sites: Vec<Site<'tcx>>) -> Additions {
    let mut extra = Additions::default();
    for site in sites {
        let types = types(builder, &site);
        let call = site.subtree(&types);
        extra
            .children
            .entry(site.anchor)
            .or_default()
            .push(call.child.into());
        extra.records.extend(call.records);
    }
    extra
}

impl Records {
    fn extend(&mut self, more: Self) {
        self.nodes.extend(more.nodes);
        self.refs.extend(more.refs);
        self.variants.extend(more.variants);
    }

    fn attach(self, builder: &mut Builder<'_, '_>) {
        builder.nodes.extend(self.nodes);
        builder.refs.extend(self.refs);
        for (node, variant) in self.variants {
            builder.observe(node, "variant", variant);
        }
    }
}

impl Additions {
    /// Generated calls follow the children a program writes: those of a scope its last
    /// statement, that of an assignment the value. The control flow says when each runs.
    fn attach(self, builder: &mut Builder<'_, '_>) {
        for node in &mut builder.nodes {
            let Some(id) = node["id"].as_str() else {
                continue;
            };
            let Some(extra) = self.children.get(id) else {
                continue;
            };
            if let Some(list) = node["children"].as_array_mut() {
                list.extend_from_slice(extra);
            }
        }
        self.records.attach(builder);
    }
}

pub(super) fn append<'tcx>(
    builder: &mut Builder<'_, 'tcx>,
    roots: &[Root<'tcx>],
    releases: Vec<Release>,
) {
    if let Some(sites) = sites(builder, roots, releases) {
        subtrees(builder, sites).attach(builder);
    }
}
