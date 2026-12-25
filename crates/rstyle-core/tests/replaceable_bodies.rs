//! A lowered program says when another body may run in its place, in the word of its producer.

use rstyle_core::advisory::runtime_bounds::Input;
use rstyle_core::runtime_bounds::Program;
use serde_json::{Value, json};

/// The program of `count`, written by `producer` with these modifiers.
fn program(producer: &str, modifiers: &[&str]) -> Program {
    let mut document: Value =
        serde_json::from_str(include_str!("../src/cpg/testdata/example.cpg.json")).unwrap();
    document["producer"]["name"] = json!(producer);
    let functions = document["unit"]["functions"].as_array_mut().unwrap();
    let count = functions
        .iter_mut()
        .find(|function| function["name"] == "count")
        .unwrap();
    count["signature"]["modifiers"] = json!(modifiers);
    let programs = rstyle_core::cpg::run_bounds(vec![document]).unwrap();
    let (_, input) = programs
        .into_iter()
        .find(|(identity, _)| identity.ends_with("::count"))
        .unwrap();
    let Input::Captured { program } = input else {
        panic!("expected a captured input: {input:?}");
    };
    program
}

#[test]
fn only_the_modifier_that_the_profile_names_makes_a_program_replaceable() {
    let plain = program("rstyle-driver", &[]);
    assert!(!plain.replaceable);
    let text = serde_json::to_value(&plain).unwrap();
    assert!(text.get("replaceable").is_none(), "{text}");
    for others in [["async"], ["const"], ["rust:foreign-abi"]] {
        assert!(!program("rstyle-driver", &others).replaceable, "{others:?}");
    }

    let marked = program("rstyle-driver", &["const", "rust:replaceable"]);
    let expected = Program {
        replaceable: true,
        ..program("rstyle-driver", &["const"])
    };
    assert_eq!(marked, expected);
    let text = serde_json::to_string(&marked).unwrap();
    assert_eq!(serde_json::from_str::<Program>(&text).unwrap(), marked);
    // The word belongs to one producer's profile.
    assert!(!program("another", &["rust:replaceable"]).replaceable);
}
