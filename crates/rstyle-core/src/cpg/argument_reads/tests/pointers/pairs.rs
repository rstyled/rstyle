use super::{Contracts, Value, inspect_with_profile, json, pair, pointer, profile, request};
use crate::cpg::argument_reads::{Compatibility, Document, Query, Tables, TypePair};

mod calls;
mod other;
mod strays;

const FREE: &str = "sample:fixed-input";
const BOUND: &str = "sample:universal-input";

fn registered() -> String {
    profile()
        + r#"
[pure_expressions.argument_reads.pointers.functions."sample:fixed-input"]
parameters = [{ kind = "reference", mode = "shared", target = { kind = "unit" } }]
result = { kind = "unit" }
readable_as = ["sample:fixed-input"]
erased_in_bodies = true

[pure_expressions.argument_reads.pointers.functions."sample:universal-input"]
parameters = [{ kind = "reference", mode = "shared", target = { kind = "unit" } }]
result = { kind = "unit" }
readable_as = ["sample:universal-input"]
erased_in_bodies = false
"#
}

fn keyed(id: &str, target: &str, key: &str) -> Value {
    let mut ty = pointer(id, target);
    ty["key"] = json!(key);
    ty
}

fn function(id: &str) -> Value {
    json!({
        "id":id, "kind":"function", "parameters":["input"], "result":"unit", "spelling":"callable"
    })
}

fn fixture(left: &str, right: &str) -> Value {
    let mut data = pair("left", "right");
    let unit = &mut data["unit"];
    unit["functions"][0]["refs"][1]["calls_back"]["value"] = json!(true);
    unit["types"].as_array_mut().unwrap().extend([
        keyed("left", "first", left),
        keyed("right", "second", right),
        function("first"),
        function("second"),
        json!({
            "id":"input", "kind":"reference", "target":"unit", "mode":"shared", "spelling":"input"
        }),
    ]);
    data
}

fn compare_with(value: Value, source: &str) -> Option<Box<TypePair>> {
    let doc: Document = serde_json::from_value(value).unwrap();
    let unit = doc.unit.as_ref()?;
    let contracts = Contracts::parse_all(&[source]).unwrap();
    contracts
        .profiles(&unit.language.name, &doc.producer)
        .pure_expressions?;
    let tables = Tables::with_contracts(unit, &contracts).unwrap();
    let mut query = Query::new(&doc, &tables)?;
    assert!(query.inspect(tables.function("caller")?).is_none());
    query.type_pair("caller")
}

fn compare(value: Value) -> Option<Box<TypePair>> {
    compare_with(value, &registered())
}

#[test]
fn comparison_names_exactly_one_operand_and_one_request_without_a_read() {
    let data = fixture(FREE, BOUND);
    let fact = compare(data.clone()).unwrap();
    let caller = &data["unit"]["functions"][1];
    let body = &data["unit"]["functions"][0];
    assert_eq!(
        serde_json::to_value(fact).unwrap(),
        json!({
            "caller":caller["id"], "call":caller["nodes"][3]["id"],
            "callee":body["definition"], "body":body["id"],
            "operand":caller["nodes"][2]["id"], "actual":"left",
            "request_site":body["refs"][1]["node"], "requested":"right",
            "operation":"advance", "compatibility":"incompatible"
        })
    );
}

#[test]
fn renamed_binders_share_a_class_but_equal_display_strings_are_insufficient() {
    for (left, right, result) in [
        (FREE, FREE, Compatibility::Compatible),
        (BOUND, BOUND, Compatibility::Compatible),
        (FREE, BOUND, Compatibility::Incompatible),
        (BOUND, FREE, Compatibility::Incompatible),
    ] {
        let mut data = fixture(left, right);
        let pair = compare(data.clone()).unwrap();
        assert_ne!(pair.actual, pair.requested);
        assert_eq!(pair.compatibility, result);
        data["unit"]["types"][9]["spelling"] = json!("changed");
        assert_eq!(compare(data).unwrap(), pair);
    }
}

fn erased(key: &str) -> Value {
    let mut data = fixture(key, key);
    let unit = &mut data["unit"];
    unit["types"]
        .as_array_mut()
        .unwrap()
        .push(keyed("declared", "first", key));
    unit["definitions"][2]["callable"]["parameters"] = json!(["declared"]);
    unit["functions"][1]["signature"]["parameters"][0]["type"] = json!("declared");
    request(&mut unit["functions"][0], "left");
    data
}

#[test]
fn erasure_requires_the_same_target_a_profile_that_allows_it_and_a_closed_caller() {
    let data = erased(FREE);
    let fact = compare(data.clone()).unwrap();
    assert_eq!(fact.actual, fact.requested);
    assert_eq!(fact.compatibility, Compatibility::Compatible);
    assert_eq!(compare(erased(BOUND)), None);
    let swapped = registered()
        .replace("in_bodies = true", "in_bodies = other")
        .replace("in_bodies = false", "in_bodies = true")
        .replace("in_bodies = other", "in_bodies = false");
    assert_eq!(compare_with(data.clone(), &swapped), None);
    let bound = compare_with(erased(BOUND), &swapped).unwrap();
    assert_eq!(bound.compatibility, Compatibility::Compatible);
    let mut changed = data.clone();
    changed["unit"]["types"][12]["target"] = json!("second");
    assert_eq!(compare(changed), None);
    let mut generic = data;
    generic["unit"]["functions"][1]["signature"]["lifetimes"] = json!([{"id":"l","name":"l"}]);
    assert_eq!(compare(generic), None);
}

#[test]
fn an_opaque_link_to_the_same_target_cannot_carry_contradictory_classes() {
    let mut data = fixture(FREE, BOUND);
    data["unit"]["types"][8]["target"] = json!("first");
    assert_eq!(compare(data.clone()), None);
    data["unit"]["types"][7]["key"] = json!(BOUND);
    assert_eq!(
        compare(data).unwrap().compatibility,
        Compatibility::Compatible
    );
}

#[test]
fn closed_types_reject_unresolved_binders_and_noncanonical_signatures() {
    for (index, field, change) in [
        (7, "key", Value::Null),
        (8, "key", json!("sample:other")),
        (8, "mode", json!("owned")),
        (8, "target", Value::Null),
        (8, "normalized", json!("left")),
        (9, "definition", json!("reader")),
        (9, "modifiers", json!(["foreign"])),
        (9, "parameters", json!(["input", "input"])),
        (9, "result", json!("signed")),
        (10, "arguments", json!(["unit"])),
        (10, "bits", json!(64)),
        (11, "mode", json!("exclusive")),
        (11, "region", json!("other")),
        (11, "target", json!("signed")),
        (1, "key", json!("sample:other")),
    ] {
        let mut data = fixture(FREE, BOUND);
        data["unit"]["types"][index][field] = change;
        assert_eq!(compare(data), None, "{index}.{field}");
    }
}

#[test]
fn losing_a_resolution_borrow_or_callback_fact_cannot_produce_a_pair() {
    for (path, change) in [
        ("/unit/functions/0/refs/1/calls_back/value", json!(false)),
        ("/unit/functions/0/refs/1/calls_back", Value::Null),
        (
            "/unit/functions/0/refs/1/instance_arguments",
            json!(["left"]),
        ),
        ("/unit/functions/0/refs/1/signature/result", json!("left")),
        ("/unit/functions/0/places/0/escapes", json!(true)),
        ("/unit/functions/0/nodes/1/adjustments", json!([])),
        ("/unit/functions/1/refs/0/target/id", json!("caller")),
        ("/unit/functions/1/refs/2/target/id", json!("other")),
        ("/unit/functions/1/symbols/0/mutable", json!(true)),
        ("/unit/functions/1/nodes/1/type", json!("unsigned")),
        ("/unit/functions/1/accesses", json!([])),
        (
            "/unit/functions/1/signature/parameters/0/annotation",
            Value::Null,
        ),
        ("/unit/definitions/1/standard", json!(false)),
        ("/unit/definitions/3/compilation", json!("another")),
        (
            "/coverage/capabilities/evaluation-order/status",
            json!("unknown"),
        ),
    ] {
        let mut data = fixture(FREE, BOUND);
        *data.pointer_mut(path).unwrap() = change;
        assert_eq!(compare(data), None, "{path}");
    }
    let mut data = fixture(FREE, BOUND);
    data["unit"]["functions"][0]["refs"][1]["calls_back"]["runs"] = json!([]);
    assert_eq!(compare(data), None);
}

#[test]
fn a_second_caller_comparing_the_same_request_keeps_its_own_operand() {
    let mut data = fixture(FREE, BOUND);
    let other = pair("right", "right");
    let mut def = other["unit"]["definitions"][2].clone();
    def["id"] = json!("other");
    def["stable_identity"] = json!("other");
    let mut body = other["unit"]["functions"][1].clone();
    body["definition"] = json!("other");
    body["id"] = json!("other-body");
    data["unit"]["definitions"]
        .as_array_mut()
        .unwrap()
        .push(def);
    data["unit"]["functions"].as_array_mut().unwrap().push(body);
    let doc: Document = serde_json::from_value(data).unwrap();
    let contracts = Contracts::parse_all(&[&registered()]).unwrap();
    let tables = Tables::with_contracts(doc.unit.as_ref().unwrap(), &contracts).unwrap();
    let query = Query::new(&doc, &tables).unwrap();
    let first = query.type_pair("caller").unwrap();
    let second = query.type_pair("other").unwrap();
    assert_eq!(first.compatibility, Compatibility::Incompatible);
    assert_eq!(second.compatibility, Compatibility::Compatible);
    assert_eq!(first.request_site, second.request_site);
    assert_ne!(first.caller, second.caller);
    assert_ne!(first.actual, second.actual);
    assert_eq!(first, query.type_pair("caller").unwrap());
}

fn refused(from: &str, to: &str) {
    let source = registered();
    assert!(Contracts::parse_all(&[&source]).is_ok());
    let changed = source.replace(from, to);
    assert_ne!(changed, source, "{from}");
    assert!(Contracts::parse_all(&[&changed]).is_err(), "{to}");
}

#[test]
fn a_function_pointer_key_is_new_and_belongs_to_the_language() {
    assert_eq!(compare_with(fixture(FREE, FREE), &profile()), None);
    for invalid in [
        FREE,
        "other:bound",
        "bound",
        "sample:",
        "sample:with space",
        "sample:signed",
        "sample:byte",
        "sample:opaque",
        "sample:advance",
        "sample:cursor-type",
    ] {
        refused(BOUND, invalid);
    }
}

#[test]
fn a_profile_states_a_complete_signature_and_known_partners() {
    let input = r#"{ kind = "reference", mode = "shared", target = { kind = "unit" } }"#;
    for invalid in [
        r#"{ kind = "reference", mode = "shared" }"#,
        r#"{ kind = "reference", target = { kind = "unit" } }"#,
        r#"{ kind = "reference", mode = "raw", target = { kind = "unit" } }"#,
        r#"{ kind = "reference", mode = "shared", target = { kind = "integer" } }"#,
        r#"{ kind = "reference", mode = "shared", target = { kind = "unit", mode = "shared" } }"#,
        r#"{ kind = "pointer", mode = "shared", target = { kind = "unit" } }"#,
        r#"{ kind = "pointer", mode = "raw", target = { kind = "tuple" } }"#,
        r#"{ kind = "pointer", mode = "raw" }"#,
        r#"{ kind = "unit", target = { kind = "unit" } }"#,
        r#"{ kind = "integer" }"#,
    ] {
        refused(input, invalid);
        refused(
            r#"result = { kind = "unit" }"#,
            &format!("result = {invalid}"),
        );
    }
    let known = r#"readable_as = ["sample:fixed-input"]"#;
    for invalid in [
        "",
        r#"readable_as = ["sample:other"]"#,
        r#"readable_as = ["sample:signed"]"#,
        r#"readable_as = ["sample:fixed-input", "sample:fixed-input"]"#,
    ] {
        refused(known, invalid);
    }
    refused("erased_in_bodies = true", "");
}

#[test]
fn registering_function_types_neither_changes_scalar_reads_nor_upgrades_old_graphs() {
    let doc: Document = serde_json::from_value(pair("signed", "signed")).unwrap();
    let reads = inspect_with_profile(&doc, &profile()).unwrap();
    let enabled = registered();
    assert_eq!(inspect_with_profile(&doc, &enabled).unwrap(), reads);
    let contracts = Contracts::parse_all(&[&enabled]).unwrap();
    let tables = Tables::with_contracts(doc.unit.as_ref().unwrap(), &contracts).unwrap();
    assert_eq!(Query::new(&doc, &tables).unwrap().type_pair("caller"), None);

    let mut older = fixture(FREE, BOUND);
    for ty in &mut older["unit"]["types"].as_array_mut().unwrap()[7..9] {
        ty.as_object_mut().unwrap().remove("key");
    }
    assert_eq!(compare(older), None);
}
