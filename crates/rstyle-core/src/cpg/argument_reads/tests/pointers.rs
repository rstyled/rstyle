use super::{Contracts, Outcome, PROFILE, Value, inspect_with_profile, json, outcomes, sample};

mod pairs;

fn profile() -> String {
    PROFILE.replacen(
        r#""sample:float"]"#,
        r#""sample:float", "sample:byte", "sample:octet", "sample:short"]"#,
        1,
    ) + r#"
[pure_expressions.argument_reads.pointers]
raw = "raw"
opaque = "sample:opaque"
identity = "library::Opaque"
modifiers = ["sealed"]

[pure_expressions.argument_reads.pointers.narrow]
"sample:byte" = { kind = "integer", bits = 8, signed = true }
"sample:octet" = { kind = "integer", bits = 8, signed = false }
"sample:short" = { kind = "integer", bits = 16, signed = true }
"#
}

fn outcome(value: Value) -> Option<Outcome> {
    let doc = serde_json::from_value(value).unwrap();
    let reads = inspect_with_profile(&doc, &profile())?;
    assert_eq!(reads.len(), 1);
    Some(reads[0].outcome)
}

fn request(reader: &mut Value, ty: &str) {
    for index in [0, 2, 3, 4] {
        reader["nodes"][index]["type"] = json!(ty);
    }
    reader["refs"][1]["instance_arguments"] = json!([ty]);
    reader["refs"][1]["signature"]["result"] = json!(ty);
}

fn single_read(reader: &mut Value) {
    let nodes = reader["nodes"].as_array_mut().unwrap();
    nodes.drain(5..10);
    nodes[5]["children"].as_array_mut().unwrap().truncate(1);
    let edges = reader["cfg"]["edges"].as_array_mut().unwrap();
    edges[5]["target"] = edges[10]["target"].clone();
    edges.drain(6..11);
    reader["refs"].as_array_mut().unwrap().truncate(2);
    for table in ["places", "accesses"] {
        reader[table].as_array_mut().unwrap().truncate(1);
    }
}

fn single_argument(caller: &mut Value, ty: &str) {
    let nodes = caller["nodes"].as_array_mut().unwrap();
    nodes.drain(2..4);
    nodes[3]["children"].as_array_mut().unwrap().remove(2);
    nodes[2]["kind"] = json!("identifier");
    nodes[2]["type"] = json!(ty);
    nodes[2].as_object_mut().unwrap().remove("value");
    let id = nodes[2]["id"].clone();
    let edges = caller["cfg"]["edges"].as_array_mut().unwrap();
    edges[2]["target"] = id.clone();
    edges.drain(3..5);
    caller["signature"]["parameters"] = json!([{
        "symbol":"p", "bindings":["p"], "position":0, "type":ty,
        "span":{"file":"file:f","start":154,"end":155},
        "annotation":{"file":"file:f","start":156,"end":168}
    }]);
    caller["symbols"] = json!([{
        "id":"p", "kind":"parameter", "name":"p", "scope":"caller", "mutable":false, "type":ty,
        "declared":{"file":"file:f","start":154,"end":155}
    }]);
    caller["accesses"] = json!([{"node":id,"mode":"read","symbol":"p"}]);
    caller["refs"].as_array_mut().unwrap().push(json!({
        "node":id, "status":"resolved", "target":{"kind":"symbol","id":"p"}
    }));
}

fn pair(actual: &str, requested: &str) -> Value {
    let mut data = sample();
    let unit = &mut data["unit"];
    unit["definitions"][2]["callable"]["parameters"] = json!([actual]);
    let reader = &mut unit["functions"][0];
    request(reader, requested);
    single_read(reader);
    single_argument(&mut unit["functions"][1], actual);
    data
}

fn pointer(id: &str, target: &str) -> Value {
    json!({"kind":"pointer","id":id,"mode":"raw","target":target,"spelling":"pointer"})
}

fn pointees(actual: &str, requested: &str) -> Value {
    let mut data = pair("actual", "requested");
    data["unit"]["types"].as_array_mut().unwrap().extend([
        pointer("actual", actual),
        pointer("requested", requested),
        pointer("inner", "signed"),
        pointer("other", "unsigned"),
        json!({"kind":"float","id":"float","key":"sample:float","bits":64,"spelling":"float"}),
        json!({"kind":"integer","id":"wide","key":"sample:wide","bits":64,"signed":false,"spelling":"wide"}),
    ]);
    data
}

#[test]
fn integer_width_substitution_stops_at_the_right_indirection() {
    assert_eq!(outcomes(pointees("signed", "unsigned")), None);
    for (a, b, expected) in [
        ("signed", "unsigned", Outcome::Matched),
        ("inner", "other", Outcome::Matched),
        ("inner", "unsigned", Outcome::Incompatible),
        ("wide", "unsigned", Outcome::Incompatible),
        ("float", "wide", Outcome::Incompatible),
        ("float", "float", Outcome::Matched),
    ] {
        assert_eq!(outcome(pointees(a, b)), Some(expected), "{a} vs {b}");
    }
}

#[test]
fn a_matched_pointer_cannot_certify_a_reader_with_a_second_request() {
    let mut data = pointees("signed", "unsigned");
    assert_eq!(outcome(data.clone()), Some(Outcome::Matched));

    // Keep the same caller and first request, but add the sample's second read.
    let reader = &mut data["unit"]["functions"][0];
    *reader = sample()["unit"]["functions"][0].clone();
    request(reader, "requested");
    let doc = serde_json::from_value(data).unwrap();
    assert!(inspect_with_profile(&doc, &profile()).is_none());
}

#[test]
fn pointers_cannot_substitute_for_integer_values_in_either_direction() {
    for (a, b) in [("wide", "ptr"), ("ptr", "wide")] {
        let mut d = pair(a, b);
        d["unit"]["types"].as_array_mut().unwrap().extend([
            pointer("ptr", "unsigned"),
            json!({"kind":"integer","id":"wide","key":"sample:wide","bits":64,"signed":false,"spelling":"wide"}),
        ]);
        assert_eq!(outcome(d), Some(Outcome::Incompatible));
    }
}

#[test]
fn contradictory_or_unresolved_structural_evidence_abstains() {
    for (field, value) in [
        ("normalized", json!("unsigned")),
        ("target", json!("missing")),
        ("target", json!("actual")),
        ("target", json!("callee")),
        ("target", json!("unit")),
        ("mode", json!("shared")),
        ("items", json!([])),
        ("key", json!("sample:signed")),
        ("modifiers", json!(["tag"])),
        ("region", json!("scope")),
        ("bits", json!(64)),
    ] {
        let mut d = pointees("signed", "unsigned");
        d["unit"]["types"][7][field] = value;
        assert_eq!(outcome(d), None, "{field}");
    }
}

fn with_library(actual: &str, requested: &str) -> Value {
    let mut data = pointees(actual, requested);
    let unit = &mut data["unit"];
    let origin = unit["definitions"][1]["compilation"].clone();
    unit["definitions"].as_array_mut().unwrap().push(json!({
        "kind":"type","name":"Opaque","id":"opaque","scope":"library","standard":true,
        "stable_identity":"library::Opaque","compilation":origin
    }));
    unit["types"].as_array_mut().unwrap().extend([
        json!({"kind":"sum","definition":"opaque","id":"opaque","key":"sample:opaque",
            "arguments":[],"modifiers":["sealed"],"spelling":"Opaque"}),
        json!({"kind":"integer","id":"byte","key":"sample:byte","bits":8,"signed":true,"spelling":"byte"}),
        json!({"kind":"integer","id":"octet","key":"sample:octet","bits":8,"signed":false,"spelling":"octet"}),
        json!({"kind":"integer","id":"short","key":"sample:short","bits":16,"signed":true,"spelling":"short"}),
        pointer("indirect", "opaque"), pointer("letter", "octet"),
    ]);
    data
}

#[test]
fn byte_exception_requires_immediate_targets_of_matching_indirections() {
    for (a, b, expected) in [
        ("opaque", "byte", Outcome::Matched),
        ("octet", "opaque", Outcome::Matched),
        ("opaque", "opaque", Outcome::Matched),
        ("opaque", "short", Outcome::Incompatible),
        ("byte", "octet", Outcome::Matched),
        ("indirect", "letter", Outcome::Matched),
        ("indirect", "octet", Outcome::Incompatible),
    ] {
        assert_eq!(outcome(with_library(a, b)), Some(expected), "{a} vs {b}");
    }
    let mut d = with_library("byte", "octet");
    request(&mut d["unit"]["functions"][0], "byte");
    assert_eq!(outcome(d), None);
}

#[test]
fn neither_matching_spelling_nor_a_key_can_replace_a_library_identity() {
    for (field, value) in [
        ("standard", json!(false)),
        ("destructor", json!(true)),
        ("kind", json!("other")),
        ("scope", json!("unit")),
        ("compilation", json!("foreign")),
        ("stable_identity", json!("other::Opaque")),
        ("operation", json!("sample:advance")),
    ] {
        let mut d = with_library("opaque", "byte");
        d["unit"]["definitions"][5][field] = value;
        assert_eq!(outcome(d), None, "{field}");
    }
    let mut d = with_library("byte", "opaque");
    d["unit"]["definitions"][5]["compilation"] = json!("foreign");
    assert_eq!(outcome(d), None);
}

fn reference_pair(actual: &str, requested: &str) -> Value {
    let mut data = pointees(actual, requested);
    let unit = &mut data["unit"];
    unit["types"].as_array_mut().unwrap().extend([
        pointer("written",actual),
        json!({"kind":"reference","mode":"shared","target":"signed","id":"left","spelling":"reference"}),
        json!({"kind":"reference","mode":"shared","target":"unsigned","id":"right","spelling":"reference"}),
        json!({"kind":"tuple","items":["left"],"id":"first","spelling":"tuple"}),
        json!({"kind":"tuple","items":["right"],"id":"second","spelling":"tuple"}),
    ]);
    unit["definitions"][2]["callable"]["parameters"] = json!(["written"]);
    let signature = &mut unit["functions"][1]["signature"];
    signature["parameters"][0]["type"] = json!("written");
    signature["lifetimes"] = json!([{
        "id":"scope","name":"outer","position":0,"elided":false,
        "span":{"file":"file:f","start":152,"end":153}
    }]);
    data
}

#[test]
fn a_reference_in_a_product_must_preserve_mode_and_element_identity() {
    assert_eq!(
        outcome(reference_pair("left", "right")),
        Some(Outcome::Matched)
    );
    let mut d = reference_pair("first", "second");
    assert_eq!(outcome(d.clone()), Some(Outcome::Incompatible));
    d["unit"]["types"][14]["target"] = json!("unsigned");
    assert_eq!(outcome(d.clone()), Some(Outcome::Matched));
    d["unit"]["types"][14]["mode"] = json!("exclusive");
    assert_eq!(outcome(d), Some(Outcome::Incompatible));
}

#[test]
fn matching_products_require_one_reference_and_no_conflicting_type_evidence() {
    let pair = reference_pair("first", "first");
    assert_eq!(outcome(pair.clone()), Some(Outcome::Matched));
    for (field, value) in [
        ("items", json!([])),
        ("items", json!(["left", "right"])),
        ("normalized", json!("second")),
        ("target", json!("left")),
        ("mode", json!("shared")),
    ] {
        let mut data = pair.clone();
        let product = data["unit"]["types"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|ty| ty["id"] == "first")
            .unwrap();
        product[field] = value;
        assert_eq!(outcome(data), None, "{field}");
    }
}

#[test]
fn only_one_explicit_region_can_explain_an_erased_parameter_type() {
    assert_eq!(
        outcome(reference_pair("left", "left")),
        Some(Outcome::Matched)
    );
    for (path, value) in [
        ("/unit/functions/1/signature/lifetimes", json!([])),
        (
            "/unit/functions/1/signature/lifetimes/0/elided",
            json!(true),
        ),
        ("/unit/functions/1/signature/lifetimes/0/position", json!(1)),
        (
            "/unit/functions/1/signature/lifetimes/0/span/end",
            json!(165),
        ),
        ("/unit/functions/1/symbols/0/declared/end", json!(164)),
        ("/unit/types/13/target", json!("right")),
        ("/unit/types/14/mode", json!("unknown")),
    ] {
        let mut d = reference_pair("left", "left");
        *d.pointer_mut(path).unwrap() = value;
        assert_eq!(outcome(d), None, "{path}");
    }
    let mut d = reference_pair("left", "left");
    d["unit"]["types"][14]["region"] = json!("outer");
    assert_eq!(outcome(d), None);
    assert_eq!(outcome(reference_pair("signed", "signed")), None);
}

#[test]
fn ambiguous_pointer_profiles_cannot_authorize_new_domains() {
    assert!(Contracts::parse_all(&[&profile()]).is_ok());
    for (from, to) in [
        ("raw = \"raw\"", "raw = \"exclusive\""),
        ("sample:opaque", "sample:signed"),
        ("sample:opaque", "other:opaque"),
        ("library::Opaque", " "),
        ("[\"sealed\"]", "[\"sealed\",\"sealed\"]"),
        ("bits = 16", "bits = 8"),
        ("bits = 8, signed = false", "bits = 16, signed = false"),
        ("bits = 16", "bits = 32"),
    ] {
        let bad = profile().replace(from, to);
        assert!(Contracts::parse_all(&[&bad]).is_err(), "{to}");
    }
}

#[test]
fn a_forwarded_argument_requires_one_unadjusted_parameter_read() {
    let data = pair("signed", "signed");
    assert_eq!(outcomes(data.clone()), Some(vec![Outcome::Matched]));

    let mut unbound = data.clone();
    unbound["unit"]["definitions"][2]["callable"]["parameters"] = json!([]);
    unbound["unit"]["functions"][1]["signature"]["parameters"] = json!([]);
    assert_eq!(outcomes(unbound), None);

    let mut unread = data.clone();
    unread["unit"]["functions"][1]["accesses"] = json!([]);
    assert_eq!(outcomes(unread), None);

    let mut converted = data;
    let argument = &mut converted["unit"]["functions"][1]["nodes"][2];
    argument["adjustments"] = json!([{"kind":"other","target":"unsigned"}]);
    assert_eq!(outcomes(converted), None);
}
