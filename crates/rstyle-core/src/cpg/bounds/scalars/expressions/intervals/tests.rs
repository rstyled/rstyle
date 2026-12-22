mod fixture;
mod other;
mod rules;
mod strays;
mod widths;

use super::super::{ExactValue, result};
use crate::cpg::bounds::scalars::test_support::with_facts;
use crate::cpg::model::Document;
use crate::runtime_bounds::contracts::Contracts;
use fixture::call;
use serde_json::{Value, json};

const PROFILE: &str = include_str!("tests/profile.toml");

fn check(doc: Value, expected: Option<bool>) {
    check_with(PROFILE, doc, expected);
}

fn check_with(profile: &str, doc: Value, expected: Option<bool>) {
    let parsed: Document = serde_json::from_value(doc).unwrap();
    let contracts = Contracts::parse_all(&[profile]).unwrap();
    let unit = parsed.unit.as_ref().unwrap();
    let roles = contracts.profiles(&unit.language.name, &parsed.producer);
    with_facts(&parsed, "top", |facts| {
        let got = roles.pure_expressions.and_then(|p| result(facts, p));
        let want = expected.map(|b| ("top.block".into(), ExactValue::Boolean(b)));
        assert_eq!(got, want);
    });
}

fn reject(doc: &Value, changes: &[(&str, Value)]) {
    for (path, value) in changes {
        let mut data = doc.clone();
        *data.pointer_mut(path).unwrap_or_else(|| panic!("{path}")) = value.clone();
        check(data, None);
    }
}

/// The sample profile with other values in one of its tables.
fn tuned(table: &str, changes: &[(&str, &str)]) -> String {
    let at = PROFILE.find(&format!("forms.\"sample:{table}]\n")).unwrap();
    let (before, rest) = PROFILE.split_at(at);
    let end = rest.find("\n\n").unwrap_or(rest.len());
    let (body, after) = rest.split_at(end);
    let body = changes.iter().fold(body.to_owned(), |text, (from, to)| {
        assert_eq!(text.matches(from).count(), 1, "{table}: {from}");
        text.replace(from, to)
    });
    format!("{before}{body}{after}")
}

fn with(doc: &Value, changes: &[(&str, Value)]) -> Value {
    let mut data = doc.clone();
    for (path, value) in changes {
        let (parent, field) = path.rsplit_once('/').unwrap();
        let target = data.pointer_mut(parent).unwrap_or_else(|| panic!("{path}"));
        match field.parse::<usize>() {
            Ok(index) => target[index] = value.clone(),
            Err(_) => target[field] = value.clone(),
        }
    }
    data
}

/// A producer that differs in these facts needs the matching profile, and no
/// other. The core has no preferred value to fall back on.
fn paired(table: &str, profile: &[(&str, &str)], doc: &Value, changes: &[(&str, Value)]) {
    let (profile, other) = (tuned(table, profile), with(doc, changes));
    check(doc.clone(), Some(true));
    check(other.clone(), None);
    check_with(&profile, doc.clone(), None);
    check_with(&profile, other, Some(true));
}

fn window(point: u128) -> Value {
    call("Window", &[("first", 4), ("limit", 9)], point)
}

fn closed(first: u128, last: u128, point: u128) -> Value {
    call("Closed", &[("first", first), ("last", last)], point)
}

#[test]
fn the_two_ends_are_independent_even_for_empty_or_reversed_intervals() {
    for (point, expected) in [(3, false), (4, true), (8, true), (9, false)] {
        check(window(point), Some(expected));
    }
    for first in [9, 10] {
        check(
            call("Window", &[("first", first), ("limit", 9)], 9),
            Some(false),
        );
    }
    check(closed(9, 9, 9), Some(true));
    check(closed(10, 9, 9), Some(false));
    check(closed(4, 9, 3), Some(false));
    check(closed(4, 9, 10), Some(false));
    check(closed(255, 255, 255), Some(true));
}

#[test]
fn one_sided_intervals_need_no_endpoint_arithmetic() {
    check(call("Tail", &[("first", 255)], 254), Some(false));
    check(call("Tail", &[("first", 255)], 255), Some(true));
    check(call("Head", &[("limit", 0)], 0), Some(false));
    check(call("Head", &[("limit", 255)], 254), Some(true));
    check(call("Through", &[("last", 0)], 0), Some(true));
    check(call("Through", &[("last", 0)], 1), Some(false));
    check(call("Through", &[("last", 255)], 255), Some(true));
}

#[test]
fn the_empty_record_requires_the_exact_selected_default_and_an_evaluated_point() {
    let doc = call("All", &[], 0);
    check(doc.clone(), Some(true));
    check(call("All", &[], 255), Some(true));
    reject(
        &doc,
        &[
            (
                "/unit/definitions/1/stable_identity",
                json!("other::Bounds"),
            ),
            ("/unit/functions/1/refs/0/selected", Value::Null),
            (
                "/unit/functions/1/refs/0/selected/id",
                json!("implementation"),
            ),
            (
                "/unit/functions/1/refs/0/selected_arguments/0",
                json!("byte"),
            ),
            ("/unit/functions/1/nodes/4/kind", json!("identifier")),
            ("/unit/types/0/arguments", json!(["byte"])),
            ("/unit/types/4/index", json!(1)),
        ],
    );
    let owned = [("/unit/definitions/2/callable/owner_type", json!("range"))];
    check(with(&doc, &owned), None);
}

#[test]
fn only_a_fresh_constructor_with_agreeing_function_item_and_request_is_closed() {
    let doc = closed(10, 20, 20);
    check(doc.clone(), Some(true));
    reject(
        &doc,
        &[
            ("/unit/functions/1/nodes/2/kind", json!("identifier")),
            (
                "/unit/functions/1/nodes/2/children",
                json!(["factory", "first"]),
            ),
            ("/unit/functions/1/nodes/7/kind", json!("call")),
            ("/unit/functions/1/refs/1/target/id", json!("test")),
            ("/unit/functions/1/refs/2/calls_back/value", json!(true)),
            (
                "/unit/functions/1/refs/2/instance_arguments/0",
                json!("flag"),
            ),
            (
                "/unit/definitions/3/operation",
                json!("sample:Closed.reset"),
            ),
            ("/unit/definitions/3/callable/parameters/0", json!("input")),
            ("/unit/definitions/3/callable/owner_type", json!("range")),
            ("/unit/types/10/definition", json!("test")),
            ("/unit/types/10/parameters/1", json!("flag")),
            ("/unit/types/10/result", json!("generic")),
        ],
    );
    let method = [(
        "/unit/definitions/3/callable/receiver",
        json!("borrow-owner"),
    )];
    check(with(&doc, &method), None);
}

#[test]
fn every_end_needs_its_declared_field() {
    let one = call("Through", &[("last", 9)], 9);
    check(one.clone(), Some(true));
    let field = |name: &str, ty: &str| json!([{"name":name,"type":ty}]);
    for (at, element, other) in [(0, "byte", "flag"), (9, "item", "byte")] {
        let path = format!("/unit/types/{at}/fields");
        for fields in [
            Value::Null,
            json!([]),
            field("first", element),
            field("last", other),
            json!([{"name":"last","type":element,"embedded":true}]),
            json!([{"name":"last","type":element},{"name":"first","type":element}]),
        ] {
            reject(&one, &[(path.as_str(), fields)]);
        }
    }
    reject(
        &one,
        &[
            (
                "/unit/definitions/0/stable_identity",
                json!("other::Through"),
            ),
            ("/unit/functions/1/nodes/2/members/0", json!("limit")),
            ("/unit/types/0/modifiers", json!([])),
            ("/unit/types/9/definition", json!("implementation")),
        ],
    );
    reject(
        &window(4),
        &[
            ("/unit/types/0/fields", field("first", "byte")),
            ("/unit/types/0/fields/0/name", json!("limit")),
            ("/unit/types/9/fields/1/type", json!("byte")),
        ],
    );
}

#[test]
fn a_form_without_named_ends_has_no_declared_fields() {
    for doc in [call("All", &[], 0), closed(4, 9, 9)] {
        let fields = json!([{"name":"first","type":"byte"}]);
        check(with(&doc, &[("/unit/types/0/fields", fields)]), None);
    }
}

#[test]
fn initializer_names_bind_the_endpoints_and_a_failed_lower_test_still_checks_the_upper() {
    let mut doc = window(3);
    let receiver = &mut doc["unit"]["functions"][1]["nodes"][2];
    receiver["members"] = json!(["limit", "first"]);
    receiver["children"] = json!(["limit", "first"]);
    check(doc.clone(), Some(false));
    doc["unit"]["functions"][1]["nodes"][4]["value"]["value"] = json!("4");
    check(doc.clone(), Some(true));
    reject(
        &window(3),
        &[
            ("/unit/functions/1/nodes/2/members/1", json!("first")),
            ("/unit/functions/1/nodes/6/value/value", json!("256")),
            ("/unit/functions/1/nodes/6/type", json!("flag")),
            ("/unit/functions/1/nodes/6/kind", json!("call")),
            ("/unit/functions/1/nodes/2/kind", json!("call")),
        ],
    );
}

#[test]
fn the_method_and_both_borrows_must_describe_the_same_concrete_application() {
    reject(
        &window(7),
        &[
            (
                "/unit/functions/1/refs/0/signature/parameters",
                json!(["borrow-range"]),
            ),
            ("/unit/functions/1/refs/0/signature/result", json!("byte")),
            (
                "/unit/functions/1/refs/0/instance_arguments/0",
                json!("flag"),
            ),
            ("/unit/functions/1/refs/0/dispatch", json!("dynamic")),
            ("/unit/functions/1/refs/0/calls_back/value", json!(true)),
            ("/unit/functions/1/nodes/2/adjustments", json!([])),
            (
                "/unit/functions/1/nodes/2/adjustments/0/mode",
                json!("exclusive"),
            ),
            (
                "/unit/functions/1/nodes/2/adjustments/0/kind",
                json!("reborrow"),
            ),
            (
                "/unit/functions/1/nodes/2/adjustments/0/target",
                json!("borrow-byte"),
            ),
            ("/unit/functions/1/nodes/3/kind", json!("operator")),
            ("/unit/definitions/2/callable/result", json!("byte")),
            (
                "/unit/functions/1/nodes/3/adjustments/0/target",
                json!("flag"),
            ),
            ("/unit/types/5/target", json!("generic")),
            ("/unit/types/5/mode", json!("exclusive")),
            ("/unit/types/6/mode", json!("exclusive")),
            ("/unit/types/7/mode", json!("exclusive")),
            ("/unit/types/8/mode", json!("exclusive")),
            ("/unit/types/7/target", json!("item")),
            ("/unit/types/8/target", json!("range")),
        ],
    );
}

/// The two loans are alike, but the call was asked for one of them only.
#[test]
fn the_point_has_the_very_type_that_the_call_was_given() {
    let mut doc = window(7);
    let types = doc["unit"]["types"].as_array_mut().unwrap();
    let mut twin = types[6].clone();
    twin["id"] = json!("twin");
    types.push(twin);
    check(doc.clone(), Some(true));
    let twins = [
        ("/unit/functions/1/nodes/3/type", json!("twin")),
        (
            "/unit/functions/1/nodes/3/adjustments/1/target",
            json!("twin"),
        ),
    ];
    check(with(&doc, &twins), None);
}

/// Definitions without a compilation could come from two different libraries.
#[test]
fn a_library_without_a_compilation_has_no_known_members() {
    for doc in [window(7), closed(4, 9, 9), call("All", &[], 7)] {
        for unknown in [Value::Null, json!("")] {
            let mut doc = doc.clone();
            for def in doc["unit"]["definitions"].as_array_mut().unwrap() {
                def["compilation"] = unknown.clone();
            }
            check(doc, None);
        }
    }
}

#[test]
fn a_call_or_borrow_with_another_number_of_operands_has_no_result() {
    reject(
        &window(7),
        &[
            ("/unit/functions/1/nodes/1/children", json!(["interval"])),
            ("/unit/functions/1/nodes/3/children", json!([])),
            ("/unit/definitions/2/callable/parameters", json!([])),
            (
                "/unit/definitions/2/callable/parameters",
                json!(["borrow-input", "borrow-input"]),
            ),
        ],
    );
    for (at, wider) in [
        (1, json!(["interval", "loan", "more"])),
        (3, json!(["point", "more"])),
        (4, json!(["more"])),
        (5, json!(["more"])),
    ] {
        let mut doc = window(7);
        let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
        nodes[at]["children"] = wider;
        nodes.push(fixture::number("more", 7));
        check(doc, None);
    }
    for (doc, at, wider) in [
        (
            closed(4, 9, 9),
            2,
            json!(["factory", "first", "last", "more"]),
        ),
        (closed(4, 9, 9), 7, json!(["more"])),
        (window(7), 2, json!(["first", "limit", "more"])),
    ] {
        let mut doc = doc;
        let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
        if nodes[at].get("members").is_some() {
            nodes[at]["members"] = wider.clone();
        }
        nodes[at]["children"] = wider;
        nodes.push(fixture::number("more", 7));
        check(doc, None);
    }
    let named = json!(["first", "limit", "more"]);
    let named = [("/unit/functions/1/nodes/2/members", named)];
    check(with(&window(7), &named), None);
}

#[test]
fn nominal_identity_and_exact_domain_are_both_required() {
    reject(
        &window(4),
        &[
            ("/producer/version", json!("2")),
            ("/producer/namespace", json!("foreign")),
            ("/unit/definitions/0/scope", json!("unit")),
            ("/unit/definitions/1/standard", json!(false)),
            ("/unit/definitions/2/operation", json!("sample:Head.test")),
            ("/unit/definitions/2/compilation", json!("other")),
            ("/unit/definitions/2/callable/owner_type", json!("range")),
            ("/unit/definitions/2/callable/modifiers", json!([])),
            ("/unit/types/0/arguments", json!([])),
            ("/unit/types/1/key", json!("sample:byte")),
            ("/unit/types/9/key", json!("sample:Head")),
            ("/unit/types/9/arguments", json!(["item", "item"])),
            ("/unit/types/2/signed", json!(true)),
            ("/unit/types/2/bits", json!(16)),
        ],
    );
}

#[test]
fn parameter_numbers_come_from_the_profile() {
    let numbers = |item: u32, input: u32| {
        [
            ("/unit/types/3/index", json!(item)),
            ("/unit/types/4/index", json!(input)),
        ]
    };
    let inherent = [
        ("parameters = [0]", "parameters = [3]"),
        ("point = 1", "point = 0"),
    ];
    paired("Window\".operation", &inherent, &window(4), &numbers(3, 0));
    let selected = [("receiver = 0", "receiver = 5"), ("point = 2", "point = 1")];
    paired(
        "All\".operation",
        &selected,
        &call("All", &[], 0),
        &numbers(5, 1),
    );
}

#[test]
fn a_constructor_has_its_own_owner_and_parameter_numbers() {
    let doc = closed(4, 9, 9);
    let wrong = tuned(
        "Closed\".constructor",
        &[("parameters = [0]", "parameters = [3]")],
    );
    check_with(&wrong, doc.clone(), None);
    let kind = [("kind = \"other\"", "kind = \"module\"")];
    check_with(&tuned("Closed\".constructor", &kind), doc.clone(), None);
    paired(
        "Closed\".constructor",
        &[("generics = 0", "generics = 1")],
        &doc,
        &[("/unit/definitions/3/callable/generics", json!(1))],
    );
}

#[test]
fn the_order_and_number_of_type_arguments_come_from_the_profile() {
    paired(
        "Window\".operation",
        &[(
            "[\"element\", \"element\"]",
            "[\"element\", \"record\", \"element\"]",
        )],
        &window(4),
        &[(
            "/unit/functions/1/refs/0/instance_arguments",
            json!(["byte", "range", "byte"]),
        )],
    );
    let order = json!(["byte", "range", "byte"]);
    let refs = [
        ("/unit/functions/1/refs/0/instance_arguments", order.clone()),
        ("/unit/functions/1/refs/0/selected_arguments", order),
    ];
    paired(
        "All\".operation",
        &[(
            "[\"record\", \"element\", \"element\"]",
            "[\"element\", \"record\", \"element\"]",
        )],
        &call("All", &[], 0),
        &refs,
    );
    check(with(&call("All", &[], 0), &refs[..1]), None);
}

#[test]
fn owner_kind_generic_count_and_declared_modifiers_come_from_the_profile() {
    let doc = window(4);
    for (from, to, path, value) in [
        (
            "kind = \"other\"",
            "kind = \"type\"",
            "/unit/definitions/1/kind",
            json!("type"),
        ),
        (
            "generics = 1",
            "generics = 2",
            "/unit/definitions/2/callable/generics",
            json!(2),
        ),
        (
            "modifiers = []",
            "modifiers = [\"sealed\"]",
            "/unit/types/9/modifiers",
            json!(["sealed"]),
        ),
    ] {
        paired("Window\".operation", &[(from, to)], &doc, &[(path, value)]);
    }
}

#[test]
fn a_record_without_ends_can_own_its_method() {
    paired(
        "All\".operation",
        &[
            (
                "{ trait = { identity = \"base::Bounds\", receiver = 0 } }",
                "{ implementation = { kind = \"other\", parameters = [], modifiers = [\"sealed\"] } }",
            ),
            ("[\"record\", \"element\", \"element\"]", "[\"element\"]"),
            ("point = 2", "point = 0"),
        ],
        &call("All", &[], 0),
        &[
            ("/unit/definitions/1/kind", json!("other")),
            ("/unit/definitions/2/callable/owner_type", json!("range")),
            ("/unit/types/4/index", json!(0)),
            ("/unit/types/8/target", json!("range")),
            (
                "/unit/functions/1/refs/0/instance_arguments",
                json!(["byte"]),
            ),
            ("/unit/functions/1/refs/0/selected", Value::Null),
            ("/unit/functions/1/refs/0/selected_arguments", Value::Null),
        ],
    );
}

#[test]
fn a_constructor_takes_one_value_for_each_end_of_its_form() {
    let one = tuned(
        "Closed\"",
        &[("\nupper = { argument = 1, inclusive = true }", "")],
    );
    let single = |point| call("Closed", &[("first", 4)], point);
    check_with(&one, single(3), Some(false));
    check_with(&one, single(4), Some(true));
    check_with(&one, closed(4, 9, 4), None);
    check(single(4), None);
    for changes in [
        (
            "/unit/definitions/3/callable/parameters",
            json!(["item", "item"]),
        ),
        ("/unit/types/10/parameters", json!(["byte", "byte"])),
    ] {
        check_with(&one, with(&single(4), &[changes]), None);
    }
}
