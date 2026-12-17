//! What a read in a generator expression's code sees: what reaches where the code runs, which is
//! where what the expression makes is consumed. The document is rstyle-py's for
//! `testdata/comprehensions.py`, where `stored` keeps `(x for x in xs)` in `pending` and returns
//! `sum(pending)`, and `summed` returns `sum(x for x in xs)`.

use super::flow::{Derived, derive};
use super::model::Document;
use super::tree::Tables;
use serde_json::{Value, json};

mod arguments;

const COMPREHENSIONS: &str = include_str!("testdata/comprehensions-py.cpg.json");

/// The flow core derives of the function named `name` once `change` edits it, in a unit that
/// defines `next` too.
fn derived(name: &str, change: impl FnOnce(&mut Value)) -> Derived {
    let mut document: Value = serde_json::from_str(COMPREHENSIONS).unwrap();
    let next = json!({"id": "def:py::builtins.next", "stable_identity": "py::builtins.next",
                      "kind": "function", "name": "builtins.next", "scope": "library",
                      "standard": true, "operation": "py:next"});
    document["unit"]["definitions"]
        .as_array_mut()
        .unwrap()
        .push(next);
    let functions = document["unit"]["functions"].as_array_mut().unwrap();
    change(functions.iter_mut().find(|f| f["name"] == name).unwrap());
    let document: Document = serde_json::from_value(document).unwrap();
    let unit = document.unit.as_ref().unwrap();
    let functions = unit.functions.as_deref().unwrap();
    let function = functions.iter().find(|f| f.name == name).unwrap();
    derive(&document.coverage, function, &Tables::new(unit).unwrap())
}

/// Where each write the read at `read` can see is, in order, and whether any of them is
/// approximate.
fn sources(flow: &Derived, read: &str) -> (Vec<String>, bool) {
    let edges = flow.data.as_deref().unwrap_or_default();
    let edges = edges.iter().filter(|edge| edge.target == read);
    let approximate = edges.clone().any(|edge| edge.approximate);
    let mut found: Vec<String> = edges.map(|edge| edge.source.clone()).collect();
    found.sort();
    (found, approximate)
}

fn node(id: &str, kind: &str, children: &[&str]) -> Value {
    json!({"id": id, "kind": kind, "original_kind": kind, "children": children,
           "provenance": {"origin": "source"}})
}

fn access(node: &str, symbol: &str, mode: &str) -> Value {
    json!({"node": node, "symbol": symbol, "mode": mode})
}

/// Runs `nodes` in order right after `after`, the last of them a child of `parent`, with
/// `accesses`.
fn run_after(function: &mut Value, (after, parent): (&str, &str), new: (Vec<Value>, Vec<Value>)) {
    let (nodes, accesses) = new;
    let ids: Vec<Value> = nodes.iter().map(|node| node["id"].clone()).collect();
    let all = function["nodes"].as_array_mut().unwrap();
    all.extend(nodes);
    let parent = all.iter_mut().find(|node| node["id"] == parent).unwrap();
    let last = ids.last().unwrap().clone();
    parent["children"].as_array_mut().unwrap().push(last);
    function["accesses"]
        .as_array_mut()
        .unwrap()
        .extend(accesses);
    let edges = function["cfg"]["edges"].as_array_mut().unwrap();
    let edge = edges
        .iter_mut()
        .find(|edge| edge["source"] == after)
        .unwrap();
    let next = std::mem::replace(&mut edge["target"], ids[0].clone());
    let targets = ids[1..].iter().chain([&next]);
    for (at, (source, target)) in ids.iter().zip(targets).enumerate() {
        let id = format!("{after}.then{at}");
        edges.push(json!({"id": id, "source": source, "target": target, "kind": "normal"}));
    }
}

/// The read at `at` reads `symbol` instead.
fn reads(function: &mut Value, at: &str, symbol: &str) {
    for read in function["accesses"].as_array_mut().unwrap() {
        if read["node"] == at {
            read["symbol"] = json!(symbol);
        }
    }
    for reference in function["refs"].as_array_mut().unwrap() {
        if reference["node"] == at {
            reference["target"]["id"] = json!(symbol);
        }
    }
}

/// `stored`, with the generator's item `xs` too: `pending = (xs for x in xs)`.
fn item_xs(function: &mut Value) {
    reads(function, "f6.n3", "f6.s0");
}

/// `stored`, with the generator's item `xs`, which is written again once the generator is made:
/// `pending = (xs for x in xs); xs = []; return sum(pending)`.
fn rewritten(function: &mut Value) {
    item_xs(function);
    cleared(function, "f6.n8");
}

/// `xs = []` right after `after`.
fn cleared(function: &mut Value, after: &str) {
    let write = (
        vec![node("f6.later", "identifier", &[])],
        vec![access("f6.later", "f6.s0", "write")],
    );
    run_after(function, (after, "f6.n14"), write);
}

/// `stored`'s call takes `pending` to `next` instead.
fn advanced(function: &mut Value) {
    for reference in function["refs"].as_array_mut().unwrap() {
        if reference["node"] == "f6.n9" || reference["node"] == "f6.n11" {
            reference["target"]["id"] = json!("def:py::builtins.next");
        }
    }
}

/// Declares the local `name` as `id`, which `at` binds.
fn declare(function: &mut Value, (id, name, at): (&str, &str, &str)) {
    let symbol = json!({"id": id, "name": name, "kind": "local", "scope": "f6", "node": at,
                        "mutable": false});
    function["symbols"].as_array_mut().unwrap().push(symbol);
}

/// `(item for y in iterated)`, with IDs under `id`, in the order the flow runs it once
/// `iterated` has: its loop binds `y`, `item` runs, the last of its nodes what the loop yields,
/// and the generator is made. Its nodes, and its loop's write.
fn generator(id: &str, (iterated, y): (&str, &str), item: Vec<Value>) -> (Vec<Value>, Value) {
    let [head, bind, element, body, made] =
        ["for", "bind", "element", "body", "made"].map(|part| format!("{id}.{part}"));
    let yielded = item.last().unwrap()["id"].as_str().unwrap().to_owned();
    let mut lazy = node(&made, "extension", &[head.as_str()]);
    lazy["extension"] = json!("py:comprehension");
    lazy["modifiers"] = json!(["py:lazy"]);
    let mut nodes = vec![
        node(&head, "for", &[bind.as_str(), iterated, body.as_str()]),
        node(&bind, "pattern_binding", &[]),
    ];
    nodes.extend(item);
    nodes.extend([
        node(&element, "expression_statement", &[yielded.as_str()]),
        node(&body, "block", &[element.as_str()]),
        lazy,
    ]);
    (nodes, access(&bind, y, "write"))
}

/// `(item for y in iterated)`, as `generator` makes it under `f6.feeding`, with what it
/// accesses: its loop's write of the local `y`, and what `item` does.
fn feeding(
    function: &mut Value,
    iterated: &str,
    (item, accessed): (Vec<Value>, Vec<Value>),
) -> (Vec<Value>, Vec<Value>) {
    declare(function, ("f6.s4", "y", "f6.feeding.bind"));
    let (nodes, bound) = generator("f6.feeding", (iterated, "f6.s4"), item);
    (nodes, [bound].into_iter().chain(accessed).collect())
}

/// The item `y`, as its loop binds it.
fn yielding() -> (Vec<Value>, Vec<Value>) {
    let read = access("f6.y", "f6.s4", "read");
    (vec![node("f6.y", "identifier", &[])], vec![read])
}

/// `stored`, with the generator's item `xs`, where the call drains instead a generator that
/// takes `pending`'s items, and `xs` is written again once both are made:
/// `fed = (item for y in pending); xs = []; return sum(fed)`.
fn fed(function: &mut Value, item: (Vec<Value>, Vec<Value>)) {
    item_xs(function);
    declare(function, ("f6.s3", "fed", "f6.fed"));
    let (made, mut accesses) = feeding(function, "f6.from", item);
    let declaration = node(
        "f6.feed",
        "local_declaration",
        &["f6.fed", "f6.feeding.made"],
    );
    let mut nodes = vec![node("f6.from", "identifier", &[])];
    nodes.extend(made);
    nodes.extend([node("f6.fed", "pattern_binding", &[]), declaration]);
    accesses.extend([
        access("f6.from", "f6.s2", "read"),
        access("f6.fed", "f6.s3", "write"),
    ]);
    run_after(function, ("f6.n8", "f6.n14"), (nodes, accesses));
    cleared(function, "f6.feed");
    reads(function, "f6.n10", "f6.s3");
}

/// `rewritten`, where `pending` holds instead a generator whose loop takes the first one's items
/// right where it's made: `pending = (y for y in (xs for x in xs))`.
fn fed_inline(function: &mut Value) {
    rewritten(function);
    let made = feeding(function, "f6.n6", yielding());
    run_after(function, ("f6.n6", "f6.n8"), made);
    let nodes = function["nodes"].as_array_mut().unwrap();
    let declaration = nodes.iter_mut().find(|n| n["id"] == "f6.n8").unwrap();
    let children = declaration["children"].as_array_mut().unwrap();
    children.retain(|child| *child != "f6.n6");
}

/// The item `next(y for _ in xs)`: a generator of the loop's `y` that a call advances right
/// where it's made.
fn advancing(function: &mut Value) -> (Vec<Value>, Vec<Value>) {
    declare(function, ("f6.s5", "_", "f6.inner.bind"));
    let call = json!({"node": "f6.advance", "status": "resolved", "dispatch": "static",
                      "target": {"kind": "definition", "id": "def:py::builtins.next"}});
    function["refs"].as_array_mut().unwrap().push(call);
    let read = node("f6.inner.y", "identifier", &[]);
    let (inner, bound) = generator("f6.inner", ("f6.over", "f6.s5"), vec![read]);
    let mut nodes = vec![node("f6.over", "identifier", &[])];
    nodes.extend(inner);
    nodes.extend([
        node("f6.next", "identifier", &[]),
        node("f6.advance", "call", &["f6.next", "f6.inner.made"]),
    ]);
    let accesses = vec![
        access("f6.over", "f6.s0", "read"),
        bound,
        access("f6.inner.y", "f6.s4", "read"),
    ];
    (nodes, accesses)
}

/// A generator another's loop takes its items from runs where that one runs, though that one's
/// own code reads nothing it reads: where a call drains that one, whether a local holds the
/// first or the loop takes it right where it's made, or anywhere once that one is made, where
/// the call could keep it.
#[test]
fn a_generator_another_takes_items_from_reads_what_reaches_where_that_one_runs() {
    let later = (vec!["f6.later".to_owned()], false);
    let drained = derived("stored", |function| fed(function, yielding()));
    assert_eq!(sources(&drained, "f6.n3"), later);
    let inline = derived("stored", fed_inline);
    assert_eq!(sources(&inline, "f6.n3"), later);

    let kept = derived("stored", |function| {
        fed(function, yielding());
        let refs = function["refs"].as_array_mut().unwrap();
        let call = refs.iter_mut().find(|r| r["node"] == "f6.n11").unwrap();
        call["target"]["id"] = json!("def:py::comprehensions.summed");
    });
    let either = vec!["f6.entry".to_owned(), "f6.later".to_owned()];
    assert_eq!(sources(&kept, "f6.n3"), (either, false));
}

/// A generator in another's code reads what that one's loop binds, its own, where the call that
/// advances it runs, and what the rest of the function reads or writes where that one runs:
/// `fed = (next(y for _ in xs) for y in pending)`.
#[test]
fn a_generator_in_another_reads_its_loop_binding_where_it_runs() {
    let nested = derived("stored", |function| {
        let item = advancing(function);
        fed(function, item);
    });
    let bound = (vec!["f6.feeding.bind".to_owned()], false);
    assert_eq!(sources(&nested, "f6.inner.y"), bound);
    let later = (vec!["f6.later".to_owned()], false);
    assert_eq!(sources(&nested, "f6.n3"), later);
}

/// A generator a local holds reads, of what the rest of its function shares, what reaches where
/// a call drains it, a call to `next` advances it or a loop takes its items: the write once it's
/// made. What it iterates is evaluated where it's made, and its own variable is its own.
#[test]
fn a_generator_reads_what_reaches_where_it_is_consumed() {
    let made = derived("stored", |_| {});
    assert_eq!(sources(&made, "f6.n3"), (vec!["f6.n2".to_owned()], false));
    let kept = derived("stored", item_xs);
    assert_eq!(
        sources(&kept, "f6.n3"),
        (vec!["f6.entry".to_owned()], false)
    );

    let later = (vec!["f6.later".to_owned()], false);
    let drained = derived("stored", rewritten);
    assert_eq!(sources(&drained, "f6.n3"), later);
    assert_eq!(
        sources(&drained, "f6.n1"),
        (vec!["f6.entry".to_owned()], false)
    );
    let next = derived("stored", |function| {
        rewritten(function);
        advanced(function);
    });
    assert_eq!(sources(&next, "f6.n3"), later);
    let looped = derived("stored", |function| {
        rewritten(function);
        let nodes = function["nodes"].as_array_mut().unwrap();
        let call = nodes.iter_mut().find(|n| n["id"] == "f6.n11").unwrap();
        call["kind"] = json!("for");
    });
    assert_eq!(sources(&looped, "f6.n3"), later);
}

/// A generator its local hands on, or hands to a call that could keep it, can run anywhere once
/// it's made: what it reads can be what was there, or anything written after.
#[test]
fn a_generator_that_can_be_kept_reads_anything_after_it_is_made() {
    let either = (vec!["f6.entry".to_owned(), "f6.later".to_owned()], false);
    let aliased = derived("stored", |function| {
        rewritten(function);
        function["symbols"].as_array_mut().unwrap().push(json!({
            "id": "f6.s3", "name": "other", "kind": "local", "scope": "f6", "node": "f6.other",
            "mutable": false}));
        let nodes = vec![
            node("f6.alias", "identifier", &[]),
            node("f6.other", "pattern_binding", &[]),
            node("f6.copy", "local_declaration", &["f6.other", "f6.alias"]),
        ];
        let accesses = vec![
            access("f6.alias", "f6.s2", "read"),
            access("f6.other", "f6.s3", "write"),
        ];
        run_after(function, ("f6.later", "f6.n14"), (nodes, accesses));
    });
    assert_eq!(sources(&aliased, "f6.n3"), either);

    let call = |change: fn(&mut Value)| {
        derived("stored", |function| {
            rewritten(function);
            let refs = function["refs"].as_array_mut().unwrap();
            change(refs.iter_mut().find(|r| r["node"] == "f6.n11").unwrap());
        })
    };
    let own = call(|call| call["target"]["id"] = json!("def:py::comprehensions.summed"));
    assert_eq!(sources(&own, "f6.n3"), either);
    let keyword = call(|call| call["arguments"] = json!([{"parameter": "iterable"}]));
    assert_eq!(sources(&keyword, "f6.n3"), either);
}

/// A call evaluates the arguments after a generator before it drains it, so the generator reads
/// what they write: `sum((xs for x in xs), xs := [])`.
#[test]
fn a_generator_a_call_drains_reads_what_its_later_arguments_write() {
    let started = derived("summed", |function| {
        for read in function["accesses"].as_array_mut().unwrap() {
            if read["node"] == "f4.n4" {
                read["symbol"] = json!("f4.s0");
            }
        }
        let write = (
            vec![node("f4.start", "identifier", &[])],
            vec![access("f4.start", "f4.s0", "write")],
        );
        run_after(function, ("f4.n7", "f4.n8"), write);
    });
    assert_eq!(
        sources(&started, "f4.n4"),
        (vec!["f4.start".to_owned()], false)
    );
    assert_eq!(
        sources(&started, "f4.n2"),
        (vec!["f4.entry".to_owned()], false)
    );
}

/// A write in a generator's code happens where it's consumed, which no edge shows, so what the
/// binding reaches is approximate, and the flow says why.
#[test]
fn a_binding_lazy_code_writes_is_approximate() {
    let walrus = derived("stored", |function| {
        rewritten(function);
        let accesses = function["accesses"].as_array_mut().unwrap();
        accesses.push(access("f6.n4", "f6.s0", "write"));
    });
    let (_, approximate) = sources(&walrus, "f6.n1");
    assert!(approximate);
    let reason = "xs is written in lazy code, which runs where its value is consumed";
    assert!(
        walrus.reasons.iter().any(|it| it == reason),
        "{:?}",
        walrus.reasons
    );
    let (_, approximate) = sources(&derived("stored", rewritten), "f6.n1");
    assert!(!approximate);
}

/// Makes the read at `at` read `symbol` instead, as its reference says too.
fn read_instead(function: &mut Value, (at, symbol): (&str, &str)) {
    for read in function["accesses"].as_array_mut().unwrap() {
        if read["node"] == at {
            read["symbol"] = json!(symbol);
        }
    }
    for reference in function["refs"].as_array_mut().unwrap() {
        if reference["node"] == at {
            reference["target"]["id"] = json!(symbol);
        }
    }
}

/// Gives the node `id` the kind `kind`.
fn rekind(function: &mut Value, (id, kind): (&str, &str)) {
    let nodes = function["nodes"].as_array_mut().unwrap();
    let found = nodes.iter_mut().find(|it| it["id"] == id).unwrap();
    found["kind"] = json!(kind);
}

/// Ends a round of a loop at `source`, from which the flow goes back to `target`.
fn loop_back(function: &mut Value, (source, target): (&str, &str)) {
    let edge = json!({"id": format!("{source}.back"), "source": source, "target": target,
                      "kind": "normal", "loop_role": "back_edge"});
    function["cfg"]["edges"].as_array_mut().unwrap().push(edge);
}

/// `stored`, whose generator iterates what reads the whole frame, `(x for x in locals())`, so
/// that read is of every binding of the function: `xs`, the generator's own `x`, and `pending`.
fn frame_read(function: &mut Value) {
    let reads = [
        access("f6.n1", "f6.s1", "read"),
        access("f6.n1", "f6.s2", "read"),
    ];
    function["accesses"].as_array_mut().unwrap().extend(reads);
}

/// `stored`, whose generator takes each item apart into a tuple: `(x for (x,) in xs)`.
fn paired_item(function: &mut Value) {
    let nodes = function["nodes"].as_array_mut().unwrap();
    nodes.push(node("f6.pair", "pattern_tuple", &["f6.n2"]));
    let looped = nodes.iter_mut().find(|it| it["id"] == "f6.n0").unwrap();
    looped["children"][0] = json!("f6.pair");
}

/// A generator's own loop variable stays its own however the function reads its frame: a read of
/// it in the generator sees what the loop took into it, exactly, with `locals()` as what the loop
/// iterates or not, and with the item taken apart. Any other write of it, as an assignment
/// expression's would be, makes it shared again, and what it reaches approximate.
#[test]
fn a_generator_keeps_its_own_loop_variable_beside_a_frame_read() {
    let own = (vec!["f6.n2".to_owned()], false);
    let plain = derived("stored", |_| {});
    assert_eq!(sources(&plain, "f6.n3"), own);
    let framed = derived("stored", frame_read);
    assert_eq!(sources(&framed, "f6.n3"), own);
    assert_eq!(framed.reasons, plain.reasons);
    let paired = derived("stored", |function| {
        frame_read(function);
        paired_item(function);
    });
    assert_eq!(sources(&paired, "f6.n3"), own);
    assert_eq!(paired.reasons, plain.reasons);

    let rebound = derived("stored", |function| {
        frame_read(function);
        let accesses = function["accesses"].as_array_mut().unwrap();
        accesses.push(access("f6.n4", "f6.s1", "write"));
    });
    let both = vec!["f6.n2".to_owned(), "f6.n4".to_owned()];
    assert_eq!(sources(&rebound, "f6.n3"), (both, true));
    let reason = "x is written in lazy code, which runs where its value is consumed";
    let said = rebound.reasons.iter().any(|it| it == reason);
    assert!(said, "{:?}", rebound.reasons);
}

/// `stored`'s generator takes its items from `pending`, and an assignment, not a declaration,
/// keeps it there: `pending = (xs for x in pending)`.
fn reassigned(function: &mut Value) {
    read_instead(function, ("f6.n1", "f6.s2"));
    rekind(function, ("f6.n8", "assignment"));
    rekind(function, ("f6.n7", "identifier"));
}

/// `stored` round a loop that chains its generators, `pending = (xs for x in pending); xs = []`
/// each round, then `return sum(pending)`.
fn chained(function: &mut Value) {
    rewritten(function);
    reassigned(function);
    loop_back(function, ("f6.later", "f6.n1"));
}

/// A function defined after `stored`'s loop that captures `pending`: `def later(): return
/// pending`.
fn captured(function: &mut Value) {
    let mut definition = node("f6.def", "item_declaration", &[]);
    definition["captures"] = json!([{"symbol": "f6.s2", "mode": "shared", "type": "t11"}]);
    let read = access("f6.def", "f6.s2", "read");
    run_after(
        function,
        ("f6.later", "f6.n14"),
        (vec![definition], vec![read]),
    );
}

/// Generators chained round a loop each run where the next takes its items, in that one's code,
/// so all of them run where `sum` drains the last, once the loop is done. Once a function
/// captures the local that holds them, they can run anywhere after they're made, round the loop
/// too.
#[test]
fn generators_chained_round_a_loop_run_where_the_last_is_drained() {
    let chain = derived("stored", chained);
    assert_eq!(
        sources(&chain, "f6.n3"),
        (vec!["f6.later".to_owned()], false)
    );
    let kept = derived("stored", |function| {
        chained(function);
        captured(function);
    });
    let either = vec!["f6.entry".to_owned(), "f6.later".to_owned()];
    assert_eq!(sources(&kept, "f6.n3"), (either, false));
}

/// A generator that reads the local it's assigned to, `pending = (pending for x in xs)`, runs
/// only once it's consumed, so it sees that assignment, which the flow places after it.
#[test]
fn a_generator_that_reads_its_own_local_sees_the_assignment() {
    let itself = derived("stored", |function| {
        read_instead(function, ("f6.n3", "f6.s2"));
    });
    assert_eq!(sources(&itself, "f6.n3"), (vec!["f6.n7".to_owned()], false));
}

/// A generator unpacked anywhere but into a call's arguments, as into a tuple display, can run
/// anywhere once it's made: `return (max, 0, *(xs for x in xs), (xs := []))`.
#[test]
fn a_generator_unpacked_into_a_display_reads_anything_after_it_is_made() {
    let displayed = derived("spread", |function| {
        read_instead(function, ("f5.n5", "f5.s0"));
        rekind(function, ("f5.n10", "tuple"));
        let write = (
            vec![node("f5.later", "identifier", &[])],
            vec![access("f5.later", "f5.s0", "write")],
        );
        run_after(function, ("f5.n9", "f5.n10"), write);
    });
    let either = vec!["f5.entry".to_owned(), "f5.later".to_owned()];
    assert_eq!(sources(&displayed, "f5.n5"), (either, false));
}
