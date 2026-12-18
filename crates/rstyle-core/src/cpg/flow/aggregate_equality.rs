//! Derive the prefix compared during struct or array equality. The individual
//! relations are static frontend facts; sorting and early exit are language semantics.
use super::Derived;
use crate::cpg::model::{FileSpan, Function, Node, Type, TypeKind};
use crate::cpg::tree::{Body, Tables};
use crate::runtime_bounds::contracts::{IterationRoles, MemberRelation};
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
            let stop = match self.roles.member_relations.get(&s.relation)? {
                MemberRelation::Equal => None,
                MemberRelation::Unequal => Some(invert.to_string()),
                MemberRelation::Incomparable => Some("runtime_panic".into()),
                MemberRelation::Unknown => Some("unknown".into()),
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

#[cfg(test)]
mod tests {
    use super::{Body, Equality, Tables};
    use crate::cpg::model::Document;
    use crate::cpg::test_captures::{FLOW, contract};
    use crate::runtime_bounds::contracts::Contracts;

    fn renamed_relations() -> Contracts {
        let mut profile = contract();
        let iteration = &mut profile.get_mut("flow").unwrap()["iteration"];
        iteration["member_relations"] = toml::from_str(
            r#"
            match = "equal"
            mismatch = "unequal"
            fault = "incomparable"
            unresolved = "unknown"
            "#,
        )
        .unwrap();
        Contracts::parse_all(&[&toml::to_string(&profile).unwrap()]).unwrap()
    }

    #[test]
    fn member_relations_follow_the_contract_and_stop_at_the_first_decisive_pair() {
        let doc: Document = serde_json::from_slice(&zstd::decode_all(FLOW).unwrap()).unwrap();
        let unit = doc.unit.unwrap();
        let contracts = renamed_relations();
        let tables = Tables::with_contracts(&unit, &contracts).unwrap();
        let equality = Equality::of(&tables).unwrap();
        let function = unit
            .functions
            .as_ref()
            .unwrap()
            .iter()
            .find(|f| f.name == "same")
            .unwrap();
        let body = Body::new(function).unwrap();
        let cases = &function.extensions.as_ref().unwrap()[&equality.roles.aggregate_comparisons];
        let (site, raw) = cases.as_object().unwrap().iter().next().unwrap();
        let node = body.node(site).unwrap();
        assert!(equality.aggregate(&body, node, raw).is_none());

        let mut pair = raw.clone();
        pair[1]["relation"] = "fault".into();
        for (tag, outcome, count) in [
            ("match", "runtime_panic", 2),
            ("mismatch", "false", 1),
            ("unresolved", "unknown", 1),
        ] {
            pair[0]["relation"] = tag.into();
            let result = equality.aggregate(&body, node, &pair).unwrap();
            assert_eq!(result.outcome, outcome);
            assert_eq!(result.evaluated.len(), count);
        }
    }
}
