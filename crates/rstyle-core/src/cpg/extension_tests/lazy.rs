//! Where a call runs a generator expression it's handed, in `summed`, which returns
//! `sum(x for x in xs)`, here with the generator's item `xs` instead. CPython unpacks a spread
//! where it's written when another argument passes values by position too, and otherwise runs the
//! generator at the call, once its other arguments are evaluated, so as where it's written only
//! when none of those writes a binding its code holds. `max` handed other values by position
//! compares the generator with them instead, and can return it unrun.

use super::{UNCONSUMED, comprehension};
use serde_json::{Value, json};

/// A node of `summed`'s call, of `kind`, holding `children`.
fn node(id: &str, kind: &str, children: &[&str]) -> Value {
    json!({"id": id, "kind": kind, "original_kind": kind, "children": children,
           "provenance": {"origin": "source"},
           "span": {"file": "file:comprehensions.py", "start": 569, "end": 587}})
}

/// An argument of the extension `name` holding `child`, named `member`, as a keyword is.
fn holding(id: &str, (name, member): (&str, Option<&str>), child: &str) -> Value {
    let mut made = node(id, "extension", &[child]);
    made["extension"] = json!(name);
    made["member"] = json!(member);
    made
}

/// `summed` with its generator's item `xs`, a local `y` its generator doesn't hold, and the
/// argument `f4.other` writing `written`.
fn declared(function: &mut Value, written: Option<&str>) {
    let local = json!({"id": "f4.s9", "name": "y", "kind": "local", "scope": "f4",
                       "mutable": true});
    function["symbols"].as_array_mut().unwrap().push(local);
    let accesses = function["accesses"].as_array_mut().unwrap();
    let item = accesses
        .iter_mut()
        .find(|it| it["node"] == "f4.n4")
        .unwrap();
    item["symbol"] = json!("f4.s0");
    let write = |symbol: &str| json!({"node": "f4.other", "symbol": symbol, "mode": "write"});
    accesses.extend(written.map(write));
}

/// `summed`'s call, writing `arguments` after its callee, with the nodes `added`.
fn written(function: &mut Value, arguments: &[&str], added: Vec<Value>) {
    let nodes = function["nodes"].as_array_mut().unwrap();
    nodes.extend(added);
    let call = nodes.iter_mut().find(|it| it["id"] == "f4.n8").unwrap();
    let children: Vec<&str> = std::iter::once("f4.n0")
        .chain(arguments.iter().copied())
        .collect();
    call["children"] = json!(children);
}

/// `summed`'s call made to the builtin `target`, binding its arguments as `bindings` says.
fn bound(function: &mut Value, target: &str, bindings: Value) {
    let refs = function["refs"].as_array_mut().unwrap();
    let reference = refs.iter_mut().find(|it| it["node"] == "f4.n8").unwrap();
    reference["target"]["id"] = json!(format!("def:py::builtins.{target}"));
    reference["arguments"] = bindings;
}

/// A call `summed` makes in place of its own: of the builtin `target`, writing `arguments` after
/// its callee, which add the nodes `added` and bind as `bindings` says, with the argument
/// `f4.other` writing `written`.
struct Call {
    target: &'static str,
    arguments: Vec<&'static str>,
    added: Vec<Value>,
    bindings: Value,
    written: Option<&'static str>,
}

impl Call {
    /// A call of `target` handed the generator expression, then `f4.other` by position.
    fn positional(target: &'static str, written: Option<&'static str>) -> Self {
        Self {
            target,
            arguments: vec!["f4.n7", "f4.other"],
            added: vec![node("f4.other", "identifier", &[])],
            bindings: json!([{"position": 0}, {"position": 1}]),
            written,
        }
    }

    /// A call of `target` handed the generator expression, then `f4.other` by the keyword
    /// `member`.
    fn keyword(target: &'static str, member: &str, written: Option<&'static str>) -> Self {
        let keyword = holding("f4.keyword", ("py:keyword", Some(member)), "f4.other");
        Self {
            target,
            arguments: vec!["f4.n7", "f4.keyword"],
            added: vec![node("f4.other", "identifier", &[]), keyword],
            bindings: json!([{"position": 0}, {"parameter": member, "value": "f4.other"}]),
            written,
        }
    }

    /// The call, with the generator expression unpacked by `*`.
    fn spread(mut self) -> Self {
        self.arguments[0] = "f4.star";
        self.added
            .push(holding("f4.star", ("py:star", None), "f4.n7"));
        self.bindings[0] = json!({"spread": "sequence", "position": 0});
        self
    }

    /// `summed`'s program, making this call.
    fn program(self) -> String {
        comprehension("summed", |function| {
            declared(function, self.written);
            written(function, &self.arguments, self.added);
            bound(function, self.target, self.bindings);
        })
    }
}

/// Whether a program runs `summed`'s generator expression where it's written.
fn in_place(program: &str) -> bool {
    let lowered = program.contains(r#""callee":"py:comprehension""#);
    lowered && !program.contains(UNCONSUMED)
}

/// `max` handed another value by position compares the generator with it, and can return it
/// unrun: `max((xs for x in xs), xs)`. Handed only keywords besides, it drains it:
/// `max((xs for x in xs), key=xs)`.
#[test]
fn max_drains_a_generator_only_when_no_other_value_is_passed_by_position() {
    let compared = Call::positional("max", None).program();
    assert!(compared.contains(UNCONSUMED), "{compared}");
    let keyed = Call::keyword("max", "key", None).program();
    assert!(in_place(&keyed), "{keyed}");
}

/// `sum` runs the generator at the call, once its other arguments are evaluated, so one of those
/// that writes a binding the generator reads leaves it unsupported:
/// `sum((xs for x in xs), (xs := []))`. One that writes another binding doesn't:
/// `sum((xs for x in xs), (y := []))`.
#[test]
fn a_generator_a_call_drains_runs_after_its_other_arguments() {
    let held = Call::positional("sum", Some("f4.s0")).program();
    assert!(held.contains(UNCONSUMED), "{held}");
    let other = Call::positional("sum", Some("f4.s9")).program();
    assert!(in_place(&other), "{other}");
}

/// A spread passing the only values passed by position is unpacked at the call, once the keywords
/// are evaluated: `sum(*(xs for x in xs), start=(xs := []))` is unsupported, and
/// `sum(*(xs for x in xs), start=xs)` runs in place. Among other values passed by position it's
/// unpacked where it's written, before those: `sum(*(xs for x in xs), (xs := []))` runs in place.
#[test]
fn a_spread_is_unpacked_where_it_is_written_only_among_values_passed_by_position() {
    let alone = Call::keyword("sum", "start", Some("f4.s0"))
        .spread()
        .program();
    assert!(alone.contains(UNCONSUMED), "{alone}");
    let read = Call::keyword("sum", "start", None).spread().program();
    assert!(in_place(&read), "{read}");
    let among = Call::positional("sum", Some("f4.s0")).spread().program();
    assert!(in_place(&among), "{among}");
}
