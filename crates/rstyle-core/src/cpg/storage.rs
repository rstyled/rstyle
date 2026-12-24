//! What a program's own storage must allow: the capability each static a body refers to
//! needs, and the section its producer says was requested.
//!
//! These are demands. Where the storage ends up, and what that place allows, are not in a
//! document, and a section's name is never read as a permission.

use super::flow::{declared, entries, usable};
use super::model::{
    Coverage, Definition, DefinitionKind, Function, Ref, RefStatus, TargetKind, Type, TypeKind,
    Unit,
};
use crate::runtime_bounds::contracts::ProducerContract;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// What every answer reads. A demand never follows from a part the producer did not cover.
const READ: [&str; 3] = ["mutability", "resolution", "types"];

/// The words one frontend uses for what no neutral field says.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub producer: ProducerContract,
    /// Type keys whose own bytes change through a shared reference.
    pub shared_write: Vec<String>,
    /// The definition extension that holds the section an item asks for.
    pub section: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "needs", content = "because")]
pub enum Need {
    /// Nothing changes the bytes after initialization.
    None,
    Write(Basis),
    Execute,
    /// Never to be read as `None`.
    Unknown(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    Declared,
    /// The members that lead to the type, and the type's key.
    Shared {
        path: Vec<String>,
        key: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Demand {
    pub identity: String,
    #[serde(rename = "type")]
    pub ty: Option<String>,
    #[serde(flatten)]
    pub need: Need,
    /// As the producer states it. Absent says nothing about the default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
}

pub struct Query<'a> {
    profile: &'a Profile,
    coverage: &'a Coverage,
    definitions: HashMap<&'a str, &'a Definition>,
    types: HashMap<&'a str, &'a Type>,
}

/// One static a body refers to, with what each reference to it says.
struct Referred<'a> {
    definition: &'a Definition,
    /// The type each reference has there.
    types: Vec<Option<&'a str>>,
    resolved: bool,
}

/// What a type says of the bytes stored in a value of it.
enum Inline<'a> {
    Shared(&'a str),
    /// What it stores inline: nothing for a scalar or an address.
    Members(Vec<Member<'a>>),
    Unread,
}

struct Member<'a> {
    name: String,
    ty: &'a str,
}

/// A type being read: the member that led to it, and its members still to read.
struct Step<'a> {
    member: Member<'a>,
    rest: std::vec::IntoIter<Member<'a>>,
}

/// One demand's reading of a type and what it stores.
#[derive(Default)]
struct Walk<'a> {
    /// The types from the demanded one to the one being read.
    steps: Vec<Step<'a>>,
    /// Every type met, and whether it is still being read.
    met: HashMap<&'a str, bool>,
    /// The first type whose bytes are not known.
    unread: Option<&'a str>,
}

impl<'a> Walk<'a> {
    /// `ty` if it was not met before. One read to its end adds nothing the second time; one
    /// still being read stores itself, so it has no size and its bytes are not known.
    fn unseen(&mut self, ty: &'a str) -> Option<&'a str> {
        match self.met.get(ty) {
            None => return Some(ty),
            Some(true) => self.unread(ty),
            Some(false) => {}
        }
        None
    }

    fn open(&mut self, member: Member<'a>, members: Vec<Member<'a>>) {
        self.met.insert(member.ty, true);
        let rest = members.into_iter();
        self.steps.push(Step { member, rest });
    }

    fn unread(&mut self, ty: &'a str) {
        self.met.entry(ty).or_insert(false);
        self.unread.get_or_insert(ty);
    }

    /// Read what the type of `member`, just met, stores inline. A write it needs decides.
    fn enter(&mut self, member: Member<'a>, stored: Inline<'a>) -> Option<Need> {
        match stored {
            Inline::Shared(key) => return Some(self.shared(member, key)),
            Inline::Members(members) => self.open(member, members),
            Inline::Unread => self.unread(member.ty),
        }
        None
    }

    /// The next member of the type being read, which is finished when it has none.
    fn next(&mut self) -> Option<Member<'a>> {
        let step = self.steps.last_mut()?;
        let member = step.rest.next();
        if member.is_none() {
            self.met.insert(step.member.ty, false);
            self.steps.pop();
        }
        member
    }

    /// The write `last` needs, with the members that lead to it from the demanded type.
    fn shared(&self, last: Member, key: &str) -> Need {
        let names = self.steps.iter().map(|step| &step.member.name);
        let path = names.chain([&last.name]).skip(1).cloned().collect();
        Need::Write(Basis::Shared {
            path,
            key: key.to_owned(),
        })
    }
}

impl<'a> Query<'a> {
    pub fn new(unit: &'a Unit, coverage: &'a Coverage, profile: &'a Profile) -> Self {
        Self {
            profile,
            coverage,
            definitions: unit
                .definitions
                .iter()
                .map(|d| (d.id.as_str(), d))
                .collect(),
            types: unit.types.iter().map(|t| (t.id.as_str(), t)).collect(),
        }
    }

    /// The demands of one body: its own code's when a section was asked for, then those of
    /// every static it refers to, by definition.
    pub fn inspect(&self, function: &'a Function) -> Vec<Demand> {
        let gap = self.gap(function);
        let own = self
            .definitions
            .get(function.definition.as_str())
            .filter(|d| d.extensions.contains_key(&self.profile.section))
            .map(|d| self.demand(d, None, gap.clone().unwrap_or(Need::Execute)));
        let referred = self.referred(function).into_values().map(|found| {
            let ty = found.types[0].filter(|_| found.types.iter().all(|t| *t == found.types[0]));
            let need = gap.clone().unwrap_or_else(|| self.need(&found, ty));
            self.demand(found.definition, ty, need)
        });
        own.into_iter().chain(referred).collect()
    }

    /// The first part every answer reads that this body isn't covered for. What the function
    /// declares of a part wins over what its document does.
    fn gap(&self, function: &Function) -> Option<Need> {
        let (_, capabilities) = entries(self.coverage, function);
        let missing = READ
            .iter()
            .find(|name| !usable(declared(capabilities, name)))?;
        Some(Need::Unknown(format!("coverage: {missing}")))
    }

    /// The statics a body refers to, by definition.
    fn referred(&self, function: &'a Function) -> BTreeMap<&'a str, Referred<'a>> {
        let references: Vec<_> = function
            .refs
            .iter()
            .filter_map(|reference| Some((reference, self.target(reference)?)))
            .collect();
        let mut statics = BTreeMap::new();
        if references.is_empty() {
            return statics;
        }
        let types: HashMap<&str, Option<&str>> = function
            .nodes
            .iter()
            .map(|node| (node.id.as_str(), node.ty.as_deref()))
            .collect();
        for (reference, definition) in references {
            let found = statics
                .entry(definition.id.as_str())
                .or_insert_with(|| Referred {
                    definition,
                    types: Vec::new(),
                    resolved: true,
                });
            found
                .types
                .push(types.get(reference.node.as_str()).copied().flatten());
            found.resolved &= reference.status == RefStatus::Resolved;
        }
        statics
    }

    /// The static a reference names, if it names one.
    fn target(&self, reference: &Ref) -> Option<&'a Definition> {
        let target = reference.target.as_ref()?;
        let definition = self.definitions.get(target.id.as_deref()?)?;
        (target.kind == TargetKind::Definition && definition.kind == DefinitionKind::Static)
            .then_some(definition)
    }

    fn demand(&self, definition: &Definition, ty: Option<&str>, need: Need) -> Demand {
        let stated = definition.extensions.get(&self.profile.section);
        let section = stated.and_then(|value| value.as_str());
        // A stated section this can't read leaves the whole demand unread.
        let need = match (stated, section) {
            (Some(_), None | Some("")) => Need::Unknown("section".into()),
            _ => need,
        };
        Demand {
            identity: definition.stable_identity.clone(),
            ty: ty.map(str::to_owned),
            need,
            section: section.map(str::to_owned),
        }
    }

    fn need(&self, found: &Referred, ty: Option<&'a str>) -> Need {
        if !found.resolved {
            return Need::Unknown("reference".into());
        }
        if found.definition.modifiers.iter().any(|m| m == "mutable") {
            return Need::Write(Basis::Declared);
        }
        match ty {
            Some(ty) => self.held(ty),
            None => Need::Unknown("type".into()),
        }
    }

    /// What the bytes of a value of this type need, following only what is stored inline, in
    /// the order members are written.
    ///
    /// Each type is read once however many members share it, so the work is bounded by the
    /// members the unit records, and nesting has no limit of its own. The first type found
    /// that changes through a shared reference decides, whatever was unread before it.
    fn held(&self, root: &'a str) -> Need {
        let mut walk = Walk::default();
        let mut next = Some(Member {
            name: String::new(),
            ty: root,
        });
        loop {
            if let Some(member) = next
                && let Some(ty) = walk.unseen(member.ty)
                && let Some(need) = walk.enter(member, self.inline(ty))
            {
                return need;
            }
            if walk.steps.is_empty() {
                break;
            }
            next = walk.next();
        }
        let unread = walk.unread;
        unread.map_or(Need::None, |ty| Need::Unknown(format!("type: {ty}")))
    }

    fn inline(&self, id: &str) -> Inline<'a> {
        let Some(ty) = self.types.get(id) else {
            return Inline::Unread;
        };
        if let Some(key) = ty.key.as_ref()
            && self.profile.shared_write.contains(key)
        {
            return Inline::Shared(key);
        }
        members(ty).map_or(Inline::Unread, Inline::Members)
    }
}

/// What a value of this type stores inline, if the unit says.
fn members(ty: &Type) -> Option<Vec<Member<'_>>> {
    let member = |(name, ty)| Member { name, ty };
    match ty.kind {
        // An address is stored here; what it points at is other storage.
        TypeKind::Integer
        | TypeKind::Float
        | TypeKind::Bool
        | TypeKind::Char
        | TypeKind::Reference
        | TypeKind::Pointer
        | TypeKind::Function => Some(Vec::new()),
        TypeKind::Record => {
            let fields = ty.fields.as_ref()?.iter();
            Some(fields.map(|f| member((f.name.clone(), &f.ty))).collect())
        }
        TypeKind::Tuple => {
            let items = ty.items.as_ref()?.iter().enumerate();
            Some(items.map(|(i, ty)| member((i.to_string(), ty))).collect())
        }
        TypeKind::Sequence if ty.fixed == Some(true) && ty.length.is_some_and(|n| n > 0) => {
            Some(vec![member(("[]".into(), ty.element.as_ref()?))])
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
