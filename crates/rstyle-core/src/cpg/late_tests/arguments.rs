//! Where a call runs a generator expression, by how it's handed it. CPython unpacks a spread
//! where it's written when another argument passes values by position, and otherwise at the call,
//! once its keywords are evaluated. `max` handed other values by position compares the generator
//! with them, and can return it unrun. The function is `summed`, which returns
//! `sum(x for x in xs)`, with the generator's item `xs` instead.

use super::{access, derived, node, run_after, sources};
use serde_json::{Value, json};

/// The write `xs := []`, an argument by itself or held by `argument`.
fn later(argument: Option<Value>) -> (Vec<Value>, Vec<Value>) {
    let write = node("f4.later", "identifier", &[]);
    let nodes = [Some(write), argument].into_iter().flatten().collect();
    (nodes, vec![access("f4.later", "f4.s0", "write")])
}

/// A node of the extension `name` that holds `child`, named `member`, as a keyword is.
fn extension(id: &str, (name, member): (&str, Option<&str>), child: &str) -> Value {
    let mut made = node(id, "extension", &[child]);
    made["extension"] = json!(name);
    made["member"] = json!(member);
    made
}

/// A keyword argument passing `xs := []`, named `member`, or a `**` without one.
fn later_keyword(member: Option<&str>) -> (Vec<Value>, Vec<Value>) {
    let keyword = extension("f4.keyword", ("py:keyword", member), "f4.later");
    later(Some(keyword))
}

/// `*(xs for x in xs)`.
fn star() -> Value {
    extension("f4.wrapper", ("py:star", None), "f4.n7")
}

/// `summed`, with the generator's item `xs`, and `edit` made to the call's reference.
fn edited(function: &mut Value, edit: impl FnOnce(&mut Value)) {
    for read in function["accesses"].as_array_mut().unwrap() {
        if read["node"] == "f4.n4" {
            read["symbol"] = json!("f4.s0");
        }
    }
    let refs = function["refs"].as_array_mut().unwrap();
    edit(refs.iter_mut().find(|it| it["node"] == "f4.n8").unwrap());
}

/// `summed`, which passes its generator in `wrapper`, an argument holding it, with `arguments`
/// written after it.
fn wrap(function: &mut Value, wrapper: Value, arguments: (Vec<Value>, Vec<Value>)) {
    run_after(function, ("f4.n7", "f4.n8"), (vec![wrapper], Vec::new()));
    run_after(function, ("f4.wrapper", "f4.n8"), arguments);
    let nodes = function["nodes"].as_array_mut().unwrap();
    let call = nodes.iter_mut().find(|it| it["id"] == "f4.n8").unwrap();
    call["children"]
        .as_array_mut()
        .unwrap()
        .retain(|it| it != "f4.n7");
}

/// What the generator's read of `xs` sees once `summed` passes it in `wrapper`, with `arguments`
/// written after it, and `edit` made to the call's reference.
fn wrapped(
    wrapper: Value,
    arguments: (Vec<Value>, Vec<Value>),
    edit: impl FnOnce(&mut Value),
) -> (Vec<String>, bool) {
    let flow = derived("summed", |function| {
        wrap(function, wrapper, arguments);
        edited(function, edit);
    });
    sources(&flow, "f4.n4")
}

/// A spread no other argument passes values by position with is unpacked by the call once its
/// keywords are evaluated, so the generator reads what they write: in
/// `sum(*(xs for x in xs), start=(xs := []))`, with `**` instead, or on a receiver, which passes
/// no value by position.
#[test]
fn a_lone_spread_is_unpacked_once_the_keywords_are_evaluated() {
    let seen = (vec!["f4.later".to_owned()], false);
    let named = json!([{"spread": "sequence", "position": 0},
                       {"parameter": "start", "value": "f4.later"}]);
    let by_name = wrapped(star(), later_keyword(Some("start")), |call| {
        call["arguments"] = named;
    });
    assert_eq!(by_name, seen);
    let mapping = json!([{"spread": "sequence", "position": 0}, {"spread": "mapping"}]);
    let by_mapping = wrapped(star(), later_keyword(None), |call| {
        call["arguments"] = mapping;
    });
    assert_eq!(by_mapping, seen);
    let received = json!([{"position": 0}, {"spread": "sequence", "position": 1},
                          {"parameter": "start", "value": "f4.later"}]);
    let on_receiver = wrapped(star(), later_keyword(Some("start")), |call| {
        call["dispatch"] = json!("method");
        call["arguments"] = received;
    });
    assert_eq!(on_receiver, seen);
}

/// A spread another argument passes values by position with is unpacked where it's written,
/// before that argument: `sum(*(xs for x in xs), (xs := []))` reads `xs` as it was. A generator
/// a keyword passes isn't unpacked at all, and can run anywhere once it's made.
#[test]
fn a_spread_among_values_passed_by_position_is_unpacked_where_it_is_written() {
    let positional = json!([{"spread": "sequence", "position": 0}, {}]);
    let unpacked = wrapped(star(), later(None), |call| {
        call["arguments"] = positional;
    });
    assert_eq!(unpacked, (vec!["f4.entry".to_owned()], false));

    let held = extension("f4.wrapper", ("py:keyword", Some("start")), "f4.n7");
    let named = json!([{"parameter": "start", "value": "f4.n7"},
                       {"parameter": "y", "value": "f4.later"}]);
    let kept = wrapped(held, later_keyword(Some("y")), |call| {
        call["arguments"] = named;
    });
    let anywhere = vec!["f4.entry".to_owned(), "f4.later".to_owned()];
    assert_eq!(kept, (anywhere, false));
}

/// `max` handed another value by position compares the generator with it, and can return it
/// unrun, so it can run anywhere once it's made: `max((xs for x in xs), (xs := []))`, which binds
/// each argument the number it's written at. Handed only keywords besides, it drains it:
/// `max((xs for x in xs), default=(xs := []))`.
#[test]
fn max_drains_a_generator_only_when_no_other_value_is_passed_by_position() {
    let maximum = |arguments: (Vec<Value>, Vec<Value>), bindings: Value| {
        let flow = derived("summed", |function| {
            run_after(function, ("f4.n7", "f4.n8"), arguments);
            edited(function, |call| {
                call["target"]["id"] = json!("def:py::builtins.max");
                call["arguments"] = bindings;
            });
        });
        sources(&flow, "f4.n4")
    };
    let compared = maximum(later(None), Value::Null);
    let anywhere = vec!["f4.entry".to_owned(), "f4.later".to_owned()];
    assert_eq!(compared, (anywhere, false));

    let defaulted = json!([{"position": 0}, {"parameter": "default", "value": "f4.later"}]);
    let drained = maximum(later_keyword(Some("default")), defaulted);
    assert_eq!(drained, (vec!["f4.later".to_owned()], false));
}
