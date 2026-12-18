//! Derive the prefix compared during struct or array equality. The individual
//! relations are static frontend facts; sorting and early exit are language semantics.
use super::Derived;
use crate::cpg::model::{FileSpan, Function, Node, Type, TypeKind};
use crate::cpg::tree::{Body, Tables};
use crate::runtime_bounds::contracts::IterationRoles;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Member {
    pub index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub left: FileSpan,
    pub right: FileSpan,
    pub relation: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Comparison {
    pub evaluated: Vec<Member>,
    pub outcome: String,
}

fn shape<'a>(ty: &'a Type, ignored: &str) -> Option<Vec<(usize, Option<&'a str>)>> {
    match ty.kind {
        TypeKind::Sequence if ty.fixed == Some(true) && ty.length? <= 64 => {
            Some((0..ty.length? as usize).map(|i| (i, None)).collect())
        }
        TypeKind::Record => {
            let fields = ty.fields.as_deref()?;
            (fields.len() <= 64).then(|| {
                fields
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| f.name != ignored)
                    .map(|(i, f)| (i, Some(f.name.as_str())))
                    .collect()
            })
        }
        _ => None,
    }
}

fn within(root: &Node, s: &FileSpan) -> bool {
    root.span.as_ref().is_some_and(|r| {
        r.file == s.file && r.start <= s.start && s.end <= r.end && s.start < s.end
    })
}

/// Both aggregate and parameter comparisons use the producer's equality operators.
pub(super) struct Equality<'a> {
    pub(super) tables: &'a Tables<'a>,
    pub(super) roles: &'a IterationRoles,
}

impl<'a> Equality<'a> {
    pub(super) fn of(tables: &'a Tables<'a>) -> Option<Self> {
        Some(Self {
            tables,
            roles: &tables.flow_profile()?.iteration,
        })
    }

    pub(super) fn inverted(&self, node: &Node) -> Option<bool> {
        match node.operator.as_deref()? {
            op if op == self.roles.equal => Some(false),
            op if op == self.roles.unequal => Some(true),
            _ => None,
        }
    }

    fn aggregate(&self, body: &Body<'_>, node: &Node, raw: &Value) -> Option<Comparison> {
        let invert = self.inverted(node)?;
        let x = body.child(node, 0).ok()?;
        let y = body.child(node, 1).ok()?;
        if x.ty != y.ty {
            return None;
        }
        let members = shape(
            self.tables.ty(x.ty.as_deref()?).ok()?,
            &self.roles.ignored_field,
        )?;
        if raw.as_array()?.len() != members.len() {
            return None;
        }
        let mut steps: Vec<Member> = serde_json::from_value(raw.clone()).ok()?;
        steps.sort_by_key(|v| v.index);
        let mut compared = vec![];
        let mut result = (!invert).to_string();
        for (s, (index, name)) in steps.into_iter().zip(members) {
            if s.index != index
                || s.field.as_deref() != name
                || !within(x, &s.left)
                || !within(y, &s.right)
            {
                return None;
            }
            let stop = match s.relation.as_str() {
                "equal" => None,
                "unequal" => Some(invert.to_string()),
                "incomparable" => Some("runtime_panic".into()),
                "unknown" => Some("unknown".into()),
                _ => return None,
            };
            compared.push(s);
            if let Some(outcome) = stop {
                result = outcome;
                break;
            }
        }
        Some(Comparison {
            evaluated: compared,
            outcome: result,
        })
    }
}

pub(crate) fn attach(tables: &Tables<'_>, f: &Function, derived: &mut Derived) {
    let Some(equality) = Equality::of(tables) else {
        return;
    };
    let Some(cases) = f
        .extensions
        .as_ref()
        .and_then(|e| e.get(&equality.roles.aggregate_comparisons))
        .and_then(Value::as_object)
    else {
        return;
    };
    let Ok(body) = Body::new(f) else { return };
    super::each_reached(f, derived, |_, reached, own| {
        for (site, source) in cases {
            if reached.contains(site.as_str())
                && let Ok(node) = body.node(site)
                && let Some(row) = equality.aggregate(&body, node, source)
            {
                own.aggregate_comparisons.insert(site.clone(), row);
            }
        }
    });
}
