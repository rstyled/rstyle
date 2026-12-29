use super::layout::{self, digest, split};
use super::records::Demand;
use super::{arithmetic, run_bounds, run_facts, run_records};
use crate::complexity::Kind;
use crate::facts::{
    ArgSource, CallEvent, Edge, EffectEvent, EffectKind, FnFacts, LibraryClass, MutationEvent,
    MutationOrigin,
};
use crate::wording::{Message, Wording};
use serde_json::{Value, json};

const EXAMPLE: &str = include_str!("testdata/example.cpg.json");
/// `unit_ref.digest` of the example's split unit document, pinned so a change to
/// canonical JSON or digests shows up here first.
const SPLIT_DIGEST: &str =
    "sha256:6f37ad7656340841e63b531345b0770dbeedeced8978cea5901a1171a6920847";

fn example() -> Value {
    serde_json::from_str(EXAMPLE).unwrap()
}

fn facts_of(document: Value) -> Vec<FnFacts> {
    run_facts(vec![document]).unwrap()
}

fn error_of(documents: Vec<Value>) -> String {
    run_facts(documents).unwrap_err()
}

/// Marks a function as a macro writes it: its signature and its body's root.
pub(super) fn written_by_a_macro(function: &mut Value) {
    wrapped_by_a_macro(function);
    let provenance = json!({"origin": "macro_expansion", "call_site": function["span"].clone()});
    function["signature"]["provenance"] = provenance;
}

/// Marks a function as a macro wraps it: its body's root only.
fn wrapped_by_a_macro(function: &mut Value) {
    let root = function["root"].as_str().unwrap().to_owned();
    let span = function["span"].clone();
    let root = function["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|node| node["id"] == root.as_str())
        .unwrap();
    root["provenance"] = json!({"origin": "macro_expansion", "call_site": span});
}

fn kinds(facts: &FnFacts) -> Vec<Kind> {
    let measured = facts.complexity.as_ref().unwrap();
    measured
        .contributions
        .iter()
        .map(|point| point.kind)
        .collect()
}

/// A call of a library's function, by the identity these documents give it, or to an unknown target.
fn call(callee: &str, line: usize, dynamic: bool) -> CallEvent {
    CallEvent {
        callee: callee.into(),
        line,
        dynamic,
        library: None,
        library_callee: (!callee.starts_with('<')).then(|| callee.to_owned()),
    }
}

// The example document.

#[test]
fn example_functions_have_their_identity_and_source() {
    let facts = facts_of(example());
    let names: Vec<_> = facts
        .iter()
        .map(|f| (f.id.as_str(), f.line, f.column))
        .collect();
    assert_eq!(
        names,
        [
            ("example::larger", 3, 5),
            ("example::top", 7, 5),
            ("example::count", 11, 5)
        ]
    );
    assert_eq!(
        facts[0].source,
        "fn larger<T: Ord>(a: T, b: T) -> T {\n    a.max(b)\n}"
    );
    assert_eq!(
        (facts[0].path.as_str(), facts[0].params, facts[0].has_self),
        ("src/lib.rs", 2, false)
    );
    assert_eq!(facts[0].preceding_line, "");
}

#[test]
fn example_calls_name_declared_library_callees_and_workspace_edges() {
    let facts = facts_of(example());
    assert_eq!(facts[0].calls, [call("core::cmp::Ord::max", 4, false)]);
    assert_eq!(facts[1].calls, [call("core::cmp::Ord::min", 8, false)]);
    let edge = Edge {
        callee: "example::larger".into(),
        line: 8,
        dynamic: false,
        required: false,
        args: vec![ArgSource::Param(0), ArgSource::Param(1)],
    };
    assert_eq!(facts[1].edges, [edge]);
    let lowered = [
        call("core::iter::IntoIterator::into_iter", 13, false),
        call("core::iter::Iterator::next", 13, false),
    ];
    assert_eq!(facts[2].calls, lowered);
}

#[test]
fn example_loop_counts_statements_and_complexity_without_its_lowering() {
    let count = &facts_of(example())[2];
    assert_eq!((count.statements, count.top_statements), (5, 3));
    assert_eq!(kinds(count), [Kind::Loop, Kind::Branch, Kind::And]);
    let measured = count.complexity.as_ref().unwrap();
    assert_eq!((measured.cyclomatic, measured.cognitive), (4, 4));
    let and = &measured.contributions[2];
    assert_eq!((and.line, and.column), (14, 26));
}

#[test]
fn desugared_nodes_are_looked_through() {
    let mut document = example();
    let nodes = document["unit"]["functions"][2]["nodes"]
        .as_array_mut()
        .unwrap();
    let into_iter = nodes
        .iter_mut()
        .find(|n| n["id"] == "count.into_iter")
        .unwrap();
    into_iter["kind"] = json!("loop");
    assert_eq!(
        kinds(&facts_of(document)[2]),
        [Kind::Loop, Kind::Branch, Kind::And]
    );
}

#[test]
fn example_mutations_separate_source_writes_from_the_lowered_iterator() {
    let count = &facts_of(example())[2];
    let event = |root: &str, line, origin| MutationEvent {
        origin,
        root: root.into(),
        field_path: String::new(),
        line,
        escapes: false,
        delegated: false,
    };
    let expected = [
        event("total", 15, MutationOrigin::Source),
        event("iter", 13, MutationOrigin::ForDesugaring),
    ];
    assert_eq!(count.mutations, expected);
}

#[test]
fn example_passes_the_default_rules() {
    let report = crate::evaluate(facts_of(example()), &crate::config::Config::default()).unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
}

// Patterns in runtime bounds.

/// The program of the example's `count`, whose loop iterates its `items` parameter.
fn count_program(document: Value) -> String {
    let programs = run_bounds(vec![document]).unwrap();
    let (_, input) = programs.iter().find(|(f, _)| f.ends_with("count")).unwrap();
    serde_json::to_string(input).unwrap()
}

fn count_function(document: &mut Value) -> &mut Value {
    document["unit"]["functions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|function| function["id"] == "fn:count")
        .unwrap()
}

fn count_node<'a>(function: &'a mut Value, id: &str) -> &'a mut Value {
    function["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|node| node["id"] == id)
        .unwrap()
}

/// A node of `count` at its span of `count.let`, of no type.
fn count_part(function: &Value, id: &str, kind: &str, children: Value) -> Value {
    let mut part = function["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == "count.total_pat")
        .unwrap()
        .clone();
    part["id"] = json!(id);
    part["kind"] = json!(kind);
    part["children"] = children;
    part
}

/// An identifier in `count` that names `symbol`, as a pattern that reuses it does.
fn add_write(function: &mut Value, id: &str, symbol: &str) {
    let mut place = count_part(function, id, "identifier", json!([]));
    place["original_kind"] = json!("expr_path");
    function["nodes"].as_array_mut().unwrap().push(place);
    let refs = function["refs"].as_array_mut().unwrap();
    refs.push(
        json!({"node": id, "status": "resolved", "target": {"kind": "symbol", "id": symbol}}),
    );
}

/// `count` with a statement before its loop: `(symbol, _) = 0`, written as a declaration.
fn example_declaring_over(symbol: &str) -> Value {
    let mut document = example();
    let function = count_function(&mut document);
    add_write(function, "count.reused", symbol);
    let wildcard = count_part(function, "count.new", "pattern_wildcard", json!([]));
    let pattern = count_part(
        function,
        "count.names",
        "pattern_tuple",
        json!(["count.reused", "count.new"]),
    );
    let mut value = count_node(function, "count.zero").clone();
    value["id"] = json!("count.value");
    let mut declaration = count_node(function, "count.let").clone();
    declaration["id"] = json!("count.reuse");
    declaration["children"] = json!(["count.names", "count.value"]);
    let nodes = function["nodes"].as_array_mut().unwrap();
    nodes.extend([wildcard, pattern, value, declaration]);
    let block = count_node(function, "count.block");
    let children = block["children"].as_array_mut().unwrap();
    children.insert(1, json!("count.reuse"));
    document
}

#[test]
fn a_for_pattern_of_new_bindings_keeps_its_bound() {
    let mut document = example();
    let function = count_function(&mut document);
    let wildcard = count_part(function, "count.index", "pattern_wildcard", json!([]));
    let pair = count_part(
        function,
        "count.pair",
        "pattern_tuple",
        json!(["count.index", "count.item_pat"]),
    );
    function["nodes"]
        .as_array_mut()
        .unwrap()
        .extend([wildcard, pair]);
    count_node(function, "count.for")["children"][0] = json!("count.pair");
    let program = count_program(document);
    assert!(program.contains("for-index"), "{program}");
    assert!(!program.contains("Unsupported"), "{program}");
}

#[test]
fn a_for_pattern_that_writes_a_place_is_unsupported() {
    let mut document = example();
    let function = count_function(&mut document);
    add_write(function, "count.write", "count.total");
    count_node(function, "count.for")["children"][0] = json!("count.write");
    let program = count_program(document);
    assert!(
        program.contains("Iterator pattern holds more than new bindings"),
        "{program}"
    );
}

#[test]
fn a_declaration_that_reuses_a_counter_assigns_it() {
    let program = count_program(example_declaring_over("count.total"));
    assert!(
        program.contains(r#"{"Assign":{"variable":"#) && program.contains(r#""value":"Unknown"}"#),
        "{program}"
    );
    assert!(!program.contains("Unsupported"), "{program}");
}

#[test]
fn a_declaration_that_writes_an_extent_source_is_unsupported() {
    let program = count_program(example_declaring_over("count.items"));
    assert!(
        program.contains("Declaration writes an extent source"),
        "{program}"
    );
}

#[test]
fn a_value_a_pattern_compares_is_not_a_write() {
    let mut document = example_declaring_over("count.total");
    let function = count_function(&mut document);
    let literal = count_part(
        function,
        "count.compared",
        "pattern_literal",
        json!(["count.reused"]),
    );
    function["nodes"].as_array_mut().unwrap().push(literal);
    count_node(function, "count.names")["children"][0] = json!("count.compared");
    let program = count_program(document);
    assert_eq!(
        program.matches("Assign").count(),
        count_program(example()).matches("Assign").count(),
        "{program}"
    );
}

#[test]
fn a_declaration_that_reuses_anything_else_changes_nothing() {
    let plain = count_program(example());
    let program = count_program(example_declaring_over("count.iter"));
    assert!(!program.contains("Unsupported"), "{program}");
    assert_eq!(
        program.matches("Assign").count(),
        plain.matches("Assign").count(),
        "{program}"
    );
}

// Layouts.

#[test]
fn split_runs_derive_the_bundled_facts() {
    let bundled = example();
    let documents = split(&bundled);
    assert_eq!(documents[1]["unit_ref"]["digest"], SPLIT_DIGEST);
    assert_eq!(run_facts(documents).unwrap(), facts_of(bundled));
}

#[test]
fn canonical_json_sorts_keys_and_escapes_like_the_profile() {
    let value = json!({"b": [1, {"d": "é\n", "c": null}], "a": true});
    assert_eq!(
        layout::canonical(&value),
        r#"{"a":true,"b":[1,{"c":null,"d":"é\n"}]}"#
    );
    assert!(digest(&value).starts_with("sha256:"));
}

#[test]
fn split_documents_must_belong_to_their_unit() {
    let mut documents = split(&example());
    documents[0]["unit"]["configuration"] = json!(["feature=\"extra\""]);
    assert_eq!(
        error_of(documents),
        "Function fn:larger belongs to another unit document"
    );

    let mut documents = split(&example());
    documents[2]["coverage"]["layers"]["value"]["status"] = json!("unknown");
    assert_eq!(
        error_of(documents),
        "Function fn:top differs from its unit in coverage"
    );

    // A second copy of a unit document adds no function, so nothing counts twice.
    let mut documents = split(&example());
    documents.push(documents[0].clone());
    assert_eq!(run_facts(documents).unwrap(), facts_of(example()));

    let mut documents = split(&example());
    documents[0]["layout"] = json!("bundled");
    assert_eq!(
        error_of(documents),
        "The bundled unit document has no function bodies"
    );

    let mut documents = split(&example());
    documents[0]["layout"] = json!("neither");
    assert!(error_of(documents).starts_with(
        "Invalid compat.cpg document: unknown variant `neither`, expected `bundled` or `split`"
    ));
}

/// The example, as another compilation of the same source.
fn another_unit() -> Value {
    let mut other = example();
    other["unit"]["id"] = json!("unit:other");
    other
}

#[test]
fn a_run_reads_several_units_in_either_layout() {
    let (first, second) = (facts_of(example()), facts_of(another_unit()));
    let joined: Vec<_> = first.iter().chain(&second).cloned().collect();
    let bundled = run_facts(vec![example(), another_unit()]).unwrap();
    assert_eq!(bundled, joined);

    let mut documents = split(&example());
    documents.extend(split(&another_unit()));
    assert_eq!(run_facts(documents).unwrap(), joined);

    // A bundled unit reads first, whichever order the documents are named in.
    let mut documents = split(&another_unit());
    documents.push(example());
    assert_eq!(run_facts(documents).unwrap(), joined);
}

#[test]
fn a_run_reads_one_unit_from_several_documents() {
    let bundled = example();
    let mut batches = [bundled.clone(), bundled.clone()];
    let functions = bundled["unit"]["functions"].as_array().unwrap();
    let (first, rest) = functions.split_at(1);
    batches[0]["unit"]["functions"] = json!(first);
    batches[1]["unit"]["functions"] = json!(rest);

    let mut read = run_facts(batches.to_vec()).unwrap();
    let mut whole = facts_of(bundled);
    read.sort_by(|a, b| a.id.cmp(&b.id));
    whole.sort_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(read, whole);
}

#[test]
fn a_run_reads_a_function_once() {
    let documents = vec![example(), example()];
    assert!(error_of(documents).contains("appears more than once"));

    let mut documents = split(&example());
    documents.push(example());
    assert!(error_of(documents).contains("appears more than once"));
}

#[test]
fn a_function_a_macro_writes_is_outside_a_runs_rule_facts() {
    let mut document = example();
    let measured = facts_of(document.clone()).len();
    written_by_a_macro(&mut document["unit"]["functions"][0]);
    assert_eq!(facts_of(document).len(), measured - 1);
}

/// The example with `larger` written by a macro and calling into the file system.
fn macro_writing_io() -> Value {
    let mut document = example();
    for definition in document["unit"]["definitions"].as_array_mut().unwrap() {
        if definition["id"] == "def:Ord.max" {
            definition["stable_identity"] = json!("std::fs::write");
            definition["name"] = json!("std::fs::write");
        }
    }
    let function = document["unit"]["functions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|function| function["id"] == "fn:larger")
        .unwrap();
    written_by_a_macro(function);
    document
}

fn io_labels(inputs: &super::RunInputs, id: &str) -> Vec<String> {
    inputs.effects[id]
        .iter()
        .filter(|effect| matches!(effect.kind, crate::facts::EffectKind::Io))
        .map(|effect| effect.label.clone())
        .collect()
}

#[test]
fn what_a_macro_writes_reaches_its_callers_and_is_not_reported() {
    let records = run_records(vec![macro_writing_io()], Demand::default()).unwrap();

    let inputs = super::run_inputs(records, &crate::config::Config::default()).unwrap();

    assert!(inputs.facts.iter().all(|fact| fact.id != "example::larger"));
    assert!(!inputs.effects.contains_key("example::larger"));
    assert_eq!(io_labels(&inputs, "example::top"), ["std::fs::write"]);
}

#[test]
fn an_excluded_macro_function_gives_its_callers_nothing() {
    let mut records = run_records(vec![macro_writing_io()], Demand::default()).unwrap();
    let generated = records
        .iter_mut()
        .find(|record| record.identity == "example::larger")
        .unwrap();
    generated.path = "generated/larger.rs".into();
    let config = crate::config::Config::parse("exclude = [\"generated/**\"]\n").unwrap();

    let inputs = super::run_inputs(records, &config).unwrap();

    assert!(io_labels(&inputs, "example::top").is_empty());
}

/// Points every span in `value` at `file`.
fn moved_to(value: &mut Value, file: &str) {
    match value {
        Value::Object(fields) => {
            if fields.contains_key("start") && fields.contains_key("end") {
                fields.insert("file".into(), json!(file));
            }
            fields.values_mut().for_each(|field| moved_to(field, file));
        }
        Value::Array(items) => items.iter_mut().for_each(|item| moved_to(item, file)),
        _ => {}
    }
}

/// The example with `larger`, which calls into the file system, in a file the build wrote.
fn build_writing_io(path: &str) -> Value {
    let mut document = example();
    for definition in document["unit"]["definitions"].as_array_mut().unwrap() {
        if definition["id"] == "def:Ord.max" {
            definition["stable_identity"] = json!("std::fs::write");
            definition["name"] = json!("std::fs::write");
        }
    }
    let files = document["unit"]["files"].as_array_mut().unwrap();
    let mut generated = files[0].clone();
    generated["id"] = json!("file:generated");
    generated["path"] = json!(path);
    generated["origin"] = json!("generated");
    generated["generated_by"] = json!("build script");
    files.push(generated);
    let function = document["unit"]["functions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|function| function["id"] == "fn:larger")
        .unwrap();
    moved_to(function, "file:generated");
    document
}

#[test]
fn what_the_build_writes_reaches_its_callers_and_is_not_reported() {
    for path in ["target/out/generated.rs", "../elsewhere/out/generated.rs"] {
        let records = run_records(vec![build_writing_io(path)], Demand::default()).unwrap();
        let larger = records
            .iter()
            .find(|record| record.identity == "example::larger")
            .unwrap();
        let super::records::Measured::Generated(observation) = &larger.measured else {
            panic!("{path}: a function the build wrote is not generated");
        };
        assert!(observation.generated_file);

        // The default exclusion matches `target/**`, and selects original source only.
        let inputs = super::run_inputs(records, &crate::config::Config::default()).unwrap();

        assert!(inputs.facts.iter().all(|fact| fact.id != "example::larger"));
        assert_eq!(
            io_labels(&inputs, "example::top"),
            ["std::fs::write"],
            "{path}"
        );
    }
}

#[test]
fn a_function_a_macro_only_wraps_stays_its_authors() {
    let mut document = example();
    let measured = facts_of(document.clone()).len();

    wrapped_by_a_macro(&mut document["unit"]["functions"][0]);

    assert_eq!(facts_of(document).len(), measured);
}

/// The example with its first function's span running backwards from its signature.
fn with_an_unreadable_function() -> Value {
    let mut document = example();
    let function = &mut document["unit"]["functions"][0];
    function["span"]["end"] = json!(function["signature"]["span"]["start"].as_u64().unwrap() - 1);
    document
}

#[test]
fn a_run_refuses_a_function_it_cannot_read() {
    let error = error_of(vec![with_an_unreadable_function()]);

    assert!(error.contains("not a character range"), "{error}");
}

#[test]
fn a_capture_reports_a_function_it_cannot_read_and_keeps_the_rest() {
    let document = layout::bundle(vec![with_an_unreadable_function()]).unwrap();

    let records = super::records::records_with_gaps(&document, Demand::default()).unwrap();

    let [first, rest @ ..] = records.as_slice() else {
        panic!("no records");
    };
    let super::records::Measured::Unavailable(reason) = &first.measured else {
        panic!("the unreadable function was measured");
    };
    assert!(reason.contains("not a character range"), "{reason}");
    assert!(!rest.is_empty());
    for record in rest {
        assert!(
            matches!(record.measured, super::records::Measured::Known(_)),
            "{}",
            record.name
        );
    }
}

#[test]
fn documents_outside_the_profile_are_rejected() {
    let mut newer = example();
    newer["profile"]["version"] = json!("0.2.0");
    assert!(error_of(vec![newer]).starts_with("Unsupported document"));

    let mut extra = example();
    extra["unit"]["functions"][0]["nodes"][0]["role"] = json!("tail");
    assert!(error_of(vec![extra]).contains("unknown field `role`"));

    let mut undeclared = example();
    undeclared["coverage"]["capabilities"]
        .as_object_mut()
        .unwrap()
        .remove("aliasing");
    assert_eq!(
        error_of(vec![undeclared]),
        "Coverage does not declare aliasing"
    );

    let mut no_content = example();
    no_content["unit"]["files"][0]
        .as_object_mut()
        .unwrap()
        .remove("content");
    assert_eq!(
        error_of(vec![no_content]),
        "File file:lib has no content; rule facts need source text"
    );
}

#[test]
fn malformed_trees_are_rejected() {
    let mut twice = example();
    twice["unit"]["functions"][0]["nodes"][0]["children"] = json!(["larger.max", "larger.a"]);
    assert_eq!(error_of(vec![twice]), "Node larger.a has two parents");

    let mut dangling = example();
    dangling["unit"]["functions"][0]["nodes"][0]["children"] = json!(["larger.ghost"]);
    assert_eq!(
        error_of(vec![dangling]),
        "Function fn:larger: unknown node larger.ghost"
    );
}

#[test]
fn complexity_is_unavailable_without_the_syntax_layer() {
    let mut document = example();
    document["coverage"]["layers"]["ast"]["status"] = json!("unsupported");
    assert!(
        facts_of(document)
            .iter()
            .all(|facts| facts.complexity.is_none())
    );
}

#[test]
fn a_mutated_place_must_say_whether_the_write_escapes() {
    let mut document = example();
    let places = &mut document["unit"]["functions"][2]["places"];
    places[4].as_object_mut().unwrap().remove("escapes");
    assert_eq!(
        error_of(vec![document]),
        "Place count.place.total_write is mutated but does not say whether the write escapes"
    );
}

// Focused fixtures over the example's unit tables.

struct Fixture {
    source: &'static str,
    nodes: Vec<Value>,
    refs: Vec<Value>,
    places: Vec<Value>,
    symbols: Vec<Value>,
    definitions: Vec<Value>,
    types: Vec<Value>,
    parameters: Vec<Value>,
    receiver: Option<Value>,
}

impl Fixture {
    fn new(source: &'static str) -> Self {
        Self {
            source,
            nodes: vec![],
            refs: vec![],
            places: vec![],
            symbols: vec![],
            definitions: vec![],
            types: vec![],
            parameters: vec![],
            receiver: None,
        }
    }

    /// The first `text` at or after the first `after`.
    fn span(&self, text: &str, after: &str) -> Value {
        let base = self
            .source
            .find(after)
            .unwrap_or_else(|| panic!("{after:?} not in source"));
        let start = base
            + self.source[base..]
                .find(text)
                .unwrap_or_else(|| panic!("{text:?} not after {after:?}"));
        json!({"file": "file:lib", "start": start, "end": start + text.len()})
    }

    /// `(id, kind)` at the first `text` after `after`.
    fn node(
        &mut self,
        (id, kind): (&str, &str),
        (text, after): (&str, &str),
        children: &[&str],
    ) -> &mut Value {
        let span = self.span(text, after);
        let node = json!({"id": id, "kind": kind, "original_kind": kind, "span": span, "children": children,
                          "provenance": {"origin": "source"}});
        self.nodes.push(node);
        self.nodes.last_mut().unwrap()
    }

    fn symbol(&mut self, id: &str, name: &str, kind: &str) {
        self.symbols.push(
            json!({"id": id, "name": name, "kind": kind, "scope": "fn:f", "mutable": true,
                         "type": "type:u32"}),
        );
    }

    fn reference(&mut self, node: &str, (target_kind, target): (&str, &str), extra: Value) {
        let mut record = json!({"node": node, "status": "resolved", "target": {"kind": target_kind, "id": target}});
        record
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        self.refs.push(record);
    }

    fn definition(
        &mut self,
        (id, kind): (&str, &str),
        (name, scope): (&str, &str),
        modifiers: &[&str],
    ) {
        self.definitions.push(
            json!({"id": id, "kind": kind, "name": name, "stable_identity": name,
                                     "scope": scope, "modifiers": modifiers}),
        );
    }

    fn document(self, signature_text: &str) -> Value {
        let whole = self.span(self.source.trim_end(), "");
        let signature_span = self.span(signature_text, "");
        let mut document = example();
        let unit = &mut document["unit"];
        unit["files"][0]["content"] = json!(self.source);
        unit["definitions"]
            .as_array_mut()
            .unwrap()
            .extend(self.definitions);
        unit["definitions"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "def:f", "kind": "function",
            "name": "example::f", "stable_identity": "example::f", "scope": "unit"}));
        unit["types"].as_array_mut().unwrap().extend(self.types);
        unit["instances"] = json!([]);
        let mut signature = json!({"span": signature_span, "parameters": self.parameters,
            "result": "type:u32", "generics": [], "lifetimes": [], "outlives": [], "modifiers": []});
        if let Some(receiver) = self.receiver {
            signature["receiver"] = receiver;
        }
        unit["functions"] = json!([{"id": "fn:f", "definition": "def:f", "name": "f", "span": whole,
            "signature": signature, "root": self.nodes[0]["id"], "nodes": self.nodes,
            "cfg": {"entry": "entry", "exits": [], "edges": []}, "symbols": self.symbols, "accesses": [],
            "refs": self.refs, "places": self.places, "values": []}]);
        document
    }
}

const FLOW: &str = "fn flow(x: Option<u32>, y: u32) -> u32 {
    let Some(v) = x else { return 0 };
    'outer: loop {
        if y > 1 { break 'outer; } else if y > 2 { continue; } else { break; }
    }
    match v {
        0 if y == 0 => 1,
        _ => flow(None, y)?,
    }
}
";

fn flow_declaration(fx: &mut Fixture) {
    fx.node(("b0", "block"), ("{\n    let", ""), &["s1", "s2", "m"]);
    fx.node(
        ("s1", "local_declaration"),
        ("let Some(v) = x else { return 0 };", ""),
        &["p1", "x1", "e1"],
    );
    fx.node(("p1", "pattern_constructor"), ("Some(v)", "let "), &[]);
    fx.node(("x1", "identifier"), ("x", "= "), &[]);
    fx.node(("e1", "block"), ("{ return 0 }", "else"), &["r1"]);
    fx.node(("r1", "return"), ("return 0", ""), &["z1"]);
    fx.node(("z1", "literal"), ("0", "return "), &[]);
}

fn flow_loop(fx: &mut Fixture) {
    let if_text = "if y > 1 { break 'outer; } else if y > 2 { continue; } else { break; }";
    fx.node(
        ("s2", "expression_statement"),
        ("'outer: loop {", ""),
        &["l1"],
    )["span"]["end"] = json!(FLOW.find("\n    }").unwrap() + 6);
    fx.node(("l1", "loop"), ("'outer: loop {", ""), &["lb"])["label"] = json!("'outer");
    let end = FLOW.find("\n    }").unwrap() + 6;
    fx.nodes.last_mut().unwrap()["span"]["end"] = json!(end);
    fx.node(("lb", "block"), ("{\n        if", "loop"), &["si"])["span"]["end"] = json!(end);
    fx.node(("si", "expression_statement"), (if_text, ""), &["i1"]);
    fx.node(("i1", "if"), (if_text, ""), &["c1", "t1", "i2"]);
    fx.node(("c1", "operator"), ("y > 1", ""), &["y1", "one"])["operator"] = json!("gt");
    fx.node(("y1", "identifier"), ("y", "if "), &[]);
    fx.node(("one", "literal"), ("1", "y > "), &[]);
    fx.node(("t1", "block"), ("{ break 'outer; }", ""), &["sb"]);
    fx.node(
        ("sb", "expression_statement"),
        ("break 'outer;", ""),
        &["k1"],
    );
    fx.node(("k1", "break"), ("break 'outer", ""), &[])["label"] = json!("'outer");
    fx.node(
        ("i2", "if"),
        ("if y > 2 { continue; } else { break; }", ""),
        &["c2", "t2", "e2"],
    );
    fx.node(("c2", "operator"), ("y > 2", ""), &["y2", "two"])["operator"] = json!("gt");
    fx.node(("y2", "identifier"), ("y", "else if "), &[]);
    fx.node(("two", "literal"), ("2", "y > 2"), &[]);
    fx.node(("t2", "block"), ("{ continue; }", ""), &["sc"]);
    fx.node(("sc", "expression_statement"), ("continue;", ""), &["k2"]);
    fx.node(("k2", "continue"), ("continue", ""), &[]);
    fx.node(("e2", "block"), ("{ break; }", ""), &["sk"]);
    fx.node(
        ("sk", "expression_statement"),
        ("break;", "{ break; }"),
        &["k3"],
    );
    fx.node(("k3", "break"), ("break", "{ break; }"), &[]);
}

fn flow_match(fx: &mut Fixture) {
    let start = FLOW.find("match v").unwrap();
    let end = FLOW.rfind("\n    }").unwrap() + 6;
    fx.node(("m", "match"), ("match v", ""), &["v1", "a1", "a2"])["span"]["end"] = json!(end);
    assert!(end > start);
    fx.node(("v1", "identifier"), ("v", "match "), &[]);
    fx.node(
        ("a1", "match_arm"),
        ("0 if y == 0 => 1", ""),
        &["pl", "g1", "o1"],
    );
    fx.node(("pl", "pattern_literal"), ("0", "match v {\n        "), &[]);
    fx.node(("g1", "match_guard"), ("if y == 0", ""), &["c3"]);
    fx.node(("c3", "operator"), ("y == 0", ""), &["y3", "zz"])["operator"] = json!("eq");
    fx.node(("y3", "identifier"), ("y", "0 if "), &[]);
    fx.node(("zz", "literal"), ("0", "y == "), &[]);
    fx.node(("o1", "literal"), ("1", "=> "), &[]);
    fx.node(
        ("a2", "match_arm"),
        ("_ => flow(None, y)?", ""),
        &["pw", "q1"],
    );
    fx.node(("pw", "pattern_wildcard"), ("_", "1,\n"), &[]);
    fx.node(("q1", "propagate"), ("flow(None, y)?", ""), &["f1"])["token"] =
        fx_span(FLOW, "?", "flow(None");
    fx.node(("f1", "call"), ("flow(None, y)", ""), &["fc", "n1", "y4"]);
    fx.node(("fc", "identifier"), ("flow", "_ => "), &[]);
    fx.node(("n1", "identifier"), ("None", ""), &[]);
    fx.node(("y4", "identifier"), ("y", "None, "), &[]);
}

fn fx_span(source: &str, text: &str, after: &str) -> Value {
    let base = source.find(after).unwrap();
    let start = base + source[base..].find(text).unwrap();
    json!({"file": "file:lib", "start": start, "end": start + text.len()})
}

fn flow() -> Value {
    let mut fx = Fixture::new(FLOW);
    flow_declaration(&mut fx);
    flow_loop(&mut fx);
    flow_match(&mut fx);
    fx.symbol("x", "x", "parameter");
    fx.symbol("y", "y", "parameter");
    fx.parameters = vec![
        json!({"position": 0, "symbol": "x", "type": "type:u32"}),
        json!({"position": 1, "symbol": "y", "type": "type:u32"}),
    ];
    fx.reference("f1", ("definition", "def:f"), json!({"dispatch": "static"}));
    fx.reference("n1", ("constructor", "def:None"), json!({}));
    fx.reference("y4", ("symbol", "y"), json!({}));
    fx.definition(
        ("def:None", "variant"),
        ("core::option::Option::None", "library"),
        &[],
    );
    fx.document("fn flow(x: Option<u32>, y: u32) -> u32")
}

#[test]
fn control_flow_constructs_follow_the_profile() {
    let facts = &facts_of(flow())[0];
    use Kind::*;
    // The first arm adds nothing, so it has no contribution.
    let expected = [
        Branch,
        Loop,
        Branch,
        Jump,
        ElseIf,
        Else,
        Selection,
        Guard,
        Alternative,
        Recursion,
        Propagate,
    ];
    assert_eq!(kinds(facts), expected);
    let measured = facts.complexity.as_ref().unwrap();
    assert_eq!((measured.cyclomatic, measured.cognitive), (8, 11));
    let propagate = measured
        .contributions
        .iter()
        .find(|point| point.kind == Propagate)
        .unwrap();
    assert_eq!((propagate.line, propagate.column), (8, 27));
}

#[test]
fn statements_count_block_children_and_bare_arm_bodies() {
    let facts = &facts_of(flow())[0];
    assert_eq!((facts.statements, facts.top_statements), (10, 3));
}

#[test]
fn recursive_calls_are_edges_with_argument_sources() {
    let facts = &facts_of(flow())[0];
    let edge = Edge {
        callee: "example::f".into(),
        line: 8,
        dynamic: false,
        required: false,
        args: vec![ArgSource::Const, ArgSource::Param(1)],
    };
    assert_eq!(facts.edges, [edge]);
    assert!(
        facts.calls.is_empty(),
        "unit callees are not external calls"
    );
}

/// Gives a call's reference in the document's first function these `arguments`.
fn bind(document: &mut Value, call: &str, arguments: Value) {
    let refs = document["unit"]["functions"][0]["refs"]
        .as_array_mut()
        .unwrap();
    let reference = refs.iter_mut().find(|it| it["node"] == call).unwrap();
    reference["arguments"] = arguments;
}

#[test]
fn an_edge_places_each_argument_at_the_parameter_it_binds() {
    let edge_arguments = |arguments: Value| {
        let mut document = flow();
        bind(&mut document, "f1", arguments);
        facts_of(document)[0].edges[0].args.clone()
    };
    use ArgSource::{Const, Other, Param};
    assert_eq!(
        edge_arguments(json!([{"position": 1}, {"position": 0}])),
        [Param(1), Const]
    );
    assert_eq!(
        edge_arguments(json!([{"spread": "mapping"}, {"position": 1}])),
        [Other, Param(1)],
        "a spread has no position, and the parameter it skips takes its default"
    );
    assert_eq!(
        edge_arguments(json!([{"position": 0}, {"position": 1}])),
        [Const, Param(1)]
    );
}

/// `flow`'s call of `f`, with `f` a method, `change` made to its definition and its reference.
fn method_edge(change: impl FnOnce(&mut Value, &mut Value)) -> Vec<ArgSource> {
    let mut document = flow();
    let definitions = document["unit"]["definitions"].as_array().unwrap();
    let at = definitions
        .iter()
        .position(|it| it["id"] == "def:f")
        .unwrap();
    let refs = document["unit"]["functions"][0]["refs"].as_array().unwrap();
    let call_at = refs.iter().position(|it| it["node"] == "f1").unwrap();
    let mut callee = definitions[at].clone();
    let mut call = refs[call_at].clone();
    callee["kind"] = json!("method");
    change(&mut callee, &mut call);
    document["unit"]["definitions"][at] = callee;
    document["unit"]["functions"][0]["refs"][call_at] = call;
    facts_of(document)[0].edges[0].args.clone()
}

#[test]
fn an_edge_leaves_out_a_methods_receiver() {
    use ArgSource::{Const, Param};
    // Whether a call by path passes it or a call of a class binds it itself.
    let bound = |arguments: Value| method_edge(|_, call| call["arguments"] = arguments);
    assert_eq!(
        method_edge(|_, _| {}),
        [Param(1)],
        "by path, it's written first"
    );
    assert_eq!(bound(json!([{"position": 0}, {"position": 1}])), [Param(1)]);
    assert_eq!(
        bound(json!([{"position": 2}, {"position": 1}])),
        [Param(1), Const],
        "a call of a class passes no receiver, so its first argument can bind the second parameter"
    );
}

#[test]
fn an_edge_of_a_static_method_leaves_out_the_receiver_it_isnt_passed() {
    use ArgSource::{Const, Param};
    // Read as a method call, `flow(None, y)`'s first child is that receiver.
    let args = method_edge(|callee, call| {
        callee["callable"] =
            json!({"parameters": ["type:u32", "type:u32"], "result": "type:u32", "generics": 0});
        call["dispatch"] = json!("method");
        call["arguments"] = json!([{}, {"position": 1}, {"position": 0}]);
    });
    assert_eq!(args, [Param(1), Const]);
}

#[test]
fn a_binding_that_doesnt_fit_its_call_is_an_error() {
    let mut document = flow();
    bind(&mut document, "f1", json!([{"position": 0}]));
    assert!(error_of(vec![document]).contains("Call f1: binds 1 arguments, and has 2"));

    let mut document = flow();
    bind(
        &mut document,
        "f1",
        json!([{"position": 0, "value": "y4"}, {}]),
    );
    assert!(error_of(vec![document]).contains("Call f1: y4 isn't a child of its argument"));
}

#[test]
fn a_memory_write_reads_the_argument_bound_to_its_position() {
    let class = |arguments: Value| {
        let mut document = library_calls();
        bind(&mut document, "c1", arguments);
        facts_of(document)[0].calls[1].library
    };
    assert_eq!(class(json!([{"position": 0}])), Some(LibraryClass::Pure));
    assert_eq!(
        class(json!([{"position": 1}])),
        Some(LibraryClass::Effect(EffectKind::Io)),
        "the buffer is another parameter, so the first takes its default"
    );

    // What runs takes a receiver, so its first parameter after it is 1, whether or not the call
    // passes the receiver.
    let method = |arguments: Value| {
        let mut document = library_calls();
        let definitions = document["unit"]["definitions"].as_array_mut().unwrap();
        let fprintf = definitions.iter_mut().find(|it| it["id"] == "def:fprintf");
        fprintf.unwrap()["kind"] = json!("method");
        bind(&mut document, "c1", arguments);
        facts_of(document)[0].calls[1].library
    };
    assert_eq!(method(json!([{"position": 1}])), Some(LibraryClass::Pure));
    assert_eq!(
        method(json!([{"position": 0}])),
        Some(LibraryClass::Effect(EffectKind::Io))
    );
}

const EFFECTS: &str = "fn effects(p: fn(), mut v: Vec<u32>) {
    unsafe { raw() };
    raw();
    COUNTER;
    p();
    let f = || 1;
    f();
    missing();
    v.push(1);
}
";

fn effects_statements(fx: &mut Fixture) {
    fx.node(
        ("b", "block"),
        ("{\n    unsafe", ""),
        &["s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8"],
    )["span"]["end"] = json!(EFFECTS.trim_end().len());
    fx.node(
        ("s1", "expression_statement"),
        ("unsafe { raw() };", ""),
        &["u1"],
    );
    fx.node(("u1", "block"), ("unsafe { raw() }", ""), &["c1"])["modifiers"] = json!(["unsafe"]);
    fx.node(("c1", "call"), ("raw()", ""), &["r1"]);
    fx.node(("r1", "identifier"), ("raw", ""), &[]);
    fx.node(("s2", "expression_statement"), ("raw();", "};"), &["c2"]);
    fx.node(("c2", "call"), ("raw()", "};"), &["r2"]);
    fx.node(("r2", "identifier"), ("raw", "};"), &[]);
    fx.node(("s3", "expression_statement"), ("COUNTER;", ""), &["k"]);
    fx.node(("k", "identifier"), ("COUNTER", ""), &[]);
    fx.node(("s4", "expression_statement"), ("p();", ""), &["c4"]);
    fx.node(("c4", "call"), ("p()", ""), &["pp"]);
    fx.node(("pp", "identifier"), ("p", "COUNTER;"), &[])["type"] = json!("type:fnptr");
    fx.node(
        ("s5", "local_declaration"),
        ("let f = || 1;", ""),
        &["fp", "cl"],
    );
    fx.node(("fp", "pattern_binding"), ("f", "let "), &[]);
    fx.node(("cl", "closure"), ("|| 1", ""), &["one"]);
    fx.node(("one", "literal"), ("1", "|| "), &[]);
    fx.node(("s6", "expression_statement"), ("f();", ""), &["c6"]);
    fx.node(("c6", "call"), ("f()", ""), &["ff"]);
    fx.node(("ff", "identifier"), ("f", "1;\n"), &[]);
    fx.node(("s7", "expression_statement"), ("missing();", ""), &["c7"]);
    fx.node(("c7", "call"), ("missing()", ""), &["mm"]);
    fx.node(("mm", "identifier"), ("missing", ""), &[]);
    fx.node(("s8", "expression_statement"), ("v.push(1);", ""), &["c8"]);
    fx.node(("c8", "call"), ("v.push(1)", ""), &["vv", "one8"]);
    fx.node(("vv", "identifier"), ("v", "v.push"), &[]);
    fx.node(("one8", "literal"), ("1", "push("), &[]);
}

fn effects() -> Value {
    let mut fx = Fixture::new(EFFECTS);
    effects_statements(&mut fx);
    fx.symbol("p", "p", "parameter");
    fx.symbol("v", "v", "parameter");
    fx.symbol("f", "f", "local");
    fx.parameters = vec![
        json!({"position": 0, "symbol": "p", "type": "type:fnptr"}),
        json!({"position": 1, "symbol": "v", "type": "type:u32"}),
    ];
    fx.types.push(json!({"id": "type:fnptr", "kind": "function", "spelling": "fn()", "parameters": [], "result": "type:u32"}));
    effects_references(&mut fx);
    fx.places.push(
        json!({"id": "pv", "node": "vv", "root": {"symbol": "v"}, "path": [], "access": "read",
                          "mode": "exclusive", "escapes": false}),
    );
    fx.document("fn effects(p: fn(), mut v: Vec<u32>)")
}

fn effects_references(fx: &mut Fixture) {
    fx.definition(
        ("def:raw", "function"),
        ("ffi::raw", "library"),
        &["unsafe"],
    );
    fx.definition(
        ("def:COUNTER", "static"),
        ("ffi::COUNTER", "library"),
        &["mutable"],
    );
    fx.definition(
        ("def:push", "method"),
        ("alloc::vec::Vec::<T>::push", "library"),
        &[],
    );
    fx.reference(
        "c1",
        ("definition", "def:raw"),
        json!({"dispatch": "static"}),
    );
    fx.reference(
        "c2",
        ("definition", "def:raw"),
        json!({"dispatch": "static"}),
    );
    fx.reference("k", ("definition", "def:COUNTER"), json!({}));
    fx.reference("c4", ("symbol", "p"), json!({"dispatch": "function_value"}));
    fx.reference(
        "c6",
        ("symbol", "f"),
        json!({"dispatch": "function_value", "closure": "cl"}),
    );
    fx.refs
        .push(json!({"node": "c7", "status": "unresolved", "reason": "no such function"}));
    fx.refs.push(json!({"node": "c8", "status": "resolved", "dispatch": "method",
                        "target": {"kind": "library_operation", "id": "def:push", "operation": "rust:Vec.push"}}));
}

#[test]
fn effects_cover_unsafe_code_and_mutable_statics() {
    let facts = &facts_of(effects())[0];
    let effect = |kind, detail: &str, line| EffectEvent {
        kind,
        detail: detail.into(),
        line,
    };
    let expected = [
        effect(EffectKind::Unsafe, "unsafe block", 2),
        effect(EffectKind::Unsafe, "call to unsafe fn ffi::raw", 3),
        effect(EffectKind::Global, "static mut ffi::COUNTER", 4),
    ];
    assert_eq!(facts.effects, expected);
}

#[test]
fn calls_through_values_are_dynamic_unless_they_invoke_a_local_closure() {
    let facts = &facts_of(effects())[0];
    let expected = [
        call("ffi::raw", 2, false),
        call("ffi::raw", 3, false),
        call("<fn pointer>", 5, true),
        call("<unresolved>", 8, true),
        // An identity keeps the generics that a callee's name leaves out.
        CallEvent {
            library_callee: Some("alloc::vec::Vec::<T>::push".into()),
            ..call("alloc::vec::Vec::push", 9, false)
        },
    ];
    assert_eq!(facts.calls, expected);
    assert!(kinds(facts).is_empty(), "a closure nests but adds no score");
    assert_eq!(facts.mutations.len(), 1);
}

const LIBRARY: &str = "fn library(buffer: B, file: F) {
    os.WriteFile();
    fmt.Fprintf(buffer);
    fmt.Fprintf(file);
    strings.ToUpper();
    example.com/lib.Do();
    workspace_call();
}
";

/// Statement `index`: a call of `definition`, with these argument nodes after its callee.
fn library_call(
    fx: &mut Fixture,
    index: usize,
    (text, definition): (&str, &str),
    arguments: &[&str],
) {
    let (statement, call, callee) = (
        format!("s{index}"),
        format!("c{index}"),
        format!("n{index}"),
    );
    let mut children = vec![callee.as_str()];
    children.extend(arguments);
    fx.node((&statement, "expression_statement"), (text, ""), &[&call]);
    fx.node((&call, "call"), (text, ""), &children);
    fx.node((&callee, "identifier"), (text, ""), &[]);
    fx.reference(
        &call,
        ("definition", definition),
        json!({"dispatch": "static"}),
    );
}

fn library_definition(fx: &mut Fixture, id: &str, key: &str) {
    fx.definitions
        .push(json!({"id": id, "kind": "function", "name": key,
        "stable_identity": format!("go::{key}"), "scope": "library", "standard": true,
        "operation": format!("go:{key}")}));
}

/// A Go document's calls: one per library class, and one outside the library.
fn library_calls() -> Value {
    let mut fx = Fixture::new(LIBRARY);
    let statements = ["s0", "s1", "s2", "s3", "s4", "s5"];
    fx.node(("root", "block"), ("{\n    os", ""), &statements)["span"]["end"] =
        json!(LIBRARY.trim_end().len());
    library_call(&mut fx, 0, ("os.WriteFile", "def:write"), &[]);
    library_call(
        &mut fx,
        1,
        ("fmt.Fprintf(buffer)", "def:fprintf"),
        &["to_buffer"],
    );
    library_call(
        &mut fx,
        2,
        ("fmt.Fprintf(file)", "def:fprintf"),
        &["to_file"],
    );
    library_call(&mut fx, 3, ("strings.ToUpper", "def:upper"), &[]);
    library_call(&mut fx, 4, ("example.com/lib.Do", "def:do"), &[]);
    library_call(&mut fx, 5, ("workspace_call", "def:near"), &[]);

    fx.node(("to_buffer", "identifier"), ("buffer", "Fprintf"), &[])["type"] = json!("type:buffer");
    fx.node(("to_file", "identifier"), ("file", "Fprintf(file"), &[])["type"] = json!("type:file");
    fx.types
        .push(json!({"id": "type:buffer", "kind": "opaque", "spelling": "*bytes.Buffer"}));
    fx.types
        .push(json!({"id": "type:file", "kind": "opaque", "spelling": "*os.File"}));

    library_definition(&mut fx, "def:write", "os.WriteFile");
    library_definition(&mut fx, "def:fprintf", "fmt.Fprintf");
    library_definition(&mut fx, "def:upper", "strings.ToUpper");
    library_definition(&mut fx, "def:do", "example.com/lib.Do");
    fx.definition(
        ("def:near", "function"),
        ("example::near", "workspace"),
        &[],
    );

    let mut document = fx.document("fn library(buffer: B, file: F)");
    document["producer"]["namespace"] = json!("go");
    document
}

#[test]
fn library_calls_carry_the_class_their_namespace_gives_them() {
    let facts = &facts_of(library_calls())[0];
    let io = Some(LibraryClass::Effect(EffectKind::Io));
    let unknown = Some(LibraryClass::Effect(EffectKind::Unknown));
    let classes: Vec<_> = facts
        .calls
        .iter()
        .map(|call| (call.line, call.library))
        .collect();
    let expected = [
        (2, io),
        (3, Some(LibraryClass::Pure)),
        (4, io),
        (5, Some(LibraryClass::Pure)),
        (6, unknown),
        (7, None),
    ];
    assert_eq!(classes, expected);
}

#[test]
fn a_namespace_without_classes_leaves_library_calls_unclassified() {
    let mut document = library_calls();
    document["producer"]["namespace"] = json!("rust");
    let facts = &facts_of(document)[0];
    assert!(facts.calls.iter().all(|call| call.library.is_none()));
}

#[test]
fn a_library_call_says_which_callee_it_is_and_a_workspace_call_does_not() {
    let facts = &facts_of(library_calls())[0];
    let named = facts
        .calls
        .iter()
        .filter(|call| call.library_callee.is_some());
    assert_eq!(
        named.count(),
        facts.calls.iter().filter(|call| call.line < 7).count()
    );
    assert!(
        facts
            .calls
            .iter()
            .filter(|call| call.line == 7)
            .all(|call| call.library_callee.is_none())
    );
}

#[test]
fn a_memory_write_stays_an_effect_when_its_argument_has_no_type() {
    let mut document = library_calls();
    let nodes = document["unit"]["functions"][0]["nodes"]
        .as_array_mut()
        .unwrap();
    for node in nodes.iter_mut() {
        if node["id"] == "to_buffer" {
            node.as_object_mut().unwrap().remove("type");
        }
    }
    let facts = &facts_of(document)[0];
    let io = Some(LibraryClass::Effect(EffectKind::Io));
    assert_eq!(facts.calls[1].library, io);
}

#[test]
fn a_library_call_without_a_key_takes_the_unlisted_class() {
    let mut document = library_calls();
    let definitions = document["unit"]["definitions"].as_array_mut().unwrap();
    for definition in definitions.iter_mut() {
        if definition["id"] == "def:write" {
            definition.as_object_mut().unwrap().remove("operation");
        }
    }
    let facts = &facts_of(document)[0];
    let unknown = Some(LibraryClass::Effect(EffectKind::Unknown));
    assert_eq!(facts.calls[0].library, unknown);
}

const SELECTED: &str = "fn selected(a: A, b: B, c: C, d: D) {
    a.branch();
    b.clone();
    c.clone();
    d.clone();
}
";

/// A library trait member, or a key, as a definition of a standard method.
fn standard_method(fx: &mut Fixture, id: &str, key: &str) {
    fx.definitions
        .push(json!({"id": id, "kind": "method", "name": key,
        "stable_identity": format!("std::{key}"), "scope": "library", "standard": true,
        "operation": format!("rust:{key}")}));
}

/// Rust trait calls: one selecting a pure standard implementation, one selecting a standard
/// implementation the table doesn't list, one selecting a workspace one, and one selecting none.
fn selected_calls() -> Value {
    let mut fx = Fixture::new(SELECTED);
    let statements = ["s0", "s1", "s2", "s3"];
    fx.node(("root", "block"), ("{\n    a", ""), &statements)["span"]["end"] =
        json!(SELECTED.trim_end().len());
    let calls = [
        ("a.branch()", "def:branch", Some("def:result_branch")),
        ("b.clone()", "def:clone", Some("def:vec_clone")),
        ("c.clone()", "def:clone", Some("def:data_clone")),
        ("d.clone()", "def:clone", None),
    ];
    for (index, (text, declared, selected)) in calls.into_iter().enumerate() {
        library_call(&mut fx, index, (text, declared), &[]);
        let reference = fx.refs.last_mut().unwrap();
        reference["dispatch"] = json!("method");
        if let Some(selected) = selected {
            reference["selected"] = json!({"kind": "definition", "id": selected});
        }
    }
    standard_method(&mut fx, "def:branch", "Try.branch");
    standard_method(&mut fx, "def:result_branch", "Result.branch");
    standard_method(&mut fx, "def:clone", "Clone.clone");
    standard_method(&mut fx, "def:vec_clone", "Vec.clone");
    fx.definition(
        ("def:data_clone", "method"),
        ("example::Data::clone", "workspace"),
        &[],
    );

    let mut document = fx.document("fn selected(a: A, b: B, c: C, d: D)");
    document["producer"]["namespace"] = json!("rust");
    document
}

#[test]
fn a_library_call_is_classified_by_the_implementation_it_selects() {
    let facts = &facts_of(selected_calls())[0];
    let classes: Vec<_> = facts
        .calls
        .iter()
        .map(|call| (call.line, call.library))
        .collect();
    // `Result.branch` is pure, `Vec.clone` runs its elements' `clone`, and a workspace
    // implementation is followed through its edge, so the call is no library call.
    let expected = [
        (2, Some(LibraryClass::Pure)),
        (3, None),
        (4, None),
        (5, None),
    ];
    assert_eq!(classes, expected);

    let callees: Vec<_> = facts
        .calls
        .iter()
        .map(|call| &call.library_callee)
        .collect();
    let declared = |key: &str| Some(format!("std::{key}"));
    assert_eq!(
        callees,
        [
            &declared("Try.branch"),
            &declared("Clone.clone"),
            &None,
            &declared("Clone.clone")
        ]
    );
    let edges: Vec<_> = facts
        .edges
        .iter()
        .map(|edge| edge.callee.as_str())
        .collect();
    assert_eq!(edges, ["example::Data::clone"]);
}

/// A dynamic call that names the implementation it runs, as a C++ virtual call Clang devirtualizes
/// does, is classified by that implementation, and still reads as dynamic.
#[test]
fn a_dynamic_call_that_names_its_implementation_is_classified_by_it_and_stays_dynamic() {
    let mut document = library_calls();
    let unit = &mut document["unit"];
    let reference = unit["functions"][0]["refs"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|reference| reference["node"] == "c0")
        .unwrap();
    reference["dispatch"] = json!("dynamic");
    reference["selected"] = json!({"kind": "definition", "id": "def:upper"});
    let facts = &facts_of(document)[0];

    assert_eq!(facts.calls[0].library, Some(LibraryClass::Pure));
    assert!(facts.calls[0].dynamic);
    assert_eq!(
        facts.calls[0].library_callee.as_deref(),
        Some("go::os.WriteFile")
    );
}

const DELEGATE: &str = "fn delegate(&mut self, other: &mut Data) {
    self.helper();
    other.count = 1;
}
";

fn delegate() -> Value {
    let mut fx = Fixture::new(DELEGATE);
    fx.node(("b", "block"), ("{\n    self", ""), &["s1", "s2"])["span"]["end"] =
        json!(DELEGATE.trim_end().len());
    fx.node(
        ("s1", "expression_statement"),
        ("self.helper();", ""),
        &["c1"],
    );
    fx.node(("c1", "call"), ("self.helper()", ""), &["sr"]);
    fx.node(("sr", "identifier"), ("self", "{\n    "), &[]);
    fx.node(
        ("s2", "expression_statement"),
        ("other.count = 1;", ""),
        &["as"],
    );
    fx.node(
        ("as", "assignment"),
        ("other.count = 1", ""),
        &["fa", "one"],
    );
    fx.node(("fa", "field_access"), ("other.count", ""), &["ot"]);
    fx.node(("ot", "identifier"), ("other", "helper"), &[]);
    fx.node(("one", "literal"), ("1", "= "), &[]);
    fx.symbol("self", "self", "receiver");
    fx.symbol("other", "other", "parameter");
    fx.receiver = Some(json!({"symbol": "self", "type": "type:Data"}));
    fx.parameters = vec![json!({"position": 0, "symbol": "other", "type": "type:Data"})];
    fx.types.push(
        json!({"id": "type:Data", "kind": "record", "spelling": "Data", "definition": "def:Data"}),
    );
    fx.definition(("def:Data", "type"), ("example::Data", "unit"), &[]);
    fx.definition(
        ("def:helper", "method"),
        ("example::Data::helper", "unit"),
        &[],
    );
    fx.reference(
        "c1",
        ("definition", "def:helper"),
        json!({"dispatch": "method"}),
    );
    fx.places.push(json!({"id": "ps", "node": "sr", "root": {"symbol": "self"}, "path": [{"deref": true}],
                          "access": "read", "mode": "exclusive", "type": "type:Data", "escapes": true}));
    fx.places.push(json!({"id": "po", "node": "fa", "root": {"symbol": "other"},
                          "path": [{"deref": true}, {"field": "count"}], "access": "write", "mode": "value",
                          "type": "type:u32", "escapes": true}));
    fx.document("fn delegate(&mut self, other: &mut Data)")
}

#[test]
fn workspace_reborrows_are_delegated_and_field_writes_escape() {
    let facts = &facts_of(delegate())[0];
    let event = |root: &str, field: &str, line, escapes, delegated| MutationEvent {
        origin: MutationOrigin::Source,
        root: root.into(),
        field_path: field.into(),
        line,
        escapes,
        delegated,
    };
    assert_eq!(
        facts.mutations,
        [
            event("self", "", 2, false, true),
            event("other", "count", 3, true, false)
        ]
    );
    assert_eq!((facts.params, facts.has_self), (1, true));
    let edge = Edge {
        callee: "example::Data::helper".into(),
        line: 2,
        dynamic: false,
        required: false,
        args: vec![],
    };
    assert_eq!(facts.edges, [edge]);
}

const NOISY: &str = "fn noisy() {
    log!(\"a\");
    trace!();
    let x = 1;
}
";

fn noisy() -> Value {
    let mut fx = Fixture::new(NOISY);
    let call_site = fx.span("log!(\"a\")", "");
    fx.node(("b", "block"), ("{\n    log", ""), &["s1", "gs", "s2"])["span"]["end"] =
        json!(NOISY.trim_end().len());
    fx.node(
        ("s1", "expression_statement"),
        ("log!(\"a\");", ""),
        &["mx"],
    );
    for (id, kind, children) in [
        ("mx", "block", vec!["ms1", "ms2"]),
        ("ms1", "expression_statement", vec!["mif"]),
        ("ms2", "expression_statement", vec![]),
        ("mif", "if", vec!["mc", "mt"]),
        ("mc", "literal", vec![]),
        ("mt", "block", vec![]),
    ] {
        fx.node((id, kind), ("log!(\"a\")", ""), &children)["provenance"] =
            json!({"origin": "macro_expansion", "call_site": call_site, "macro": "log"});
    }
    fx.node(("gs", "expression_statement"), ("trace!();", ""), &[])["provenance"] = json!({"origin": "macro_expansion", "call_site": fx_span(NOISY, "trace!()", ""), "macro": "trace"});
    fx.node(
        ("s2", "local_declaration"),
        ("let x = 1;", ""),
        &["xp", "xv"],
    );
    fx.node(("xp", "pattern_binding"), ("x", "let "), &[]);
    fx.node(("xv", "literal"), ("1", "= "), &[]);
    fx.document("fn noisy()")
}

#[test]
fn desugared_nodes_are_not_statements() {
    let mut document = example();
    let nodes = document["unit"]["functions"][2]["nodes"]
        .as_array_mut()
        .unwrap();
    let block = nodes.iter_mut().find(|n| n["id"] == "count.block").unwrap();
    block["children"]
        .as_array_mut()
        .unwrap()
        .insert(0, json!("count.lowered"));
    nodes.push(json!({"id": "count.lowered", "kind": "expression_statement", "original_kind": "stmt_semi",
                      "children": [], "synthetic": true, "provenance": {"origin": "desugaring", "construct": "for"}}));
    assert_eq!(facts_of(document)[2].statements, 5);
}

#[test]
fn writes_to_library_macro_bindings_are_not_mutations_unless_they_escape() {
    let mut document = example();
    let function = &mut document["unit"]["functions"][2];
    let pattern = function["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|n| n["id"] == "count.total_pat")
        .unwrap();
    pattern["provenance"] = json!({"origin": "macro_expansion", "call_site": pattern["span"],
                                   "macro": "tally", "macro_definition": "def:tally"});
    let definitions = document["unit"]["definitions"].as_array_mut().unwrap();
    definitions.push(
        json!({"id": "def:tally", "kind": "other", "name": "tally::tally",
                            "stable_identity": "tally::tally", "scope": "library"}),
    );
    let roots = |document: &Value| {
        facts_of(document.clone())[2]
            .mutations
            .iter()
            .map(|m| m.root.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(roots(&document), ["iter"]);

    let mut workspace_macro = document.clone();
    let definitions = workspace_macro["unit"]["definitions"]
        .as_array_mut()
        .unwrap();
    definitions.last_mut().unwrap()["scope"] = json!("workspace");
    let message = "a workspace macro's bindings are the developer's";
    assert_eq!(roots(&workspace_macro), ["total", "iter"], "{message}");

    let places = document["unit"]["functions"][2]["places"]
        .as_array_mut()
        .unwrap();
    places
        .iter_mut()
        .find(|p| p["id"] == "count.place.total_write")
        .unwrap()["escapes"] = json!(true);
    assert_eq!(roots(&document), ["total", "iter"]);
}

#[test]
fn generated_code_counts_once_at_its_outermost_node() {
    let facts = &facts_of(noisy())[0];
    assert_eq!((facts.statements, facts.top_statements), (3, 3));
    assert!(
        kinds(facts).is_empty(),
        "macro-expanded control flow is not the developer's"
    );
}

// Malformed documents the derivation relies on being well formed.

fn with_node(change: impl FnOnce(&mut Value)) -> String {
    let mut document = example();
    let nodes = document["unit"]["functions"][2]["nodes"]
        .as_array_mut()
        .unwrap();
    change(nodes.iter_mut().find(|n| n["id"] == "count.if").unwrap());
    error_of(vec![document])
}

#[test]
fn malformed_constructs_are_rejected() {
    let message = with_node(|node| node["children"] = json!(["count.cond"]));
    assert_eq!(
        message,
        "Node count.if: an if needs a condition and a then-block"
    );

    let mut document = example();
    let nodes = document["unit"]["functions"][2]["nodes"]
        .as_array_mut()
        .unwrap();
    let cond = nodes.iter_mut().find(|n| n["id"] == "count.cond").unwrap();
    cond["children"] = json!(["count.gt"]);
    assert_eq!(
        error_of(vec![document]),
        "Node count.cond: a binary operator needs two operands"
    );

    let mut rooted = example();
    rooted["unit"]["functions"][2]["root"] = json!("count.let");
    assert_eq!(
        error_of(vec![rooted]),
        "Function fn:count: root has a parent"
    );
}

#[test]
fn malformed_unit_tables_are_rejected() {
    let mut duplicate = example();
    let file = duplicate["unit"]["files"][0].clone();
    duplicate["unit"]["files"]
        .as_array_mut()
        .unwrap()
        .push(file);
    assert_eq!(error_of(vec![duplicate]), "Duplicate file ID file:lib");

    let mut definitions = example();
    let definition = definitions["unit"]["definitions"][0].clone();
    definitions["unit"]["definitions"]
        .as_array_mut()
        .unwrap()
        .push(definition);
    assert_eq!(
        error_of(vec![definitions]),
        "Duplicate definition ID def:LIMIT"
    );

    let mut cross_file = example();
    let mut other = cross_file["unit"]["files"][0].clone();
    other["id"] = json!("file:other");
    cross_file["unit"]["files"]
        .as_array_mut()
        .unwrap()
        .push(other);
    cross_file["unit"]["functions"][0]["span"]["file"] = json!("file:other");
    assert_eq!(
        error_of(vec![cross_file]),
        "Spans in file:lib and file:other do not form one range"
    );

    let mut function_document = example();
    function_document["document"] = json!("function");
    assert_eq!(
        error_of(vec![function_document]),
        "A run must merge into one bundled unit document"
    );

    let mut bodiless = example();
    bodiless["unit"]
        .as_object_mut()
        .unwrap()
        .remove("functions");
    assert_eq!(
        error_of(vec![bodiless]),
        "The bundled unit document has no function bodies"
    );
}

#[test]
fn or_chains_and_nested_items_follow_the_profile() {
    let mut document = example();
    let nodes = document["unit"]["functions"][2]["nodes"]
        .as_array_mut()
        .unwrap();
    nodes.iter_mut().find(|n| n["id"] == "count.cond").unwrap()["operator"] = json!("or");
    let let_node = nodes.iter_mut().find(|n| n["id"] == "count.let").unwrap();
    let_node["kind"] = json!("item_declaration");
    assert_eq!(
        kinds(&facts_of(document)[2]),
        [Kind::Loop, Kind::Branch, Kind::Or]
    );
}

#[test]
fn undefined_overflow_holds_a_bound_as_checked_overflow_does() {
    use crate::runtime_bounds::Arithmetic;
    // An execution that overflows has no defined behavior to bound, as a checked one stops there.
    assert_eq!(arithmetic("undefined"), Arithmetic::Checked);
    assert_eq!(arithmetic("checked"), Arithmetic::Checked);
    assert_eq!(arithmetic("wrapping"), Arithmetic::Wrapping);
    assert_eq!(arithmetic("anything else"), Arithmetic::Unknown);
}

/// The example with its `top` call typed as a value whose type has a workspace destructor.
fn with_a_destroyed_value(implicit_calls: &str) -> Value {
    let mut document = example();
    document["coverage"]["capabilities"]["implicit-calls"]["status"] = json!(implicit_calls);
    let unit = &mut document["unit"];
    unit["definitions"].as_array_mut().unwrap().push(json!({
        "id": "def:guard", "kind": "type", "name": "Guard", "stable_identity": "guard",
        "scope": "unit", "destructor": true,
    }));
    unit["types"].as_array_mut().unwrap().push(json!({
        "id": "type:guard", "kind": "record", "spelling": "Guard", "definition": "def:guard",
    }));
    let top = unit["functions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|function| function["name"] == "top")
        .unwrap();
    let call = top["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|node| node["kind"] == "call")
        .unwrap();
    call["type"] = json!("type:guard");
    document
}

fn lowered_text(document: Value) -> String {
    serde_json::to_string(
        &run_bounds(vec![document])
            .unwrap()
            .into_iter()
            .map(|(_, input)| serde_json::to_value(input).unwrap())
            .collect::<Vec<_>>(),
    )
    .unwrap()
}

#[test]
fn a_destructor_only_stops_a_function_when_it_runs_unseen() {
    let unseen = lowered_text(with_a_destroyed_value("unsupported"));
    assert!(unseen.contains("drop glue"), "{unseen}");
    let called = lowered_text(with_a_destroyed_value("supported"));
    assert!(!called.contains("drop glue"), "{called}");
}

/// A statement a frontend adds to the end of a function's body.
fn with_an_added_statement(mut document: Value) -> Value {
    let function = document["unit"]["functions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|function| function["name"] == "count")
        .unwrap();
    let span = function["span"].clone();
    let root = function["root"].as_str().unwrap().to_owned();
    let nodes = function["nodes"].as_array_mut().unwrap();
    nodes.push(json!({
        "id": "added.call", "kind": "literal", "original_kind": "Added", "type": "type:u32",
        "span": span, "synthetic": true, "children": [],
        "provenance": {"origin": "analysis"},
    }));
    nodes.push(json!({
        "id": "added.statement", "kind": "expression_statement", "original_kind": "Added",
        "span": span, "synthetic": true, "children": ["added.call"],
        "provenance": {"origin": "desugaring", "construct": "scope"},
    }));
    let root = nodes
        .iter_mut()
        .find(|node| node["id"] == root.as_str())
        .unwrap();
    let children = root["children"].as_array_mut().unwrap();
    // A statement goes before what a block yields.
    children.insert(children.len() - 1, json!("added.statement"));
    document
}

#[test]
fn what_a_frontend_adds_to_a_body_is_not_a_statement_anyone_wrote() {
    let count = |document: Value| {
        run_facts(vec![document])
            .unwrap()
            .into_iter()
            .find(|facts| facts.name == "count")
            .map(|facts| (facts.statements, facts.top_statements))
            .unwrap()
    };
    assert_eq!(count(with_an_added_statement(example())), count(example()));
}

/// A destructor a frontend adds to the end of `count`'s body, as a scope's lowering.
fn with_a_scope_end(mut document: Value) -> Value {
    let function = document["unit"]["functions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|function| function["name"] == "count")
        .unwrap();
    let span = function["span"].clone();
    let root = function["root"].as_str().unwrap().to_owned();
    let lowering = json!({"origin": "desugaring", "construct": "scope"});
    let nodes = function["nodes"].as_array_mut().unwrap();
    nodes.push(json!({
        "id": "scope.callee", "kind": "identifier", "original_kind": "Added", "type": "type:unit",
        "span": span, "synthetic": true, "children": [], "provenance": lowering,
    }));
    nodes.push(json!({
        "id": "scope.call", "kind": "call", "original_kind": "Added", "type": "type:unit",
        "span": span, "synthetic": true, "children": ["scope.callee"], "provenance": lowering,
    }));
    nodes.push(json!({
        "id": "scope.statement", "kind": "expression_statement", "original_kind": "Added",
        "span": span, "synthetic": true, "children": ["scope.call"], "provenance": lowering,
    }));
    let root = nodes
        .iter_mut()
        .find(|node| node["id"] == root.as_str())
        .unwrap();
    let children = root["children"].as_array_mut().unwrap();
    children.insert(children.len() - 1, json!("scope.statement"));
    function["refs"].as_array_mut().unwrap().push(json!({
        "node": "scope.call", "status": "unresolved", "dispatch": "function_value",
        "reason": "stands in for a destructor",
    }));
    document
}

#[test]
fn what_a_scope_end_runs_is_not_code_anyone_wrote() {
    let of_count = |document: Value| {
        let records = run_records(
            vec![document],
            Demand {
                graphs: true,
                ..Demand::default()
            },
        )
        .unwrap();
        let record = records.into_iter().find(|r| r.name == "count").unwrap();
        let graph = format!("{:?}", record.graph);
        let facts = super::authored(record).unwrap();
        (facts.calls, facts.effects, facts.statements, graph)
    };
    assert_eq!(of_count(with_a_scope_end(example())), of_count(example()));
}

/// `top`, returning its value, with a call after the value when `after` says so.
fn returning(after: bool) -> Value {
    let mut document = example();
    let function = document["unit"]["functions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|function| function["name"] == "top")
        .unwrap();
    let span = function["span"].clone();
    let root = function["root"].as_str().unwrap().to_owned();
    let value = function["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == root.as_str())
        .unwrap()["children"][0]
        .clone();
    let lowering = json!({"origin": "desugaring", "construct": "scope"});
    let mut children = vec![value];
    if after {
        children.push(json!("top.after"));
        function["refs"].as_array_mut().unwrap().push(json!({
            "node": "top.after", "status": "unresolved", "dispatch": "function_value",
            "reason": "stands in for a destructor",
        }));
    }
    let nodes = function["nodes"].as_array_mut().unwrap();
    if after {
        nodes.push(json!({
            "id": "top.after.callee", "kind": "identifier", "original_kind": "Added", "type": "type:unit",
            "span": span, "synthetic": true, "children": [], "provenance": lowering,
        }));
        nodes.push(json!({
            "id": "top.after", "kind": "call", "original_kind": "Added", "type": "type:unit",
            "span": span, "synthetic": true, "children": ["top.after.callee"], "provenance": lowering,
        }));
    }
    nodes.push(json!({
        "id": "top.return", "kind": "return", "original_kind": "Return", "type": "type:unit",
        "span": span, "children": children, "provenance": {"origin": "source"},
    }));
    let root = nodes
        .iter_mut()
        .find(|node| node["id"] == root.as_str())
        .unwrap();
    root["children"] = json!(["top.return"]);
    document
}

#[test]
fn a_return_runs_what_follows_its_value() {
    let calls = |document: Value| lowered_text(document).matches("\"Call\"").count();
    assert_eq!(calls(returning(true)), calls(returning(false)) + 1);
}

/// The example as a language whose integers have no width would write it.
fn example_with_unbounded_integers() -> Value {
    let mut document = example();
    document["unit"]["semantics"]["integer_overflow"] = json!("unbounded");
    let types = document["unit"]["types"].as_array_mut().unwrap();
    let integer = types.iter_mut().find(|ty| ty["kind"] == "integer").unwrap();
    integer.as_object_mut().unwrap().remove("bits");
    integer["signed"] = json!(true);
    document
}

#[test]
fn unbounded_overflow_is_its_own_arithmetic() {
    use crate::runtime_bounds::Arithmetic;
    assert_eq!(arithmetic("unbounded"), Arithmetic::Unbounded);
}

#[test]
fn a_function_of_unbounded_integers_lowers_at_the_widest_width() {
    let program = count_program(example_with_unbounded_integers());
    assert!(!program.contains("Unavailable"), "{program}");
    assert!(program.contains(r#""arithmetic":"Unbounded""#), "{program}");
    assert!(program.contains(r#""bits":64,"signed":true"#), "{program}");
}

/// `def reset(): nonlocal total; total = 0`, which a call in the loop's body can run.
fn with_a_nested_writer() -> Value {
    let mut document = example();
    let function = count_function(&mut document);
    let mut declaration = count_part(function, "count.reset", "item_declaration", json!([]));
    declaration["captures"] =
        json!([{"symbol": "count.total", "mode": "exclusive", "type": "type:u32"}]);
    function["nodes"].as_array_mut().unwrap().push(declaration);
    let root = function["root"].as_str().unwrap().to_string();
    let block = count_node(function, &root);
    block["children"]
        .as_array_mut()
        .unwrap()
        .insert(0, json!("count.reset"));
    document
}

#[test]
fn a_nested_function_that_can_write_a_counter_leaves_its_loop_unbounded() {
    let program = count_program(with_a_nested_writer());
    assert!(program.contains("Mutable closure capture"), "{program}");
}

#[test]
fn a_nested_function_that_only_reads_a_counter_changes_nothing() {
    let mut document = example();
    let function = count_function(&mut document);
    let mut declaration = count_part(function, "count.read", "item_declaration", json!([]));
    declaration["captures"] =
        json!([{"symbol": "count.total", "mode": "shared", "type": "type:u32"}]);
    function["nodes"].as_array_mut().unwrap().push(declaration);
    let root = function["root"].as_str().unwrap().to_string();
    let block = count_node(function, &root);
    block["children"]
        .as_array_mut()
        .unwrap()
        .insert(0, json!("count.read"));
    let program = count_program(document);
    assert!(!program.contains("Mutable closure capture"), "{program}");
}

#[test]
fn a_function_of_unbounded_integers_gets_its_facts() {
    assert_eq!(facts_of(example_with_unbounded_integers()).len(), 3);
}

/// The same document, as a frontend of `language` would name its language.
fn in_language(mut document: Value, language: &str) -> Value {
    document["unit"]["language"] = json!({"name": language, "version": "1"});
    document
}

/// The same document, as rstyle-cxx would name its language.
fn in_cxx(document: Value) -> Value {
    in_language(document, "cxx")
}

#[test]
fn a_cxx_unit_says_its_own_words_for_what_stops_a_bound() {
    let cxx = Wording::of("cxx");
    let destroyed = lowered_text(in_cxx(with_a_destroyed_value("unsupported")));
    assert!(
        destroyed.contains(cxx.text(Message::UncountedDestructor)),
        "{destroyed}"
    );
    assert!(!destroyed.contains("drop glue"), "{destroyed}");
    let captured = count_program(in_cxx(with_a_nested_writer()));
    assert!(
        captured.contains(cxx.text(Message::WrittenCapture)),
        "{captured}"
    );
    assert!(
        captured.contains(cxx.text(Message::BoundEvidence)),
        "{captured}"
    );
}

#[test]
fn a_cxx_unit_names_a_writable_static_without_rusts_syntax() {
    let facts = &facts_of(in_cxx(effects()))[0];
    let globals: Vec<&str> = facts
        .effects
        .iter()
        .filter(|effect| effect.kind == EffectKind::Global)
        .map(|effect| effect.detail.as_str())
        .collect();
    assert_eq!(globals, ["non-const static ffi::COUNTER"]);
}

/// Every analysis of a document, as JSON and as text.
fn whole_report(document: Value) -> String {
    let filter = crate::filter::Filter::Everything;
    let records = super::read_records(
        [crate::cpg::layout::Parsed::from_json(&document)],
        filter.demand(),
    )
    .unwrap();
    let (config, options) = (Default::default(), Default::default());
    let analyses = crate::unified::analyze(records, &filter, &config, &options).unwrap();
    format!(
        "{}\n{}",
        serde_json::to_string(&analyses).unwrap(),
        analyses.text()
    )
}

/// What a report of `document` says in `language`, and in Rust, which reads every message
/// differently from both C++ and the neutral text.
fn worded_reports(language: &str) -> Vec<(String, String)> {
    let documents = [
        example(),
        with_a_destroyed_value("unsupported"),
        with_a_nested_writer(),
    ];
    let reports = documents.into_iter().map(|document| {
        let rust = whole_report(document.clone());
        (rust, whole_report(in_language(document, language)))
    });
    reports.collect()
}

#[test]
fn a_cxx_report_says_what_the_rust_one_does_in_cxx_terms() {
    let (rust, cxx) = (Wording::of("rust"), Wording::of("cxx"));
    for (in_rust, in_cxx) in worded_reports("cxx") {
        assert_ne!(in_rust, in_cxx, "nothing in the report is worded");
        assert_eq!(in_cxx, cxx.translated(rust, &in_rust));
        for (rusts, _) in cxx.pairs(rust) {
            assert!(!in_cxx.contains(&rusts), "{rusts}");
        }
    }
}

#[test]
fn go_and_python_reports_say_what_the_rust_one_does_in_their_terms() {
    let rust = Wording::of("rust");
    for language in ["go", "py"] {
        let wording = Wording::of(language);
        for (in_rust, theirs) in worded_reports(language) {
            assert_ne!(
                in_rust, theirs,
                "nothing in the {language} report is worded"
            );
            assert_eq!(theirs, wording.translated(rust, &in_rust), "{language}");
            for (rusts, _) in wording.pairs(rust) {
                assert!(!theirs.contains(&rusts), "{language}: {rusts}");
            }
        }
    }
}

#[test]
fn python_names_a_del_a_nonlocal_capture_and_a_module_variable() {
    let py = Wording::of("py");
    let destroyed = lowered_text(in_language(with_a_destroyed_value("unsupported"), "py"));
    let del = "Destroying a value runs a workspace `__del__` that isn't counted";
    assert!(destroyed.contains(del), "{destroyed}");
    assert_eq!(py.text(Message::UncountedDestructor), del);
    let captured = count_program(in_language(with_a_nested_writer(), "py"));
    let nonlocal = "A `nonlocal` capture can expose a numeric norm or extent";
    assert!(captured.contains(nonlocal), "{captured}");
    let evidence =
        "Python AST typed by mypy; primitive unsigned semantics; no iterator size contract";
    assert!(captured.contains(evidence), "{captured}");

    for (language, label) in [
        ("py", "module variable ffi::COUNTER"),
        ("go", "package variable ffi::COUNTER"),
    ] {
        let facts = &facts_of(in_language(effects(), language))[0];
        let global = facts
            .effects
            .iter()
            .find(|effect| effect.kind == EffectKind::Global);
        assert_eq!(global.map(|effect| effect.detail.as_str()), Some(label));
    }
}

#[test]
fn a_language_without_a_wording_file_reads_core_s_neutral_text() {
    let (rust, neutral) = (Wording::of("rust"), Wording::neutral());
    for (in_rust, elsewhere) in worded_reports("nowhere") {
        assert_ne!(in_rust, elsewhere, "nothing in the report is worded");
        assert_eq!(elsewhere, neutral.translated(rust, &in_rust));
        for (rusts, _) in neutral.pairs(rust) {
            assert!(!elsewhere.contains(&rusts), "{rusts}");
        }
    }
}

// The comment line above a function, as its language writes comments.

const DECORATED: &str =
    "# rstyle-allow(fn_params): mirrors the C API\n@functools.cache\ndef f(a, b):\n    return a\n";

fn decorated(namespace: &str) -> Value {
    let mut fx = Fixture::new(DECORATED);
    fx.node(("a", "identifier"), ("a", "return "), &[]);
    let mut document = fx.document("def f(a, b)");
    document["producer"]["namespace"] = json!(namespace);
    document
}

#[test]
fn a_python_suppression_is_read_above_the_decorators() {
    assert_eq!(
        facts_of(decorated("py"))[0].preceding_line,
        "// rstyle-allow(fn_params): mirrors the C API"
    );
    assert_eq!(
        facts_of(decorated("rust"))[0].preceding_line,
        "@functools.cache"
    );
}
