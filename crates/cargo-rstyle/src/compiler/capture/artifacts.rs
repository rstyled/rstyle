//! Match Cargo artifacts by the exact package, source spelling and target name.
use super::{Plan, Target, intended_mode};
use serde_json::Value;
use std::{borrow::Cow, collections::HashMap, path::Path};

type Key<'a> = (&'a str, Cow<'a, str>, &'a str);

fn key(target: &Target) -> Key<'_> {
    (
        &target.package,
        target.source.to_string_lossy(),
        &target.name,
    )
}

fn reported<'a>(unit: &'a Value, package: &str) -> Option<Key<'a>> {
    let target = &unit["target"];
    Some((
        unit[package].as_str()?,
        Cow::Borrowed(target["src_path"].as_str()?),
        target["name"].as_str()?,
    ))
}

pub(super) struct ArtifactIndex<'a> {
    pub(super) plan: &'a Plan,
    targets: HashMap<(&'a str, &'a str), Vec<usize>>,
    units: HashMap<Key<'a>, Vec<&'a Value>>,
}

impl<'a> ArtifactIndex<'a> {
    pub(super) fn new(plan: &'a Plan) -> Self {
        let mut targets: HashMap<_, Vec<_>> = HashMap::with_capacity(plan.targets.len());
        for (ordinal, target) in plan.targets.iter().enumerate() {
            let name = (target.package.as_str(), target.name.as_str());
            targets.entry(name).or_default().push(ordinal);
        }
        let mut units: HashMap<_, Vec<_>> = HashMap::with_capacity(plan.primary_units.len());
        for unit in plan.planned_units() {
            if let Some(id) = reported(unit, "pkg_id") {
                units.entry(id).or_default().push(unit);
            }
        }
        Self {
            plan,
            targets,
            units,
        }
    }

    pub(super) fn candidates<'b>(
        &'b self,
        package: &'b str,
        name: &'b str,
    ) -> impl Iterator<Item = (usize, &'a Target)> + 'b {
        let plan = self.plan;
        self.targets
            .get(&(package, name))
            .into_iter()
            .flatten()
            .map(move |&ordinal| (ordinal, &plan.targets[ordinal]))
    }

    pub(super) fn planned<'b>(&'b self, target: &'b Target) -> &'b [&'b Value] {
        self.units.get(&key(target)).map_or(&[], Vec::as_slice)
    }

    pub(super) fn target(&self, artifact: &Value) -> Option<&'a Target> {
        if artifact["reason"] != "compiler-artifact" {
            return None;
        }
        let (package, source, name) = reported(artifact, "package_id")?;
        self.candidates(package, name)
            .map(|(_, target)| target)
            .find(|target| target.source.to_string_lossy() == source)
    }

    pub(super) fn selected(&self, artifact: &Value) -> Option<&'a Target> {
        let target = self.target(artifact)?;
        let linked = artifact["filenames"].as_array().is_some_and(|files| {
            files
                .iter()
                .filter_map(Value::as_str)
                .any(|name| Path::new(name).extension().is_none_or(|ext| ext != "rmeta"))
        });
        let features = artifact["features"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        self.planned(target)
            .iter()
            .any(|unit| intended_mode(unit, linked, features))
            .then_some(target)
    }
}
