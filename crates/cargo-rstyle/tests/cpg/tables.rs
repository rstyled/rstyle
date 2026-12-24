//! A unit's tables name each definition and type once, with one record, whichever function
//! of the crate reaches it first: a store packing a crate's documents together merges them.

use super::*;

/// The documents `cpg emit` writes for a crate named `tables` whose library is `source`.
fn emitted(source: &str) -> Vec<Value> {
    emit_files(source, &[])
}

fn emit_files(source: &str, modules: &[(&str, &str)]) -> Vec<Value> {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "Cargo.toml",
        "[package]\nname = \"tables\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n",
    );
    write("src/lib.rs", source);
    for (path, text) in modules {
        write(path, text);
    }
    let out = dir.path().join("cpg");
    let emit = rstyle(
        dir.path(),
        &["rstyle", "cpg", "emit", "--out", out.to_str().unwrap()],
    );
    assert_eq!(emit.status.code(), Some(0), "{emit:?}");
    parsed(&documents_in(&out))
}

/// Every record of one table in the documents for `source`.
fn table(source: &str, name: &str) -> Vec<Value> {
    emitted(source)
        .iter()
        .flat_map(|document| document["unit"][name].as_array().unwrap().clone())
        .collect()
}

#[test]
fn a_module_and_a_function_of_one_path_are_two_definitions() {
    // `use analyze::{self}` names the module alone, as an import of the path from another
    // module of rstyle named both before the module got its own ID.
    let source = "pub mod analyze {\n    pub fn inner() -> u8 {\n        1\n    }\n}\n\npub fn analyze() -> u8 {\n    analyze::inner()\n}\n\npub mod user {\n    use super::analyze::{self as module};\n\n    pub fn call() -> u8 {\n        module::inner() + super::analyze()\n    }\n}\n";
    let definitions = table(source, "definitions");
    let kinds = |id: &str| -> Vec<String> {
        definitions
            .iter()
            .filter(|record| record["id"] == id)
            .map(|record| record["kind"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        kinds("def:tables::analyze"),
        ["function"],
        "{definitions:#?}"
    );
    assert_eq!(
        kinds("def:tables::analyze#type"),
        ["module"],
        "{definitions:#?}"
    );
}

#[test]
fn closures_of_one_macro_call_have_their_own_types() {
    // Each call of `one!` writes its closure where the macro does, so both are spelled alike.
    let source = "macro_rules! one {\n    () => {\n        || 1u8\n    };\n}\n\npub fn first() -> u8 {\n    one!()()\n}\n\npub fn second() -> u8 {\n    one!()()\n}\n";
    let closures: Vec<Value> = table(source, "types")
        .into_iter()
        .filter(|record| record["kind"] == "closure")
        .collect();
    let ids: std::collections::BTreeSet<&str> = closures
        .iter()
        .map(|record| record["id"].as_str().unwrap())
        .collect();
    let definitions: std::collections::BTreeSet<&str> = closures
        .iter()
        .map(|record| record["definition"].as_str().unwrap())
        .collect();
    assert_eq!(definitions.len(), 2, "{closures:#?}");
    assert_eq!(ids.len(), 2, "{closures:#?}");
}

#[test]
fn types_declared_in_blocks_of_one_function_have_their_own_ids() {
    let source = "pub fn both() -> u16 {\n    let a = {\n        struct Field(u8);\n        Field(1).0 as u16\n    };\n    let b = {\n        struct Field(u16);\n        Field(2).0\n    };\n    a + b\n}\n";
    let fields: Vec<Value> = table(source, "types")
        .into_iter()
        .filter(|record| {
            record["spelling"]
                .as_str()
                .is_some_and(|s| s.ends_with("Field"))
        })
        .collect();
    let ids: std::collections::BTreeSet<&str> = fields
        .iter()
        .map(|record| record["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 2, "{fields:#?}");
}

#[test]
fn a_type_first_met_under_a_late_bound_lifetime_is_judged_as_any_other() {
    // The signature binds the elided lifetime its result's tuple holds, which the spelling
    // `Option<&str>` doesn't show; `Copy` and drop don't depend on lifetimes, so the record
    // says what it would anywhere else.
    let source =
        "pub fn split(text: &str) -> (usize, &str, Option<&str>) {\n    (0, text, None)\n}\n";
    let option: Vec<Value> = table(source, "types")
        .into_iter()
        .filter(|record| record["id"] == "type:std::option::Option<&str>")
        .collect();
    assert!(!option.is_empty(), "no Option<&str> record");
    for record in &option {
        let modifiers = record["modifiers"].as_array().cloned().unwrap_or_default();
        assert!(modifiers.contains(&json!("rust:copy")), "{record:#}");
    }
}

#[test]
fn closure_types_distinguish_const_arguments_of_one_definition() {
    // The driver emits a separate document for the caller. Each document must
    // give the closure the same definition and distinguish its result types.
    let source = r#"
pub mod caller;

pub fn rows<const N: usize>(items: &[u8]) -> impl Iterator<Item = [u8; N]> {
    items.iter().map(|row| [*row; N])
}
"#;
    let caller = r#"
pub fn read(items: &[u8]) {
    for [_, _] in super::rows(items) {}
    for [_, _, _] in super::rows(items) {}
}
"#;
    let documents = emit_files(source, &[("src/caller.rs", caller)]);
    let mut ids = std::collections::BTreeMap::new();
    for document in &documents {
        for record in document["unit"]["types"].as_array().unwrap() {
            if record["kind"] == "closure" {
                assert_eq!(record["definition"], "def:tables::rows::{closure#0}");
                ids.insert(
                    record["result"].as_str().unwrap(),
                    record["id"].as_str().unwrap(),
                );
            }
        }
    }
    assert_ne!(ids["type:[u8; N]"], ids["type:[u8; 2]"]);
    assert_ne!(ids["type:[u8; 2]"], ids["type:[u8; 3]"]);
    assert_ne!(ids["type:[u8; N]"], ids["type:[u8; 3]"]);
}

#[test]
fn saved_results_follow_callee_edits_and_declaration_values() {
    use rstyle_core::cpg::bounds::ExactValue;
    use rstyle_core::cpg::model::Document;
    use rstyle_core::cpg::records::Demand;
    use rstyle_core::cpg::store::facts::FunctionFacts;

    let source = "const OFFSET: i32 = 1;\nconst fn combine(x:i32, y:i32)->i32 { x-y }\npub fn probe()->i32 { combine(5,3) + OFFSET }\n";
    let mut documents = emitted(source);
    assert_eq!(documents.len(), 1);
    let mut doc: Document = serde_json::from_value(documents.pop().unwrap()).unwrap();
    let store = tempfile::tempdir().unwrap();
    let check = |doc: &Document, expected: &str, reused: bool| {
        let demand = Demand {
            values: true,
            ..Demand::default()
        };
        let facts = FunctionFacts::new(store.path(), "test-build", demand, false);
        let rows = facts.records(doc, None).unwrap();
        let caller = rows.iter().find(|r| r.name == "probe").unwrap();
        let exact = caller.exact_values.as_ref().unwrap().get(&caller.root);
        assert_eq!(exact, Some(&ExactValue::Integer(expected.into())));
        let hits = facts.finish().unwrap().reused;
        assert_eq!(hits, if reused { rows.len() } else { 0 });
    };
    check(&doc, "3", false);
    check(&doc, "3", true);

    // Hold every source span and the entire caller fixed. Only one dependency changes.
    let functions = doc.unit.as_mut().unwrap().functions.as_mut().unwrap();
    let callee = functions.iter_mut().find(|f| f.name == "combine").unwrap();
    let op = callee
        .nodes
        .iter_mut()
        .find(|n| n.operator.as_deref() == Some("sub"))
        .unwrap();
    op.operator = Some("add".into());
    check(&doc, "9", false);
    check(&doc, "9", true);

    let constants = &mut doc.unit.as_mut().unwrap().values;
    assert_eq!(constants.len(), 1);
    constants[0].value.value = Some("2".into());
    check(&doc, "10", false);
    check(&doc, "10", true);
}

#[test]
fn saved_initialization_requires_the_same_storage_and_coverage() {
    use rstyle_core::cpg::model::{Document, Status};
    use rstyle_core::cpg::records::Demand;
    use rstyle_core::cpg::store::facts::FunctionFacts;

    let source = "pub fn probe(b: bool) -> u8 { let n: u8; if b { n = 7; } else { n = 9; } n }\n";
    let mut documents = emitted(source);
    assert_eq!(documents.len(), 1);
    let mut doc: Document = serde_json::from_value(documents.pop().unwrap()).unwrap();
    let store = tempfile::tempdir().unwrap();
    let check = |doc: &Document, expected: usize| {
        let demand = Demand {
            flow: true,
            ..Demand::default()
        };
        for hits in [0, 1] {
            let facts = FunctionFacts::new(store.path(), "test-build", demand, false);
            let rows = facts.records(doc, None).unwrap();
            assert_eq!(rows.len(), 1);
            let flow = rows[0].flow.as_ref().unwrap();
            assert_eq!(flow.local_initialization.len(), expected);
            if let Some(read) = flow.local_initialization.values().next() {
                assert!(read.entry.may_be_uninitialized);
                assert_eq!(read.entry, read.after_binding);
                assert!(!read.before_read.may_be_uninitialized);
                assert_eq!(read.before_read.writes.len(), 2);
            }
            assert_eq!(facts.finish().unwrap().reused, hits);
        }
    };
    check(&doc, 1);
    // Change one storage fact without touching the source or any flow edge.
    let bodies = doc.unit.as_mut().unwrap().functions.as_mut().unwrap();
    let place = &mut bodies[0].places[0];
    assert_eq!(place.escapes, Some(false));
    place.escapes = Some(true);
    check(&doc, 0);

    doc.unit.as_mut().unwrap().functions.as_mut().unwrap()[0].places[0].escapes = Some(false);
    doc.coverage
        .capabilities
        .get_mut("evaluation-order")
        .unwrap()
        .status = Status::Unknown;
    check(&doc, 0);
}

const ARGUMENTS: &str = r#"
unsafe extern "C" fn number(_first: i32, mut tail: ...) {
    let _ = unsafe { tail.next_arg::<i32>() };
}
unsafe extern "C" fn callback(_first: i32, mut tail: ...) {
    let _ = unsafe { tail.next_arg::<*const fn(&'static ())>() };
}
pub unsafe fn read() { unsafe { number(3i32, 7i32) } }
pub unsafe fn compared(p: *const fn(&'static ())) { unsafe { callback(3i32, p) } }
"#;

/// A store keeps whole records, so a fact that a run did not ask for must stay out of them.
#[test]
fn a_run_without_values_reports_no_fact_about_arguments() {
    use rstyle_core::cpg::records::{Demand, records};

    for value in emitted(ARGUMENTS) {
        let supported = value["unit"]["target"]["triple"] == "aarch64-unknown-linux-gnu";
        let document = serde_json::from_value(value).unwrap();
        let found = |values| {
            let demand = Demand {
                graphs: true,
                bounds: true,
                values,
                flow: true,
                defects: true,
            };
            let rows = records(&document, demand).unwrap();
            let reads = rows.iter().filter(|r| r.argument_reads.is_some());
            let pairs = rows.iter().filter(|r| r.argument_type_pair.is_some());
            [reads.count(), pairs.count()]
        };
        assert_eq!(found(true), [usize::from(supported); 2]);
        assert_eq!(found(false), [0; 2]);
    }
}
