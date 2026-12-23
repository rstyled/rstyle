use super::super::tests::{STEPS, contract, edge, flows, laid_out, placed, sequence, surveyed};
use super::super::{Reach, Setting, Status, outcomes};
use super::{Facts, Part, line};
use crate::cpg::bounds::scalars::expressions::tests::expression;
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::comments::CommentSyntax;
use crate::cpg::model::Document;
use crate::cpg::tree::Body;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const PATH: [&str; 4] = ["x", "y", "sum", "top.block"];

fn node(doc: &mut Value, at: usize) -> &mut Value {
    &mut doc["unit"]["functions"][1]["nodes"][at]
}

fn add(doc: &mut Value, id: &str, kind: &str, children: &[&str]) {
    let node = json!({"id":id,"kind":kind,"children":children,"type":"type:u32",
        "original_kind":kind,"provenance":{"origin":"source"}});
    let nodes = &mut doc["unit"]["functions"][1]["nodes"];
    nodes.as_array_mut().unwrap().push(node);
}

/// How far `7 / 0` is certain to run when the body is written as `body`.
fn division(body: &str, (whole, left, right): (&str, &str, &str)) -> Reach {
    let doc = flows(expression("div", 7, 0), &PATH);
    let parts = [
        ("top.block", body),
        ("sum", whole),
        ("x", left),
        ("y", right),
    ];
    reach(&placed(doc, body, &parts), "sum")
}

/// Every damaged body here still says it raises when it's evaluated.
fn reach(doc: &Value, id: &str) -> Reach {
    let found = surveyed(doc, &contract(), ("checked", true));
    assert_eq!(found["sum"].status, Status::Raises);
    found[id].reach
}

#[test]
fn separators_comments_and_plain_text_leave_a_line_whole() {
    let plain = ("7 / 0", "7", "0");
    for body in [
        "{ 7 / 0 }",
        "{\n    // then f()\n    7 / 0\n}",
        "{ ; 7 / 0 /* f() */ }",
        "{7 / 0}",
    ] {
        assert_eq!(division(body, plain), Reach::Always, "{body}");
    }
    let split = ("7 /* over */ / // by\n 0", "7", "0");
    let body = format!("{{ {} }}", split.0);
    assert_eq!(division(&body, split), Reach::Always);
}

#[test]
fn text_the_tree_does_not_account_for_ends_the_line() {
    let plain = ("7 / 0", "7", "0");
    for body in [
        "{ f(); 7 / 0 }",
        "{ return; 7 / 0 }",
        "{ if c { 7 / 0 } }",
        "{ loop { break } 7 / 0 }",
        "{ x += 1; 7 / 0 }",
        "{ \"text\"; 7 / 0 }",
        "{ 'c'; 7 / 0 }",
        "{ #[early] 7 / 0 }",
        "{ 7 / 0? }",
        "{ !7 / 0 }",
        "{ (7 / 0) }",
        "{ /* */ note */ 7 / 0 }",
        "early { 7 / 0 }",
    ] {
        assert_eq!(division(body, plain), Reach::Unknown, "{body}");
    }
    for (whole, left, right) in [
        ("f(7) / 0", "7", "0"),
        ("7 + f() / 0", "7", "0"),
        ("7 / g / 0", "7", "0"),
        ("7 && 0", "7", "0"),
        ("7 /= 0", "7", "0"),
        ("7 / 0 + 1", "7", "0"),
        ("7 // 0", "7", "0"),
        ("f(7) / 0", "f(7)", "0"),
        ("7 / a[0]", "7", "a[0]"),
        ("(7) / 0", "7", "0"),
        ("0 / 7", "7", "0"),
    ] {
        let body = format!("{{ {whole} }}");
        let found = division(&body, (whole, left, right));
        assert_eq!(found, Reach::Unknown, "{body}");
    }
}

#[test]
fn a_body_that_is_not_all_of_the_function_ends_the_line() {
    let doc = flows(expression("div", 7, 0), &PATH);
    let parts = [("sum", "7 / 0"), ("x", "7"), ("y", "0")];
    for (text, body) in [
        ("{ f(); { 7 / 0 } }", "{ 7 / 0 }"),
        ("f() { 7 / 0 }", "{ 7 / 0 }"),
        ("{ 7 / 0 } f()", "{ 7 / 0 }"),
    ] {
        let mut parts = parts.to_vec();
        parts.push(("top.block", body));
        assert_eq!(
            reach(&placed(doc.clone(), text, &parts), "sum"),
            Reach::Unknown,
            "{text}"
        );
    }
}

#[test]
fn only_the_parentheses_a_node_records_are_its_own() {
    let mut doc = flows(expression("div", 7, 0), &PATH);
    let (text, whole) = ("{ (( 7 / (0) )) }", "7 / (0)");
    let parts = [("top.block", text), ("sum", whole), ("x", "7"), ("y", "0")];
    for (sum, y, expected) in [
        (2, 1, Reach::Always),
        (1, 1, Reach::Unknown),
        (3, 1, Reach::Unknown),
        (2, 0, Reach::Unknown),
    ] {
        node(&mut doc, 1)["parentheses"] = json!(sum);
        node(&mut doc, 3)["parentheses"] = json!(y);
        let found = reach(&placed(doc.clone(), text, &parts), "sum");
        assert_eq!(found, expected, "{sum} {y}");
    }
}

/// `local x = 7 / 0; p + q`, or as `text` writes it.
fn bound(text: &str) -> Reach {
    let mut doc = sequence((7, 0));
    node(&mut doc, 7)["kind"] = json!("local_declaration");
    node(&mut doc, 7)["children"] = json!(["name", "sum"]);
    node(&mut doc, 7)["type"] = json!("type:u32");
    add(&mut doc, "name", "pattern_binding", &[]);
    node(&mut doc, 8)["binding_mode"] = json!("value");
    let steps = [
        "x",
        "y",
        "sum",
        "step",
        "name",
        "p",
        "q",
        "next",
        "top.block",
    ];
    let body = format!("{{ {text} 1 + 2 }}");
    let parts = [
        ("top.block", body.as_str()),
        ("step", text),
        ("name", "name"),
        ("sum", "7 / 0"),
        ("x", "7"),
        ("y", "0"),
        ("next", "1 + 2"),
        ("p", "1"),
        ("q", "2"),
    ];
    reach(&placed(flows(doc, &steps), &body, &parts), "sum")
}

#[test]
fn a_declaration_evaluates_one_initializer_and_nothing_else() {
    for text in [
        "local name = 7 / 0;",
        "local name: number = 7 / 0;",
        "name := 7 / 0;",
    ] {
        assert_eq!(bound(text), Reach::Always, "{text}");
    }
    for text in [
        "local name = f() + 7 / 0;",
        "local name = other = 7 / 0;",
        "local name: number = f(); other = 7 / 0;",
        "local name = 7 / 0 else { leave };",
        "local name == 7 / 0;",
        "local [f()] name = 7 / 0;",
        "local name 7 / 0;",
    ] {
        assert_eq!(bound(text), Reach::Unknown, "{text}");
    }
}

#[test]
fn a_construct_that_can_branch_or_leave_ends_the_line_whatever_the_flow_says() {
    // Each flow is a straight line, as if every edge around the division had been lost.
    let mut arm = expression("div", 7, 0);
    node(&mut arm, 0)["children"] = json!(["choice"]);
    add(&mut arm, "choice", "if", &["test", "inner"]);
    add(&mut arm, "test", "identifier", &[]);
    add(&mut arm, "inner", "block", &["sum"]);
    let steps = ["test", "x", "y", "sum", "inner", "choice", "top.block"];
    assert_eq!(
        reach(&laid_out(flows(arm.clone(), &steps)), "sum"),
        Reach::Unknown
    );
    let steps = ["x", "y", "sum", "inner", "choice", "top.block"];
    assert_eq!(reach(&laid_out(flows(arm, &steps)), "sum"), Reach::Unknown);

    for operator in ["and", "or"] {
        let mut lazy = expression("div", 7, 0);
        node(&mut lazy, 0)["children"] = json!(["both"]);
        add(&mut lazy, "both", "operator", &["test", "sum"]);
        node(&mut lazy, 4)["operator"] = json!(operator);
        add(&mut lazy, "test", "identifier", &[]);
        let steps = ["test", "x", "y", "sum", "both", "top.block"];
        let written = laid_out(flows(lazy, &steps));
        assert_eq!(reach(&written, "sum"), Reach::Unknown);
        // Nor does calling it another operator help: the text still has its token.
        let mut renamed = written;
        node(&mut renamed, 4)["operator"] = json!("bit_and");
        assert_eq!(reach(&renamed, "sum"), Reach::Unknown);
    }

    for kind in ["call", "loop", "match", "closure", "tuple", "unsupported"] {
        let mut held = expression("div", 7, 0);
        node(&mut held, 0)["children"] = json!(["outer"]);
        add(&mut held, "outer", kind, &["sum"]);
        let steps = ["x", "y", "sum", "outer", "top.block"];
        let found = reach(&laid_out(flows(held, &steps)), "sum");
        assert_eq!(found, Reach::Unknown, "{kind}");
    }
}

/// A statement of the given kind before `7 / 0`, in the tree, the text and the flow.
fn preceded(kind: &str) -> Value {
    let mut doc = expression("div", 7, 0);
    node(&mut doc, 0)["children"] = json!(["first", "sum"]);
    add(&mut doc, "first", "expression_statement", &["act"]);
    add(&mut doc, "act", kind, &["seven"]);
    add(&mut doc, "seven", "literal", &[]);
    node(&mut doc, 6)["value"] = json!({"kind":"integer","value":"7"});
    laid_out(flows(
        doc,
        &["seven", "act", "first", "x", "y", "sum", "top.block"],
    ))
}

#[test]
fn an_earlier_call_or_return_the_flow_goes_around_ends_the_line() {
    assert_eq!(reach(&preceded("cast"), "sum"), Reach::Always);
    for kind in ["return", "call", "break", "yield"] {
        let written = preceded(kind);
        assert_eq!(reach(&written, "sum"), Reach::Unknown, "{kind}");
        for path in [&PATH[..], &["seven", "x", "y", "sum", "top.block"]] {
            let around = flows(written.clone(), path);
            assert_eq!(reach(&around, "sum"), Reach::Unknown, "{kind} {path:?}");
        }
    }
}

#[test]
fn a_statement_missing_from_the_tree_and_the_flow_is_still_in_the_text() {
    for kind in ["call", "cast"] {
        let mut doc = flows(preceded(kind), &PATH);
        node(&mut doc, 0)["children"] = json!(["sum"]);
        let nodes = &mut doc["unit"]["functions"][1]["nodes"];
        nodes.as_array_mut().unwrap().truncate(4);
        assert_eq!(reach(&doc, "sum"), Reach::Unknown, "{kind}");
    }
}

#[test]
fn a_node_that_hangs_from_nothing_ends_the_line() {
    let mut doc = laid_out(flows(expression("div", 7, 0), &PATH));
    assert_eq!(reach(&doc, "sum"), Reach::Always);
    add(&mut doc, "stray", "call", &[]);
    assert_eq!(reach(&doc, "sum"), Reach::Unknown);
}

#[test]
fn an_earlier_raise_the_flow_goes_around_leaves_the_rest_unknown() {
    let doc = laid_out(flows(sequence((7, 0)), &STEPS));
    assert_eq!(reach(&doc, "sum"), Reach::Always);
    assert_eq!(reach(&doc, "next"), Reach::Never);
    for path in [
        &["p", "q", "next", "top.block"][..],
        &["p", "q", "next", "step", "top.block"],
    ] {
        let around = flows(doc.clone(), path);
        assert_eq!(reach(&around, "sum"), Reach::Unknown);
        assert_eq!(reach(&around, "next"), Reach::Unknown);
    }
}

#[test]
fn a_flow_or_a_tree_in_another_order_than_the_text_ends_the_line() {
    let doc = laid_out(flows(sequence((7, 0)), &STEPS));
    let swapped = ["p", "q", "next", "x", "y", "sum", "step", "top.block"];
    assert_eq!(reach(&flows(doc.clone(), &swapped), "next"), Reach::Unknown);
    let mut both = flows(doc.clone(), &swapped);
    node(&mut both, 0)["children"] = json!(["next", "step"]);
    assert_eq!(reach(&both, "next"), Reach::Unknown);

    let operands = ["y", "x", "sum", "step", "p", "q", "next", "top.block"];
    let mut turned = flows(doc, &operands);
    assert_eq!(reach(&turned, "sum"), Reach::Unknown);
    node(&mut turned, 1)["children"] = json!(["y", "x"]);
    let found = surveyed(&turned, &contract(), ("checked", true));
    assert_eq!(found["sum"].reach, Reach::Unknown);
}

#[test]
fn a_second_way_in_ends_the_line() {
    let mut doc = laid_out(flows(expression("div", 7, 0), &PATH));
    let edges = &mut doc["unit"]["functions"][1]["cfg"]["edges"];
    let edges = edges.as_array_mut().unwrap();
    edges.push(edge(90, "elsewhere", "y", "normal"));
    assert_eq!(reach(&doc, "sum"), Reach::Unknown);
}

#[test]
fn code_the_source_does_not_spell_out_ends_the_line() {
    let doc = laid_out(flows(expression("div", 7, 0), &PATH));
    for (field, value) in [
        ("synthetic", json!(true)),
        ("label", json!("again")),
        ("modifiers", json!(["early"])),
        ("provenance", json!({"origin":"macro_expansion"})),
        ("span", json!(null)),
    ] {
        let mut edited = doc.clone();
        node(&mut edited, 2)[field] = value;
        let found = surveyed(&edited, &contract(), ("checked", true));
        let certain = found.get("sum").map(|fact| fact.reach);
        assert!(
            certain.is_none_or(|reach| reach == Reach::Unknown),
            "{field}"
        );
    }
}

#[test]
fn deep_nesting_ends_the_line_without_exhausting_the_stack() {
    let nested = |depth: usize| {
        let mut doc = expression("div", 7, 0);
        let names: Vec<_> = (0..depth).map(|at| format!("b{at}")).collect();
        node(&mut doc, 0)["children"] = json!([names.first().map_or("sum", String::as_str)]);
        for (at, name) in names.iter().enumerate() {
            let inner = names.get(at + 1).map_or("sum", String::as_str);
            add(&mut doc, name, "block", &[inner]);
        }
        let mut path = vec!["x", "y", "sum"];
        path.extend(names.iter().rev().map(String::as_str));
        path.push("top.block");
        reach(&laid_out(flows(doc, &path)), "sum")
    };
    assert_eq!(nested(20), Reach::Always);
    assert_eq!(nested(1000), Reach::Unknown);
}

fn captured() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../testdata/integer-outcomes.cpg.json"
    ))
    .unwrap()
}

/// The reach of each operation of a captured function, in source order.
fn certain(doc: &Value, name: &str) -> Vec<(String, Reach)> {
    let document: Document = serde_json::from_value(doc.clone()).unwrap();
    let mut certain = Vec::new();
    with_facts(&document, name, |facts| {
        let setting = Setting {
            overflow: "checked",
            whole: true,
            comments: CommentSyntax::of(&document.producer.namespace),
        };
        let found = outcomes(facts, setting).into_values();
        certain = found.map(|fact| (fact.operation, fact.reach)).collect();
    });
    certain.sort_by(|a, b| a.0.cmp(&b.0));
    certain
}

fn function<'d>(doc: &'d mut Value, name: &str) -> &'d mut Value {
    let functions = doc["unit"]["functions"].as_array_mut().unwrap();
    functions.iter_mut().find(|f| f["name"] == name).unwrap()
}

/// The function's flow with only the true side of its one test.
fn one_sided(function: &mut Value) {
    let edges = function["cfg"]["edges"].as_array_mut().unwrap();
    edges.retain(|edge| edge["kind"] != "false");
    let taken = edges.iter_mut().find(|edge| edge["kind"] == "true");
    taken.unwrap()["kind"] = json!("normal");
}

/// The function's flow with nothing but one operation, its operands and the body.
fn bypassed(function: &mut Value, operator: &str) {
    let nodes = function["nodes"].as_array().unwrap();
    let kept = nodes.iter().find(|node| node["operator"] == operator);
    let kept = kept.unwrap();
    let mut path = vec![function["cfg"]["entry"].clone()];
    path.extend(kept["children"].as_array().unwrap().iter().cloned());
    path.extend([kept["id"].clone(), function["root"].clone()]);
    path.push(function["cfg"]["exits"][0]["id"].clone());
    let steps = path.windows(2).enumerate();
    let edges = steps.map(|(at, ends)| {
        json!({"id":format!("e{at}"),"source":ends[0],"target":ends[1],"kind":"normal"})
    });
    function["cfg"]["edges"] = edges.collect();
}

#[test]
fn a_captured_body_with_only_its_flow_damaged_is_never_certain() {
    let of = |name: &str, reach| vec![(name.to_owned(), reach)];
    let doc = captured();
    assert_eq!(certain(&doc, "div_bound"), of("div", Reach::Always));
    assert_eq!(certain(&doc, "held"), of("div", Reach::Always));
    for name in ["guarded", "short"] {
        assert_eq!(certain(&doc, name), of("div", Reach::Unknown));
        let mut damaged = doc.clone();
        one_sided(function(&mut damaged, name));
        assert_eq!(certain(&damaged, name), of("div", Reach::Unknown), "{name}");
    }

    assert_eq!(certain(&doc, "early"), of("div", Reach::Unknown));
    let mut damaged = doc.clone();
    bypassed(function(&mut damaged, "early"), "div");
    assert_eq!(certain(&damaged, "early"), of("div", Reach::Unknown));

    let both = |add, div| vec![("add".to_owned(), add), ("div".to_owned(), div)];
    assert_eq!(certain(&doc, "later"), both(Reach::Never, Reach::Always));
    let mut damaged = doc;
    bypassed(function(&mut damaged, "later"), "add");
    assert_eq!(
        certain(&damaged, "later"),
        both(Reach::Unknown, Reach::Unknown)
    );
}

/// Takes the body's first statement out of every table and of the flow, but not of the text.
fn without_first_statement(function: &mut Value, operator: &str) {
    bypassed(function, operator);
    let root = function["root"].clone();
    let nodes = function["nodes"].as_array_mut().unwrap();
    let block = nodes.iter_mut().find(|node| node["id"] == root).unwrap();
    let mut gone = vec![block["children"].as_array_mut().unwrap().remove(0)];
    while let Some(id) = gone.pop() {
        let at = nodes.iter().position(|node| node["id"] == id).unwrap();
        let node = nodes.remove(at);
        gone.extend(node["children"].as_array().unwrap().iter().cloned());
    }
    let left: BTreeSet<_> = nodes.iter().map(|node| node["id"].to_string()).collect();
    for table in ["accesses", "refs", "places", "symbols", "values"] {
        let rows = function[table].as_array_mut().unwrap();
        rows.retain(|row| left.contains(&row["node"].to_string()));
    }
}

#[test]
fn a_captured_body_that_lost_its_first_statement_is_never_certain() {
    for (name, operator) in [("early", "div"), ("later", "add")] {
        let mut doc = captured();
        without_first_statement(function(&mut doc, name), operator);
        let expected = vec![(operator.to_owned(), Reach::Unknown)];
        assert_eq!(certain(&doc, name), expected);
    }
}

/// Reading a body refuses such a function, so this one takes its place afterwards.
#[test]
fn a_root_that_names_no_node_ends_the_line() {
    let doc = laid_out(flows(expression("div", 7, 0), &PATH));
    let doc: Document = serde_json::from_value(doc).unwrap();
    let mut rootless = doc.unit.as_ref().unwrap().functions.as_ref().unwrap()[1].clone();
    rootless.root = "gone".into();
    assert!(Body::new(&rootless).is_err());
    with_facts(&doc, "top", |facts| {
        let ordered = |function| {
            let mut body = Body::new(facts.body.function).unwrap();
            body.function = function;
            let facts = Facts {
                body: &body,
                ..*facts
            };
            let comments = CommentSyntax::of("rust");
            let setting = Setting {
                overflow: "checked",
                whole: true,
                comments,
            };
            let line = line(&facts, &contract(), comments, Part::body(setting));
            line.into_iter().map(String::from).collect::<Vec<_>>()
        };
        assert_eq!(ordered(facts.body.function), PATH);
        assert!(ordered(&rootless).is_empty());
    });
}

#[test]
fn an_operand_written_in_another_file_ends_the_line() {
    let mut doc = laid_out(flows(expression("div", 7, 0), &PATH));
    let files = doc["unit"]["files"].as_array_mut().unwrap();
    let mut other = files[0].clone();
    (other["id"], other["path"]) = (json!("file:other"), json!("src/other.rs"));
    files.push(other);
    assert_eq!(reach(&doc, "sum"), Reach::Always);
    // Its offsets are still those of the operand in the first file.
    node(&mut doc, 3)["span"]["file"] = json!("file:other");
    assert_eq!(reach(&doc, "sum"), Reach::Unknown);
}

#[test]
fn a_sign_is_the_whole_text_around_its_operand() {
    let mut doc = expression("neg", 128, 0);
    node(&mut doc, 1)["children"] = json!(["x"]);
    let nodes = &mut doc["unit"]["functions"][1]["nodes"];
    nodes.as_array_mut().unwrap().truncate(3);
    let doc = flows(doc, &["x", "sum", "top.block"]);
    for (whole, expected) in [
        ("-128", Reach::Always),
        ("- /* f() */ 128", Reach::Always),
        ("!128", Reach::Unknown),
        ("--128", Reach::Unknown),
        ("128", Reach::Unknown),
        ("-128?", Reach::Unknown),
        ("-128 + f()", Reach::Unknown),
    ] {
        let body = format!("{{ {whole} }}");
        let parts = [("top.block", body.as_str()), ("sum", whole), ("x", "128")];
        let written = placed(doc.clone(), &body, &parts);
        let found = surveyed(&written, &contract(), ("checked", true));
        assert_eq!(found["sum"].reach, expected, "{whole}");
    }
}

#[test]
fn an_operator_with_three_operands_ends_the_line() {
    let before = |operands: &[&str]| {
        let mut doc = expression("div", 7, 0);
        node(&mut doc, 0)["children"] = json!(["first", "sum"]);
        add(&mut doc, "first", "expression_statement", &["mask"]);
        add(&mut doc, "mask", "operator", operands);
        node(&mut doc, 5)["operator"] = json!("bit_and");
        for id in operands {
            add(&mut doc, id, "identifier", &[]);
        }
        let mut path = operands.to_vec();
        path.extend(["mask", "first", "x", "y", "sum", "top.block"]);
        reach(&laid_out(flows(doc, &path)), "sum")
    };
    assert_eq!(before(&["a", "b"]), Reach::Always);
    assert_eq!(before(&["a", "b", "c"]), Reach::Unknown);
}
