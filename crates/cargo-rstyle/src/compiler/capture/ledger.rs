//! Run-local routing through the exact frozen target table, never a digest.
use super::{Plan, Target};
use std::path::{Path, PathBuf};

pub(super) const SCHEMA: &str = "rstyle.capture-ledger/2";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TargetId(u32);

fn target_id(plan: &Plan, target: &Target) -> Result<TargetId, String> {
    lookup(plan, target, plan.targets.iter().enumerate())
}

fn lookup<'a>(
    plan: &Plan,
    target: &Target,
    candidates: impl Iterator<Item = (usize, &'a Target)>,
) -> Result<TargetId, String> {
    if plan.ledger_schema != SCHEMA {
        return Err("Unsupported capture ledger schema".into());
    }

    let mut matches = candidates.filter(|(_, entry)| *entry == target);
    let (index, _) = matches
        .next()
        .ok_or("Capture target is absent from frozen plan")?;
    if matches.next().is_some() {
        return Err("Duplicate capture target descriptor in frozen plan".into());
    }

    Ok(TargetId(
        u32::try_from(index).map_err(|_| "Oversized capture target table")?,
    ))
}

pub(in crate::compiler) fn path(
    plan: &Plan,
    root: &Path,
    target: &Target,
    test: bool,
) -> Result<PathBuf, String> {
    Ok(filename(root, target_id(plan, target)?, test))
}

pub(super) fn indexed_path(
    index: &super::ArtifactIndex<'_>,
    root: &Path,
    target: &Target,
    test: bool,
) -> Result<PathBuf, String> {
    let candidates = index.candidates(&target.package, &target.name);
    let id = lookup(index.plan, target, candidates)?;
    Ok(filename(root, id, test))
}

fn filename(root: &Path, id: TargetId, test: bool) -> PathBuf {
    let mode = if test { "test" } else { "check" };
    root.join(format!("unit-t{}-{mode}.json", id.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(package: &str) -> Target {
        Target {
            package: package.into(),
            manifest_dir: format!("/{package}").into(),
            package_context: None,
            source: format!("/{package}/lib.rs").into(),
            name: "library".into(),
            kind: vec!["lib".into()],
            test: true,
        }
    }

    fn plan(targets: Vec<Target>) -> Plan {
        Plan {
            document_encoding: Default::default(),
            driver_threads: std::num::NonZeroU8::MIN,
            workspace_all_targets: None,
            compiler_patterns: false,
            compiler_runtime_bounds: false,
            ledger_schema: SCHEMA.into(),
            root: "/run".into(),
            sysroot: "/sysroot".into(),
            driver: "/driver".into(),
            targets,
            compiler_identity: "compiler".into(),
            cargo_identity: "cargo".into(),
            primary_units: Vec::new(),
        }
    }

    #[test]
    fn routing_uses_exact_plan_ordinals_and_distinct_test_modes() {
        let plan = plan(vec![target("a"), target("b")]);
        let root = Path::new("/run");
        assert_eq!(
            path(&plan, root, &target("a"), false).unwrap(),
            root.join("unit-t0-check.json")
        );
        assert_eq!(
            path(&plan, root, &target("a"), true).unwrap(),
            root.join("unit-t0-test.json")
        );
        assert_eq!(
            path(&plan, root, &target("b"), false).unwrap(),
            root.join("unit-t1-check.json")
        );
        let mut changed = target("a");
        changed.kind = vec!["bin".into()];
        assert!(path(&plan, root, &changed, false).is_err());
        changed = target("a");
        changed.manifest_dir = "/different".into();
        assert!(path(&plan, root, &changed, false).is_err());
    }

    #[test]
    fn duplicate_descriptors_and_old_routing_schemas_fail() {
        let mut plan = plan(vec![target("a"), target("a")]);
        assert!(target_id(&plan, &target("a")).is_err());
        plan.targets.pop();
        plan.ledger_schema = "rstyle.capture-ledger/1".into();
        assert!(target_id(&plan, &target("a")).is_err());
    }

    #[test]
    fn duplicate_ledger_publication_is_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let path = path(
            &plan(vec![target("a")]),
            directory.path(),
            &target("a"),
            false,
        )
        .unwrap();
        super::super::reserve_ledger(&path).unwrap();
        assert!(super::super::reserve_ledger(&path).is_err());
    }

    #[test]
    fn a_capture_on_other_threads_or_by_a_driver_elsewhere_serves_this_one() {
        let one = plan(vec![target("a")]);
        let many = Plan {
            driver_threads: std::num::NonZeroU8::new(8).unwrap(),
            driver: "/elsewhere/driver".into(),
            ..one.clone()
        };
        assert!(one.same_capture(&many));
        let other = Plan {
            compiler_identity: "another compiler".into(),
            ..many
        };
        assert!(!one.same_capture(&other));
    }

    #[test]
    fn a_plan_with_other_units_serves_the_ones_it_planned_the_same() {
        let previous = plan(vec![target("a"), target("b")]);
        let edited = Target {
            manifest_dir: "/b/edited".into(),
            ..target("b")
        };
        let unit = |package: &str, profile: &str| serde_json::json!({"pkg_id": package, "profile": {"name": profile}, "platform": null});
        let previous = Plan {
            primary_units: vec![unit("a", "dev"), unit("b", "dev")],
            ..previous
        };
        let current = Plan {
            primary_units: vec![unit("a", "dev"), unit("b", "dev"), unit("c", "dev")],
            ..plan(vec![target("a"), edited, target("c")])
        };
        assert!(current.same_capture(&previous));
        let release = Plan {
            primary_units: vec![unit("a", "release"), unit("b", "release")],
            ..previous.clone()
        };
        assert!(!release.same_capture(&previous));
        assert_eq!(
            current.stale_packages(Some(&previous)),
            ["b", "c"].into_iter().collect()
        );
        assert!(previous.stale_packages(Some(&previous)).is_empty());
        assert_eq!(
            current.stale_packages(None),
            ["a", "b", "c"].into_iter().collect()
        );
    }
}
