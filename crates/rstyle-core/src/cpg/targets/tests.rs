//! A made-up language: nothing here comes from a real frontend. A body is written as a tree
//! whose nodes hold their own references.
use super::*;
use crate::cpg::model::Document;
use serde_json::{Value, json};

fn profile() -> Profile {
    let producer = json!({"name": "sample", "versions": ["1"]});
    let words = json!({"producer": producer, "function_pointer": "sample:pointer",
                       "transparent_blocks": ["sample:trusted"],
                       "fixed_bodies": ["sample:pure"], "replaceable": "sample:loose",
                       "parameters": {"extension": "sample:takes", "kinds": "/own"}});
    serde_json::from_value(words).unwrap()
}

/// `base` with more fields, or other values for them.
fn with(mut base: Value, more: Value) -> Value {
    let fields = more.as_object().unwrap().clone();
    base.as_object_mut().unwrap().extend(fields);
    base
}

fn span() -> Value {
    json!({"file": "f", "start": 0, "end": 1})
}

fn types() -> Value {
    let record = |id: &str| {
        json!({"id": id, "kind": "record", "spelling": id,
        "definition": id, "fields": [{"name": "part", "type": "byte"}]})
    };
    let to = |id: &str, target: &str| {
        json!({"id": id, "kind": "reference", "spelling": id,
        "mode": "shared", "target": target})
    };
    json!([
        {"id": "byte", "kind": "integer", "spelling": "byte", "bits": 8, "signed": false},
        {"id": "code", "kind": "function", "spelling": "code"},
        {"id": "any", "kind": "parameter", "spelling": "any"},
        {"id": "box", "kind": "pointer", "spelling": "box", "mode": "owned", "target": "voice"},
        {"id": "voice", "kind": "interface", "spelling": "voice"},
        {"id": "row", "kind": "sequence", "spelling": "row", "element": "byte"},
        {"id": "some", "kind": "sequence", "spelling": "some", "element": "byte", "fixed": true},
        with(record("held"), json!({"arguments": ["any"]})),
        record("cat"), record("dog"), record("cup"),
        to("to-cat", "cat"), to("to-dog", "dog"), to("to-voice", "voice"), to("to-held", "held"),
        to("to-code", "code"), to("to-to-cat", "to-cat"), to("to-row", "row"), to("to-any", "any"),
        to("to-some", "some"), to("to-cup", "cup"), to("to-byte", "byte"),
        with(to("own-cat", "cat"), json!({"mode": "exclusive"})),
        with(to("own-code", "code"), json!({"mode": "exclusive"})),
        with(to("own-byte", "byte"), json!({"mode": "exclusive"})),
        with(to("at-cat", "cat"), json!({"kind": "pointer", "mode": "raw"})),
        with(to("at-byte", "byte"), json!({"kind": "pointer", "mode": "raw"})),
    ])
}

/// What a definition says about the parameters it takes.
fn taking(kinds: &[&str]) -> Value {
    json!({"extensions": {"sample:takes": {"own": kinds}}})
}

fn definitions() -> Vec<Value> {
    let plain = |id: &str, kind: &str| {
        let row = json!({"id": id, "kind": kind, "name": id,
                         "stable_identity": id, "scope": "unit", "modifiers": []});
        with(row, taking(&[]))
    };
    let speaks = |id: &str, owner: &str| {
        let callable =
            json!({"owner_type": owner, "parameters": [], "result": "byte", "generics": 0});
        with(
            plain(id, "method"),
            json!({"implements": "speak", "callable": callable}),
        )
    };
    vec![
        plain("Voice", "trait"),
        with(
            plain("speak", "method"),
            json!({"owner": "Voice", "modifiers": ["abstract"]}),
        ),
        speaks("cat-speaks", "cat"),
        speaks("dog-speaks", "dog"),
        plain("cat", "type"),
        plain("dog", "type"),
        plain("cup", "type"),
        with(plain("held", "type"), taking(&["type"])),
        plain("foreign", "function"),
        plain("table", "static"),
        plain("inc", "function"),
        plain("dec", "function"),
    ]
}

fn node(id: &str, kind: &str, ty: &str, children: Vec<Value>) -> Value {
    json!({"id": id, "kind": kind, "type": ty, "children": children})
}

/// A use of a local or a parameter.
fn var(id: &str, symbol: &str, ty: &str) -> Value {
    let target = json!({"kind": "symbol", "id": symbol});
    let used = json!({"status": "resolved", "target": target});
    with(node(id, "identifier", ty, vec![]), json!({"ref": used}))
}

/// The name of a definition, as a value.
fn name(id: &str, definition: &str) -> Value {
    let target = json!({"kind": "definition", "id": definition});
    let used = json!({"status": "resolved", "target": target});
    with(node(id, "identifier", "code", vec![]), json!({"ref": used}))
}

/// `base` after conversions, each written `kind:mode>type` with an optional mode.
fn converted(base: Value, steps: &[&str]) -> Value {
    let steps = steps.iter().map(|step| {
        let (kind, target) = step.split_once('>').unwrap();
        match kind.split_once('/') {
            Some((kind, mode)) => json!({"kind": kind, "mode": mode, "target": target}),
            None => json!({"kind": kind, "target": target}),
        }
    });
    with(base, json!({"adjustments": steps.collect::<Vec<_>>()}))
}

/// The name of a function, made a pointer to it.
fn pointer(id: &str, definition: &str) -> Value {
    converted(name(id, definition), &["sample:pointer>code"])
}

fn calls_to(node: Value, dispatch: &str, target: &str) -> Value {
    let target = json!({"kind": "definition", "id": target});
    let found = json!({"status": "resolved", "dispatch": dispatch, "target": target});
    with(node, json!({"ref": found}))
}

/// A call of a named function.
fn call(id: &str, target: &str, arguments: Vec<Value>) -> Value {
    let callee = name(&format!("{id}-callee"), target);
    let children = [vec![callee], arguments].concat();
    calls_to(node(id, "call", "byte", children), "static", target)
}

/// A call of a function value.
fn through(id: &str, callee: Value) -> Value {
    calls_to(
        node(id, "call", "byte", vec![callee]),
        "function_value",
        "value",
    )
}

/// A call of the interface's member on an object.
fn speak(id: &str, receiver: Value) -> Value {
    let mut call = calls_to(node(id, "call", "byte", vec![receiver]), "dynamic", "speak");
    call["ref"]["instance_arguments"] = json!(["voice"]);
    call
}

/// A reference to a whole local.
fn borrow(id: &str, symbol: &str, ty: &str) -> Value {
    let whole = var(&format!("{id}-of"), symbol, ty);
    node(id, "reference", &format!("to-{ty}"), vec![whole])
}

/// A reference to a whole local, of which only the interface shows.
fn object(id: &str, symbol: &str, ty: &str) -> Value {
    converted(borrow(id, symbol, ty), &["unsize>to-voice"])
}

/// A declaration of the local `symbol`, whose binding is `symbol-is`.
fn bind(symbol: &str, ty: &str, written: Vec<Value>) -> Value {
    let binding = node(&format!("{symbol}-is"), "pattern_binding", ty, vec![]);
    let binding = with(binding, json!({"binding_mode": "value"}));
    let children = [vec![binding], written].concat();
    node(
        &format!("{symbol}-let"),
        "local_declaration",
        "byte",
        children,
    )
}

fn block(id: &str, children: Vec<Value>) -> Value {
    node(id, "block", "byte", children)
}

/// Moves a tree's nodes and references to flat lists, children first.
fn flatten(mut tree: Value, lists: &mut (Vec<Value>, Vec<Value>)) -> Value {
    let children = tree["children"].take();
    let children = children.as_array().unwrap().iter();
    let children: Vec<_> = children
        .map(|child| flatten(child.clone(), lists))
        .collect();
    let id = tree["id"].clone();
    if let Some(reference) = tree.as_object_mut().unwrap().remove("ref") {
        lists.1.push(with(reference, json!({"node": id})));
    }
    let written = json!({"children": children, "original_kind": tree["kind"], "span": span(),
                         "provenance": {"origin": "source"}});
    lists.0.push(with(tree, written));
    id
}

/// A function whose locals are the ones its body declares.
fn function(id: &str, parameters: &[(&str, &str)], root: Value) -> Value {
    let mut lists = Default::default();
    let root = flatten(root, &mut lists);
    let (nodes, refs) = lists;
    let symbol = |id: &str, kind: &str, ty: &Value| {
        json!({"id": id, "name": id, "kind": kind,
        "scope": "fn", "mutable": false, "type": ty})
    };
    let bound = nodes
        .iter()
        .filter(|node| node["kind"] == "pattern_binding");
    let locals = bound.map(|node| {
        let id = node["id"].as_str().unwrap();
        let local = symbol(id.strip_suffix("-is").unwrap(), "local", &node["type"]);
        with(local, json!({"node": id}))
    });
    let given = parameters
        .iter()
        .map(|(id, ty)| symbol(id, "parameter", &json!(ty)));
    let symbols: Vec<_> = given.chain(locals).collect();
    let numbered = parameters.iter().enumerate();
    let declared = numbered.map(|(at, (id, ty))| json!({"position": at, "symbol": id, "type": ty}));
    json!({
        "id": format!("fn:{id}"), "definition": id, "name": id, "span": span(), "root": root,
        "signature": {"span": span(), "parameters": declared.collect::<Vec<_>>(),
                      "result": "byte", "generics": [], "lifetimes": [], "outlives": [],
                      "modifiers": []},
        "nodes": nodes, "cfg": {"entry": "in", "exits": [], "edges": []},
        "symbols": symbols, "accesses": [], "places": [], "values": [], "refs": refs,
    })
}

/// A unit of these functions, the two that give a number, and one body for each speaker.
fn document(functions: Vec<Value>) -> Value {
    let given = |id: &str, parameters: &[(&str, &str)]| {
        function(
            id,
            parameters,
            node(&format!("{id}-body"), "literal", "byte", vec![]),
        )
    };
    let mut definitions = definitions();
    for function in &functions {
        definitions.push(json!({"id": function["definition"], "kind": "function",
            "name": function["name"], "stable_identity": function["definition"],
            "scope": "unit", "modifiers": []}));
    }
    let provided = [
        given("inc", &[]),
        given("dec", &[]),
        given("cat-speaks", &[]),
        given("dog-speaks", &[]),
    ];
    let functions = [functions, provided.to_vec()].concat();
    let covered = json!({"status": "supported", "description": "test"});
    let capabilities = json!({"dispatch": covered, "mutability": covered,
                              "resolution": covered, "types": covered});
    let unit = json!({
        "id": "u", "language": {"name": "sample", "version": "1"},
        "toolchain": {"name": "sample", "version": "1"},
        "target": {"triple": "example", "pointer_width": 64}, "configuration": [],
        "semantics": {"integer_overflow": "checked", "exceptions": "none"},
        "files": [], "namespaces": [], "imports": [], "values": [], "instances": [],
        "definitions": definitions, "types": types(),
        "functions": functions,
    });
    json!({
        "schema_version": "0.1.0", "profile": {"id": "compat.cpg", "version": "0.1.0"},
        "layout": "bundled", "document": "unit",
        "producer": {"name": "sample", "version": "1", "namespace": "sample"},
        "coverage": {"capabilities": capabilities, "layers": {"ast": covered}},
        "unit": unit,
    })
}

/// What the first function's calls enter and reach, as the values report writes it.
fn answers(document: Value) -> (Value, Value) {
    let doc: Document = serde_json::from_value(document).unwrap();
    let unit = doc.unit.as_ref().unwrap();
    let (tables, profile) = (Tables::new(unit).unwrap(), profile());
    let query = Query::new((unit, &doc.coverage), &tables, &profile);
    let found = query.inspect(&unit.functions.as_ref().unwrap()[0]);
    (json!(found.calls), json!(found.places))
}

fn entered(functions: Vec<Value>, chain: &[&str]) -> Value {
    answer(document(functions), chain)
}

/// The one row for a chain of calls, without the chain.
fn answer(document: Value, chain: &[&str]) -> Value {
    let (calls, _) = answers(document);
    let mut rows = calls
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["chain"] == json!(chain));
    let mut row = rows
        .next()
        .unwrap_or_else(|| panic!("no {chain:?} in {calls}"))
        .clone();
    assert!(rows.next().is_none(), "{calls}");
    let fields = row.as_object_mut().unwrap();
    fields.remove("chain");
    fields.remove("dispatch");
    row
}

fn main(statements: Vec<Value>) -> Value {
    function("main", &[], block("body", statements))
}

fn bodies(ids: &[&str]) -> Value {
    json!({"status": "complete", "bodies": ids})
}

fn unknown(because: &str) -> Value {
    json!({"status": "unknown", "because": because})
}

/// The body one object's type chooses.
fn chosen(body: &str, ty: &str, symbol: &str) -> Value {
    let place = json!({"symbol": symbol, "path": []});
    with(
        bodies(&[body]),
        json!({"objects": [{"type": ty, "place": place}]}),
    )
}

#[test]
fn a_call_that_names_a_function_enters_it() {
    let calls = main(vec![call("c", "inc", vec![]), call("d", "foreign", vec![])]);
    let (found, _) = answers(document(vec![calls]));
    let named = json!({"chain": ["c"], "dispatch": "static", "status": "complete",
                       "bodies": ["fn:inc"]});
    assert_eq!(
        found,
        json!([named]),
        "a function outside the unit gets no answer"
    );
}

#[test]
fn a_call_through_a_value_enters_every_function_it_can_be() {
    let picked = node(
        "pick",
        "if",
        "code",
        vec![
            var("which", "flag", "byte"),
            with(
                block("one", vec![pointer("a", "inc")]),
                json!({"modifiers": ["sample:trusted"]}),
            ),
            converted(
                block("two", vec![name("b", "dec")]),
                &["sample:pointer>code"],
            ),
        ],
    );
    let same = node("same", "cast", "code", vec![var("again", "f", "code")]);
    let body = block(
        "body",
        vec![
            bind(
                "f",
                "code",
                vec![node("written", "type_annotation", "code", vec![]), picked],
            ),
            bind("g", "code", vec![same]),
            through("c", var("use", "g", "code")),
        ],
    );
    let found = entered(vec![function("main", &[("flag", "byte")], body)], &["c"]);
    assert_eq!(found, bodies(&["fn:inc", "fn:dec"]));
}

#[test]
fn a_reference_to_a_value_is_followed_to_it() {
    let read = converted(var("use", "r", "to-code"), &["auto_deref>code"]);
    let star = node(
        "star",
        "operator",
        "code",
        vec![var("used", "r", "to-code")],
    );
    let found = main(vec![
        bind("f", "code", vec![pointer("a", "inc")]),
        bind("r", "to-code", vec![borrow("ref", "f", "code")]),
        through("c", read),
        through("d", with(star, json!({"operator": "deref"}))),
    ]);
    for chain in ["c", "d"] {
        assert_eq!(entered(vec![found.clone()], &[chain]), bodies(&["fn:inc"]));
    }
}

/// `run(value)` where `run` calls its parameter.
fn handed(value: Value) -> Vec<Value> {
    let inner = block("run-body", vec![through("inner", var("use", "f", "code"))]);
    vec![
        main(vec![call("outer", "run", vec![value])]),
        function("run", &[("f", "code")], inner),
    ]
}

#[test]
fn only_a_call_settles_what_its_parameter_is() {
    let chain = ["outer", "inner"];
    assert_eq!(
        entered(handed(pointer("a", "inc")), &chain),
        bodies(&["fn:inc"])
    );
    assert_eq!(
        entered(handed(name("a", "foreign")), &chain),
        unknown("no_body")
    );
    let mut alone = handed(pointer("a", "inc"));
    alone.reverse();
    assert_eq!(entered(alone, &["inner"]), unknown("parameter"));
    let mut spread = document(handed(pointer("a", "inc")));
    let outer = &mut spread["unit"]["functions"][0]["refs"];
    let outer = outer
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["node"] == "outer");
    outer.unwrap()["arguments"] = json!([{"spread": "sequence"}]);
    assert_eq!(answer(spread, &chain), unknown("expression"));
}

#[test]
fn a_part_of_a_parameter_is_not_its_argument() {
    let mut functions = handed(pointer("a", "inc"));
    functions.reverse();
    let mut destructured = functions.clone();
    destructured[0]["signature"]["parameters"][0]["symbol"] = json!("whole");
    assert_eq!(entered(destructured, &["inner"]), unknown("pattern"));
    functions[0]["symbols"][0]["type"] = json!("to-code");
    assert_eq!(entered(functions, &["inner"]), unknown("converted"));
}

#[test]
fn a_method_numbers_its_receiver_first() {
    let inner = block("run-body", vec![through("inner", var("use", "f", "code"))]);
    let mut method = function("run", &[("me", "byte"), ("f", "code")], inner);
    let parameters = method["signature"]["parameters"].as_array_mut().unwrap();
    let receiver = parameters.remove(0);
    parameters[0]["position"] = json!(0);
    method["signature"]["receiver"] = json!({"symbol": receiver["symbol"], "type": "to-voice"});
    let one = node("one", "literal", "byte", vec![]);
    let outer = call("outer", "run", vec![one, pointer("a", "inc")]);
    let found = entered(vec![main(vec![outer]), method], &["outer", "inner"]);
    assert_eq!(found, bodies(&["fn:inc"]));
}

#[test]
fn what_a_followed_call_returns_is_known() {
    let given = |last: Value| {
        let outer = main(vec![through("c", call("made", "make", vec![]))]);
        entered(vec![outer, function("make", &[], last)], &["c"])
    };
    assert_eq!(given(pointer("a", "inc")), bodies(&["fn:inc"]));
    assert_eq!(given(call("again", "make", vec![])), unknown("depth"));
    let early = node("early", "return", "byte", vec![name("b", "dec")]);
    assert_eq!(
        given(block("in", vec![early, pointer("a", "inc")])),
        unknown("leaves")
    );
    let outside = main(vec![through("c", call("made", "foreign", vec![]))]);
    assert_eq!(entered(vec![outside], &["c"]), unknown("result"));
    let mut later = function("make", &[], pointer("a", "inc"));
    later["signature"]["modifiers"] = json!(["async"]);
    let outer = main(vec![through("c", call("made", "make", vec![]))]);
    assert_eq!(
        entered(vec![outer.clone(), later], &["c"]),
        unknown("result")
    );
    let mut partial = function("make", &[], pointer("a", "inc"));
    let ast = json!({"status": "approximated", "description": "test"});
    partial["coverage"] = json!({"layers": {"ast": ast}});
    assert_eq!(entered(vec![outer, partial], &["c"]), unknown("incomplete"));
}

#[test]
fn what_either_of_two_functions_returns_is_unknown() {
    let which = node("which", "literal", "byte", vec![]);
    let arms = vec![which, pointer("a", "inc"), pointer("b", "dec")];
    let either = bind("f", "code", vec![node("pick", "if", "code", arms)]);
    let made = through("made", var("use", "f", "code"));
    let body = main(vec![either, through("c", made)]);
    assert_eq!(
        entered(vec![body.clone()], &["made"]),
        bodies(&["fn:inc", "fn:dec"])
    );
    assert_eq!(entered(vec![body], &["c"]), unknown("result"));
}

/// `later`, whose body only runs once something resumes what a call of it makes.
fn deferred() -> [Value; 3] {
    let plain = |body| function("later", &[], body);
    let byte = |id: &str, kind: &str| node(id, kind, "byte", vec![]);
    let mut marked = plain(byte("body", "literal"));
    marked["signature"]["modifiers"] = json!(["async"]);
    let only_a_closure = plain(node("body", "closure", "byte", vec![byte("in", "literal")]));
    let yields = plain(block(
        "body",
        vec![byte("out", "yield"), byte("in", "literal")],
    ));
    [marked, only_a_closure, yields]
}

#[test]
fn a_call_that_only_makes_a_deferred_body_does_not_enter_it() {
    for later in deferred() {
        let by_name = main(vec![call("c", "later", vec![])]);
        let by_value = main(vec![through("c", pointer("a", "later"))]);
        for calls in [by_name, by_value] {
            assert_eq!(
                entered(vec![calls, later.clone()], &["c"]),
                unknown("deferred")
            );
        }
        let one_of_two = node(
            "a",
            "if",
            "code",
            vec![
                node("asked", "literal", "byte", vec![]),
                pointer("then", "inc"),
                pointer("else", "later"),
            ],
        );
        let either = main(vec![through("c", one_of_two)]);
        assert_eq!(entered(vec![either, later], &["c"]), unknown("deferred"));
    }
}

#[test]
fn a_body_that_makes_a_closure_or_yields_in_one_runs_at_the_call() {
    let out = node("out", "yield", "byte", vec![]);
    let made = node("made", "closure", "byte", vec![out]);
    let maker = function("later", &[], block("body", vec![made]));
    let calls = main(vec![call("c", "later", vec![])]);
    let found = entered(vec![calls, maker], &["c"]);
    assert_eq!(found, bodies(&["fn:later"]));
}

#[test]
fn a_body_that_is_not_all_there_could_be_a_deferred_one() {
    let mut partial = function("later", &[], node("body", "literal", "byte", vec![]));
    let ast = json!({"status": "approximated", "description": "test"});
    partial["coverage"] = json!({"layers": {"ast": ast}});
    let calls = main(vec![call("c", "later", vec![])]);
    let found = entered(vec![calls, partial], &["c"]);
    assert_eq!(found, unknown("incomplete"));
}

/// A function that gives a number, with a mark of its own.
fn marked(mark: &str) -> Value {
    let mut made = function("other", &[], node("body", "literal", "byte", vec![]));
    made["signature"]["modifiers"] = json!([mark]);
    made
}

#[test]
fn a_body_that_another_may_replace_is_not_the_one_a_call_runs() {
    let one_of_two = || {
        let asked = node("asked", "literal", "byte", vec![]);
        let arms = vec![asked, pointer("then", "inc"), pointer("else", "other")];
        node("a", "if", "code", arms)
    };
    let run = |mark: &str, called: Value| entered(vec![main(vec![called]), marked(mark)], &["c"]);
    let by_name = || call("c", "other", vec![]);
    let by_value = || through("c", pointer("a", "other"));
    for called in [by_name(), by_value(), through("c", one_of_two())] {
        assert_eq!(run("sample:open", called), unknown("replaceable"));
    }
    for called in [by_name(), by_value()] {
        assert_eq!(run("sample:pure", called), bodies(&["fn:other"]));
    }
}

#[test]
fn nothing_follows_from_a_body_that_another_may_replace() {
    let gives = |mark: &str| {
        let mut give = function("give", &[], pointer("given", "inc"));
        give["signature"]["modifiers"] = json!([mark]);
        entered(
            vec![main(vec![through("c", call("g", "give", vec![]))]), give],
            &["c"],
        )
    };
    assert_eq!(gives("sample:pure"), bodies(&["fn:inc"]));
    assert_eq!(gives("sample:open"), unknown("result"));
    let chains = |mark: &str| {
        let mut functions = handed(pointer("a", "inc"));
        functions[1]["signature"]["modifiers"] = json!([mark]);
        let (calls, _) = answers(document(functions));
        calls
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["chain"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        chains("sample:pure"),
        [json!(["outer"]), json!(["outer", "inner"])]
    );
    assert_eq!(chains("sample:open"), [json!(["outer"])]);
}

#[test]
fn what_a_replaceable_dereference_reaches_or_gives_is_unknown() {
    let borrowed = converted(var("use", "s", "cup"), &["auto_ref/shared>to-cup"]);
    let mut open = open();
    open["signature"]["modifiers"] = json!(["sample:open"]);
    let body = main(vec![bind("s", "cup", vec![]), star("d", borrowed, "open")]);
    assert_eq!(reached(vec![body, open], "d")["because"], "replaceable");
    let chosen = with(call("chosen", "other", vec![]), json!({"type": "code"}));
    let calls = vec![main(vec![through("c", chosen)]), marked("sample:open")];
    assert_eq!(entered(calls, &["c"]), unknown("result"));
}

/// The answer for a call of the local `f`, declared by `written`.
fn local(written: Value) -> Value {
    entered(
        vec![main(vec![written, through("c", var("use", "f", "code"))])],
        &["c"],
    )
}

#[test]
fn a_value_that_cannot_be_followed_leaves_the_call_unknown() {
    let of = |value| bind("f", "code", vec![value]);
    let made = |kind: &str, children| of(node("made", kind, "code", children));
    let a = || pointer("a", "inc");
    let one = || node("one", "literal", "byte", vec![]);
    let seen = |mark: &str| of(converted(a(), &[mark]));
    let labelled = with(block("in", vec![a()]), json!({"label": "out"}));
    let later = json!({"modifiers": ["sample:later"]});
    let shared = with(of(a()), json!({"kind": "expression_statement"}));
    let mut by_reference = of(a());
    by_reference["children"][0]["binding_mode"] = json!("shared");
    let trait_member = calls_to(name("a", "speak"), "static", "speak");
    let refutable = bind("f", "code", vec![a(), block("else", vec![])]);
    for (because, written) in [
        ("uninitialized", bind("f", "code", vec![])),
        ("pattern", refutable),
        ("pattern", shared),
        ("pattern", by_reference),
        ("global", of(name("a", "table"))),
        ("no_body", of(name("a", "foreign"))),
        ("implementation", of(trait_member)),
        ("closure", made("closure", vec![])),
        ("expression", made("match", vec![one()])),
        ("expression", made("if", vec![one(), a()])),
        ("expression", of(block("in", vec![]))),
        ("expression", of(with(block("in", vec![a()]), later))),
        ("leaves", of(labelled)),
        ("converted", of(node("as", "cast", "byte", vec![a()]))),
        ("converted", seen("sample:other>code")),
        ("implicit", seen("overloaded_deref/shared>code")),
        ("converted", seen("auto_deref>code")),
        ("converted", seen("unsize>code")),
        ("converted", seen("auto_ref/raw>to-code")),
        ("stored", made("index_access", vec![one()])),
        ("converted", of(borrow("ref", "f", "code"))),
    ] {
        assert_eq!(local(written.clone()), unknown(because), "{written}");
    }
}

#[test]
fn only_a_whole_local_that_keeps_its_value_is_read() {
    let mut functions = document(vec![main(vec![
        bind("f", "code", vec![pointer("a", "inc")]),
        through("c", var("use", "f", "code")),
    ])]);
    assert_eq!(answer(functions.clone(), &["c"]), bodies(&["fn:inc"]));
    let symbol = &mut functions["unit"]["functions"][0]["symbols"][0];
    symbol["mutable"] = json!(true);
    assert_eq!(answer(functions.clone(), &["c"]), unknown("mutable"));
    let symbol = &mut functions["unit"]["functions"][0]["symbols"][0];
    *symbol = with(symbol.clone(), json!({"mutable": false, "kind": "capture"}));
    assert_eq!(answer(functions, &["c"]), unknown("expression"));
    let part = with(
        node("p", "field_access", "code", vec![var("of", "s", "cat")]),
        json!({"member": "part"}),
    );
    let read = main(vec![bind("s", "cat", vec![]), through("c", part)]);
    assert_eq!(entered(vec![read], &["c"]), unknown("stored"));
}

#[test]
fn a_closure_answers_only_what_names_its_function() {
    let inside = vec![through("c", pointer("a", "inc")), call("d", "inc", vec![])];
    let closure = node("closure", "closure", "code", vec![block("in", inside)]);
    let mut own = through("e", var("use", "f", "code"));
    own["ref"]["closure"] = json!("closure");
    let doc = document(vec![main(vec![bind("f", "code", vec![closure]), own])]);
    for (call, expected) in [
        ("c", unknown("closure")),
        ("d", bodies(&["fn:inc"])),
        ("e", unknown("closure")),
    ] {
        assert_eq!(answer(doc.clone(), &[call]), expected, "{call}");
    }
    let mut functions = handed(pointer("a", "inc"));
    let outer = call("outer", "run", vec![pointer("a", "inc")]);
    functions[0] = main(vec![node("closure", "closure", "code", vec![outer])]);
    let (calls, _) = answers(document(functions));
    assert_eq!(
        calls.as_array().unwrap().len(),
        1,
        "no chain starts in a closure: {calls}"
    );
}

#[test]
fn a_partly_covered_function_has_no_answer() {
    let mut doc = document(vec![main(vec![call("c", "inc", vec![])])]);
    doc["coverage"]["capabilities"]["dispatch"]["status"] = json!("unsupported");
    assert_eq!(answer(doc, &["c"]), unknown("incomplete"));
    let mut unsettled = document(vec![main(vec![call("c", "inc", vec![])])]);
    let reference = &mut unsettled["unit"]["functions"][0]["refs"][1];
    reference["status"] = json!("unresolved");
    assert_eq!(answer(unsettled.clone(), &["c"]), unknown("incomplete"));
    let reference = &mut unsettled["unit"]["functions"][0]["refs"][1];
    *reference = json!({"node": "c", "status": "dependent", "dispatch": "method"});
    assert_eq!(answer(unsettled, &["c"]), unknown("generic"));
}

#[test]
fn an_object_speaks_as_what_it_was_made_of() {
    let picked = node(
        "pick",
        "if",
        "to-voice",
        vec![
            node("which", "literal", "byte", vec![]),
            object("one", "a", "cat"),
            object("two", "b", "dog"),
        ],
    );
    let receiver = |id: &str, symbol: &str| {
        converted(
            var(id, symbol, "to-voice"),
            &["auto_deref>voice", "auto_ref/shared>to-voice"],
        )
    };
    let widened = converted(
        var("w", "o", "to-voice"),
        &[
            "auto_deref>voice",
            "auto_ref/shared>to-voice",
            "unsize>to-voice",
        ],
    );
    let doc = document(vec![main(vec![
        bind("a", "cat", vec![]),
        bind("b", "dog", vec![]),
        bind("o", "to-voice", vec![object("made", "a", "cat")]),
        bind("p", "to-voice", vec![picked]),
        bind("q", "to-voice", vec![widened]),
        speak("c", receiver("r", "o")),
        speak("d", receiver("s", "p")),
        speak("e", receiver("t", "q")),
    ])]);
    let cat = chosen("fn:cat-speaks", "cat", "a");
    assert_eq!(answer(doc.clone(), &["c"]), cat);
    assert_eq!(
        answer(doc.clone(), &["e"]),
        cat,
        "one interface seen as another"
    );
    let both = answer(doc, &["d"]);
    assert_eq!(both["bodies"], json!(["fn:cat-speaks", "fn:dog-speaks"]));
    assert_eq!(both["objects"].as_array().unwrap().len(), 2);
}

#[test]
fn an_object_made_of_a_temporary_is_placed_at_its_expression() {
    let made = converted(
        node("new", "record_construction", "cat", vec![]),
        &["auto_ref/shared>to-cat", "unsize>to-voice"],
    );
    let doc = document(vec![main(vec![speak("temporary", made)])]);
    let place = &answer(doc, &["temporary"])["objects"][0]["place"];
    assert_eq!(place, &json!({"node": "new", "path": []}));
}

/// The answer for a call on a converted reference to a local of type `ty`.
fn spoken(ty: &str, change: impl Fn(&mut Value)) -> Value {
    let mut doc = document(vec![main(vec![
        bind("a", ty, vec![]),
        speak("c", object("made", "a", ty)),
    ])]);
    change(&mut doc["unit"]);
    answer(doc, &["c"])
}

#[test]
fn an_object_needs_exactly_one_implementation() {
    assert_eq!(spoken("cat", |_| ()), chosen("fn:cat-speaks", "cat", "a"));
    assert_eq!(spoken("any", |_| ()), unknown("generic"));
    for ty in ["cup", "held", "some"] {
        assert_eq!(spoken(ty, |_| ()), unknown("implementation"), "{ty}");
    }
    let bodiless = |unit: &mut Value| {
        let functions = unit["functions"].as_array_mut().unwrap();
        functions.retain(|function| function["definition"] != "cat-speaks");
    };
    assert_eq!(spoken("cat", bodiless), unknown("no_body"));
}

/// The definition or the type with this ID.
fn row<'a>(unit: &'a mut Value, table: &str, id: &str) -> &'a mut Value {
    let mut rows = unit[table].as_array_mut().unwrap().iter_mut();
    rows.find(|row| row["id"] == id).unwrap()
}

#[test]
fn an_implementation_that_defines_nothing_or_is_not_here_leaves_the_call_unknown() {
    for change in [json!({"modifiers": []}), json!({"scope": "library"})] {
        let found = spoken("cat", |unit| {
            let member = row(unit, "definitions", "speak");
            *member = with(member.clone(), change.clone());
        });
        assert_eq!(found, unknown("implementation"), "{change}");
    }
}

#[test]
fn an_object_has_to_be_of_a_type_that_its_definition_alone_shows() {
    for kind in ["opaque", "tuple"] {
        let found = spoken("cat", |unit| {
            row(unit, "types", "cat")["kind"] = json!(kind);
        });
        assert_eq!(found, unknown("implementation"), "{kind}");
    }
    let nameless = |unit: &mut Value| {
        let cat = row(unit, "types", "cat").as_object_mut().unwrap();
        cat.remove("definition");
    };
    assert_eq!(spoken("cat", nameless), unknown("implementation"));
    for change in [
        json!({"scope": "library"}),
        json!({"scope": "workspace"}),
        taking(&["type"]),
        taking(&["number"]),
        json!({"extensions": {}}),
        json!({"extensions": {"sample:takes": {}}}),
        json!({"extensions": {"other": {"own": []}}}),
    ] {
        let found = spoken("cat", |unit| {
            let cat = row(unit, "definitions", "cat");
            *cat = with(cat.clone(), change.clone());
        });
        assert_eq!(found, unknown("implementation"), "{change}");
    }
}

#[test]
fn an_implementation_that_may_be_for_the_same_type_leaves_the_call_unknown() {
    let more = json!([
        {"id": "hidden", "kind": "opaque", "spelling": "hidden"},
        {"id": "inline", "kind": "closure", "spelling": "inline", "definition": "inc"},
        {"id": "far", "kind": "sum", "spelling": "far", "definition": "foreign"},
        {"id": "pair", "kind": "tuple", "spelling": "pair", "items": ["byte", "cat"]},
        {"id": "either", "kind": "sum", "spelling": "either", "definition": "cup"},
    ]);
    let beside = |owner: Value| {
        spoken("cat", |unit| {
            let types = unit["types"].as_array_mut().unwrap();
            types.extend(more.as_array().unwrap().clone());
            row(unit, "definitions", "foreign")["scope"] = json!("library");
            let mut other = row(unit, "definitions", "dog-speaks").clone();
            other["id"] = json!("other-speaks");
            other["callable"]["owner_type"] = owner.clone();
            unit["definitions"].as_array_mut().unwrap().push(other);
        })
    };
    for owner in [
        "cup", "either", "byte", "row", "pair", "to-cat", "box", "code",
    ] {
        let cat = chosen("fn:cat-speaks", "cat", "a");
        assert_eq!(beside(json!(owner)), cat, "{owner}");
    }
    for owner in ["cat", "any", "held", "far", "hidden", "inline"] {
        assert_eq!(beside(json!(owner)), unknown("implementation"), "{owner}");
    }
    assert_eq!(beside(json!(null)), unknown("implementation"));
}

#[test]
fn a_selected_function_has_to_be_the_one_called() {
    let choosing = |target: &str, selected: &str| {
        let mut chosen = call("c", target, vec![]);
        chosen["ref"]["selected"] = json!({"kind": "definition", "id": selected});
        entered(vec![main(vec![chosen])], &["c"])
    };
    assert_eq!(choosing("speak", "cat-speaks"), bodies(&["fn:cat-speaks"]));
    assert_eq!(choosing("inc", "inc"), bodies(&["fn:inc"]));
    assert_eq!(choosing("speak", "inc"), unknown("implicit"));
    assert_eq!(choosing("dec", "cat-speaks"), unknown("implicit"));
}

#[test]
fn an_object_that_cannot_be_followed_leaves_the_call_unknown() {
    let two = |mut call: Value| {
        call["ref"]["instance_arguments"] = json!(["voice", "byte"]);
        call
    };
    let not_an_interface = |mut call: Value| {
        call["ref"]["instance_arguments"] = json!(["cat"]);
        call
    };
    let row = converted(borrow("made", "a", "cat"), &["unsize>to-row"]);
    let boxed = converted(var("b", "b", "box"), &["auto_deref>voice"]);
    let cases = [
        ("generic", two(speak("c", object("made", "a", "cat")))),
        (
            "generic",
            not_an_interface(speak("c", object("made", "a", "cat"))),
        ),
        ("converted", speak("c", borrow("made", "a", "cat"))),
        ("converted", speak("c", row)),
        ("converted", speak("c", boxed)),
        ("converted", speak("c", pointer("f", "inc"))),
    ];
    for (because, call) in cases {
        let body = main(vec![
            bind("a", "cat", vec![]),
            bind("b", "box", vec![]),
            call.clone(),
        ]);
        assert_eq!(entered(vec![body], &["c"]), unknown(because), "{call}");
    }
    let mut own = speak("c", object("made", "a", "cat"));
    own["ref"]["selected"] = json!({"kind": "definition", "id": "dog-speaks"});
    let body = main(vec![bind("a", "cat", vec![]), own]);
    assert_eq!(
        entered(vec![body], &["c"]),
        bodies(&["fn:dog-speaks"]),
        "the reference decides"
    );
}

#[test]
fn an_object_of_the_callee_has_no_name_in_the_caller() {
    let run = |made: Value| {
        let inner = block(
            "run-body",
            vec![bind("own", "cat", vec![]), speak("inner", made)],
        );
        let argument = object("made", "a", "dog");
        let main = main(vec![
            bind("a", "dog", vec![]),
            call("outer", "run", vec![argument]),
        ]);
        vec![main, function("run", &[("o", "to-voice")], inner)]
    };
    let chain = ["outer", "inner"];
    let handed = var("use", "o", "to-voice");
    assert_eq!(
        entered(run(handed.clone()), &chain),
        chosen("fn:dog-speaks", "dog", "a")
    );
    let mixed = node(
        "pick",
        "if",
        "to-voice",
        vec![
            node("which", "literal", "byte", vec![]),
            handed,
            object("mine", "own", "cat"),
        ],
    );
    assert_eq!(entered(run(mixed), &chain), unknown("result"));
}

/// An overloaded dereference of `operand`.
fn star(id: &str, operand: Value, target: &str) -> Value {
    let node = with(
        node(id, "operator", "byte", vec![operand]),
        json!({"operator": "deref"}),
    );
    calls_to(node, "overloaded", target)
}

/// `open` returns a reference to a member of what it is handed.
fn open() -> Value {
    let inside = converted(var("me-use", "me", "to-cup"), &["auto_deref>cup"]);
    let part = with(
        node("part", "field_access", "byte", vec![inside]),
        json!({"member": "part"}),
    );
    function(
        "open",
        &[("me", "to-cup")],
        node("give", "reference", "to-byte", vec![part]),
    )
}

fn reached(functions: Vec<Value>, node: &str) -> Value {
    let (_, places) = answers(document(functions));
    let mut rows = places
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["node"] == node);
    let row = rows
        .next()
        .unwrap_or_else(|| panic!("no {node} in {places}"))
        .clone();
    assert_eq!(row["borrow"], "shared");
    row
}

#[test]
fn an_overloaded_dereference_reaches_what_its_function_refers_to() {
    let borrowed = || converted(var("use", "s", "cup"), &["auto_ref/shared>to-cup"]);
    let made = converted(
        node("new", "record_construction", "cup", vec![]),
        &["auto_ref/shared>to-cup"],
    );
    let index = calls_to(
        node(
            "at",
            "index_access",
            "byte",
            vec![
                converted(var("again", "s", "cup"), &["auto_ref/shared>to-cup"]),
                node("one", "literal", "byte", vec![]),
            ],
        ),
        "overloaded",
        "open",
    );
    let body = main(vec![
        bind("s", "cup", vec![]),
        star("d", borrowed(), "open"),
        star("t", made, "open"),
        index,
    ]);
    let functions = vec![body, open()];
    for (id, place) in [
        ("d", json!({"symbol": "s", "path": ["part"]})),
        ("at", json!({"symbol": "s", "path": ["part"]})),
        ("t", json!({"node": "new", "path": ["part"]})),
    ] {
        let row = reached(functions.clone(), id);
        assert_eq!(
            (&row["status"], &row["places"]),
            (&json!("complete"), &json!([place]))
        );
    }
}

#[test]
fn a_member_of_a_temporary_is_placed_at_its_expression() {
    let new = node("new", "record_construction", "cup", vec![]);
    let inner = node("in", "field_access", "cup", vec![new]);
    let inner = with(inner, json!({"member": "inner"}));
    let lent = converted(inner, &["auto_ref/shared>to-cup"]);
    let row = reached(vec![main(vec![star("d", lent, "open")]), open()], "d");
    let place = json!({"node": "new", "path": ["inner", "part"]});
    assert_eq!(row["status"], "complete");
    assert_eq!(row["places"], json!([place]));
}

#[test]
fn a_dereference_in_a_closure_or_without_a_body_reaches_nothing_known() {
    let borrowed = || converted(var("use", "s", "cup"), &["auto_ref/shared>to-cup"]);
    let late = vec![star("late", borrowed(), "open")];
    let inside = node("closure", "closure", "code", late);
    let body = main(vec![bind("s", "cup", vec![]), inside]);
    assert_eq!(reached(vec![body, open()], "late")["because"], "closure");
    let body = main(vec![
        bind("s", "cup", vec![]),
        star("d", borrowed(), "foreign"),
    ]);
    let (calls, _) = answers(document(vec![body.clone()]));
    assert_eq!(calls[0]["because"], "no_body");
    assert_eq!(reached(vec![body], "d")["because"], "no_body");
}

#[test]
fn a_dereference_inside_another_is_followed() {
    let borrowed = converted(var("use", "s", "cup"), &["auto_ref/shared>to-cup"]);
    let inner = with(star("in", borrowed, "open"), json!({"type": "cup"}));
    let outer = star("out", converted(inner, &["auto_ref/shared>to-cup"]), "open");
    let row = reached(
        vec![main(vec![bind("s", "cup", vec![]), outer]), open()],
        "out",
    );
    assert_eq!(
        row["places"],
        json!([{"symbol": "s", "path": ["part", "part"]}])
    );
}

#[test]
fn a_dereference_of_a_local_of_the_callee_is_unknown() {
    let own = block(
        "open-body",
        vec![bind("own", "byte", vec![]), borrow("give", "own", "byte")],
    );
    let gone = function("open", &[("me", "to-cup")], own);
    let borrowed = converted(var("use", "s", "cup"), &["auto_ref/shared>to-cup"]);
    let body = main(vec![bind("s", "cup", vec![]), star("d", borrowed, "open")]);
    assert_eq!(reached(vec![body, gone], "d")["because"], "result");
}

#[test]
fn a_borrow_needs_a_place() {
    let raw = with(borrow("made", "a", "cat"), json!({"type": "at-cat"}));
    let of = |inner: Value| node("made", "reference", "to-cat", vec![inner]);
    let picked = node("pick", "if", "cat", vec![]);
    let closure = node("closure", "closure", "cat", vec![]);
    let twice = converted(borrow("inner", "a", "cat"), &["auto_ref/shared>to-to-cat"]);
    let cases = [
        ("converted", raw),
        ("expression", of(picked)),
        ("closure", of(closure)),
        ("expression", of(name("f", "inc"))),
        ("global", of(name("f", "table"))),
        (
            "converted",
            of(converted(pointer("f", "inc"), &["sample:pointer>code"])),
        ),
        ("expression", twice),
    ];
    for (because, made) in cases {
        let hidden = match made.get("adjustments") {
            Some(_) => made,
            None => converted(made, &["unsize>to-voice"]),
        };
        let body = main(vec![bind("a", "cat", vec![]), speak("c", hidden.clone())]);
        assert_eq!(entered(vec![body], &["c"]), unknown(because), "{hidden}");
    }
}

#[test]
fn an_exclusive_borrow_keeps_to_its_place() {
    let own = |id: &str, symbol: &str, ty: &str| {
        let kind = json!({"type": format!("own-{ty}"), "modifiers": ["mutable"]});
        with(borrow(id, symbol, ty), kind)
    };
    let hidden = converted(own("made", "a", "cat"), &["unsize>to-voice"]);
    let body = main(vec![bind("a", "cat", vec![]), speak("c", hidden)]);
    assert_eq!(
        entered(vec![body], &["c"]),
        chosen("fn:cat-speaks", "cat", "a")
    );

    let mut open = open();
    let give = open["nodes"].as_array_mut().unwrap().last_mut().unwrap();
    let kind = json!({"type": "own-byte", "modifiers": ["mutable"]});
    *give = with(give.clone(), kind);
    let borrowed = converted(var("use", "s", "cup"), &["auto_ref/shared>to-cup"]);
    let body = main(vec![bind("s", "cup", vec![]), star("d", borrowed, "open")]);
    let place = json!([{"symbol": "s", "path": ["part"]}]);
    assert_eq!(reached(vec![body, open], "d")["places"], place);
}

#[test]
fn a_dereference_that_gives_a_raw_pointer_reaches_no_known_place() {
    let mut open = open();
    let give = open["nodes"].as_array_mut().unwrap().last_mut().unwrap();
    *give = with(give.clone(), json!({"type": "at-byte"}));
    let borrowed = converted(var("use", "s", "cup"), &["auto_ref/shared>to-cup"]);
    let body = main(vec![bind("s", "cup", vec![]), star("d", borrowed, "open")]);
    assert_eq!(reached(vec![body, open], "d")["because"], "converted");
}

#[test]
fn a_local_that_an_exclusive_borrow_can_change_is_unknown() {
    let made = with(
        borrow("made", "f", "code"),
        json!({"type": "own-code", "modifiers": ["mutable"]}),
    );
    let whole = node(
        "whole",
        "operator",
        "code",
        vec![var("use", "r", "own-code")],
    );
    let whole = with(whole, json!({"operator": "deref"}));
    let first = bind("f", "code", vec![pointer("a", "inc")]);
    let mut body = main(vec![
        first,
        bind("r", "own-code", vec![made]),
        through("c", whole),
    ]);
    let run = |body: &Value| entered(vec![body.clone()], &["c"]);
    assert_eq!(run(&body), bodies(&["fn:inc"]));
    let symbols = body["symbols"].as_array_mut().unwrap().iter_mut();
    for symbol in symbols.filter(|symbol| symbol["id"] == "f") {
        symbol["mutable"] = json!(true);
    }
    assert_eq!(run(&body), unknown("mutable"));
}

#[test]
fn a_long_way_to_an_origin_is_given_up() {
    let links = |many: usize| {
        let mut body = vec![bind("f0", "code", vec![pointer("a", "inc")])];
        for at in 1..=many {
            let from = var(&format!("u{at}"), &format!("f{}", at - 1), "code");
            body.push(bind(&format!("f{at}"), "code", vec![from]));
        }
        body.push(through("c", var("use", &format!("f{many}"), "code")));
        entered(vec![main(body)], &["c"])
    };
    assert_eq!(links(200), bodies(&["fn:inc"]));
    assert_eq!(links(300), unknown("depth"));
}
