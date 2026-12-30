use super::{Argument, Document, Domain, Outcome, Query, Read, Scalar, Tables, TypeKind};
use crate::runtime_bounds::contracts::Contracts;
use serde_json::{Value, json};

mod direct;
mod pointers;

const PROFILE: &str = include_str!("sample.toml");

fn sample() -> Value {
    serde_json::from_str(include_str!("sample.json")).unwrap()
}

fn inspect(doc: &Document) -> Option<Box<[Read]>> {
    inspect_with_profile(doc, PROFILE)
}

fn inspect_with_profile(doc: &Document, profile: &str) -> Option<Box<[Read]>> {
    let unit = doc.unit.as_ref()?;
    let contracts = Contracts::parse_all(&[profile]).ok()?;
    contracts
        .profiles(&unit.language.name, &doc.producer)
        .pure_expressions?;
    let tables = Tables::with_contracts(unit, &contracts).ok()?;
    Query::new(doc, &tables)?.inspect(tables.function("caller")?)
}

fn outcomes(value: Value) -> Option<Vec<Outcome>> {
    let doc: Document = serde_json::from_value(value).unwrap();
    Some(inspect(&doc)?.iter().map(|r| r.outcome).collect())
}

#[test]
fn declaration_and_read_must_describe_one_operation() {
    for (path, change) in [
        ("/unit/definitions/1/owner", json!("caller")),
        ("/unit/definitions/1/compilation", Value::Null),
        ("/unit/definitions/1/compilation", json!("foreign")),
        ("/unit/definitions/1/callable/owner_type", json!("signed")),
        (
            "/unit/definitions/1/callable/receiver",
            json!("cursor-type"),
        ),
        ("/unit/definitions/1/callable/result", json!("unsigned")),
        ("/unit/definitions/1/callable/generics", json!(2)),
        ("/unit/definitions/1/callable/parameters", json!(["signed"])),
        ("/unit/definitions/0/kind", json!("other")),
        ("/unit/types/3/kind", json!("opaque")),
        ("/unit/functions/0/nodes/4/type", json!("unsigned")),
        ("/unit/functions/1/nodes/7/type", json!("unsigned")),
        ("/unit/target/pointer_width", json!(32)),
        ("/unit/target/triple", json!("other")),
        ("/unit/toolchain/name", json!("other")),
        ("/unit/language/version", json!("2")),
        ("/coverage/layers/ast/status", json!("unsupported")),
        ("/coverage/layers/method/status", json!("unknown")),
        (
            "/coverage/capabilities/mutability/status",
            json!("unsupported"),
        ),
    ] {
        let mut d = sample();
        *d.pointer_mut(path).unwrap() = change;
        assert_eq!(outcomes(d), None, "{path}");
    }
}

#[test]
fn a_second_read_cannot_switch_declarations_under_one_operation_key() {
    let mut d = sample();
    let unit = &mut d["unit"];
    let mut other = unit["definitions"][1].clone();
    other["id"] = json!("other");
    other["stable_identity"] = json!("other");
    unit["definitions"].as_array_mut().unwrap().push(other);
    assert_eq!(
        outcomes(d.clone()),
        Some(vec![Outcome::Matched, Outcome::Matched])
    );
    d["unit"]["functions"][0]["refs"][3]["target"]["id"] = json!("other");
    assert_eq!(outcomes(d), None);
}

#[test]
fn an_empty_method_identity_cannot_name_the_operation() {
    let mut d = sample();
    d["unit"]["definitions"][1]["id"] = json!("");
    let references = &mut d["unit"]["functions"][0]["refs"];
    for i in [1, 3] {
        references[i]["target"]["id"] = json!("");
    }
    assert_eq!(outcomes(d), None);
}

#[test]
fn contradictory_item_or_result_type_evidence_abstains() {
    let mut d = sample();
    d["unit"]["types"][5]["arguments"] = json!(["unsigned"]);
    assert_eq!(outcomes(d), None);
    let mut d = sample();
    d["unit"]["types"][1]["normalized"] = json!("signed");
    assert_eq!(outcomes(d), None);
}

#[test]
fn direct_call_evidence_requires_source_provenance_and_an_unambiguous_callee() {
    let mut d = sample();
    d["coverage"]["capabilities"]["macro-provenance"]["status"] = json!("unknown");
    assert_eq!(outcomes(d), None);
    let mut d = sample();
    d["unit"]["functions"][1]["nodes"][0]["literal"] = json!("42");
    assert_eq!(outcomes(d), None);
}

#[test]
fn duplicated_places_and_contradictory_dispatch_abstain() {
    let mut d = sample();
    let places = &mut d["unit"]["functions"][0]["places"];
    places[1]["id"] = places[0]["id"].clone();
    assert_eq!(outcomes(d), None);

    let mut d = sample();
    let refs = &mut d["unit"]["functions"][1]["refs"];
    refs[1]["signature"] = json!({"parameters":["unsigned"],"result":"signed"});
    assert_eq!(outcomes(d), None);

    let mut d = sample();
    d["unit"]["functions"][0]["refs"][2]["calls_back"] = json!({
        "value":true, "reason":"indirect call"
    });
    assert_eq!(outcomes(d), None);
}

#[test]
fn a_fixed_argument_cannot_move_into_the_tail_by_reordering_the_tree_and_cfg() {
    let mut d = unsigned_first();
    assert_eq!(outcomes(d.clone()), Some(vec![Outcome::Unrepresentable]));
    let f = &mut d["unit"]["functions"][1];
    let args = f["nodes"][5]["children"].as_array_mut().unwrap();
    args.swap(1, 2);
    let edges = f["cfg"]["edges"].as_array_mut().unwrap();
    let fixed = edges[1]["target"].clone();
    let magnitude = edges[2]["target"].clone();
    let negation = edges[3]["target"].clone();
    edges[1]["target"] = magnitude.clone();
    edges[2]["source"] = magnitude;
    edges[2]["target"] = negation.clone();
    edges[3]["source"] = negation;
    edges[3]["target"] = fixed.clone();
    edges[4]["source"] = fixed;
    assert_eq!(outcomes(d), None);
}

#[test]
fn two_reads_are_ordered_per_call_after_the_fixed_prefix() {
    let doc = serde_json::from_value(sample()).unwrap();
    let reads = inspect(&doc).unwrap();
    assert_eq!(reads.len(), 2);
    assert_eq!(
        (reads[0].caller.as_str(), reads[0].callee.as_str()),
        ("body-caller", "reader")
    );
    assert_eq!(reads[0].call, reads[1].call);
    assert_ne!(reads[0].read, reads[1].read);
    assert_eq!((reads[0].position, reads[1].position), (0, 1));
    assert_eq!(reads[0].operand.as_deref(), Some("f6e17d950.8"));
    assert_eq!(reads[1].operand.as_deref(), Some("f6e17d950.10"));
    for read in reads {
        assert_eq!(read.reader, "body-reader");
        assert_eq!(read.outcome, Outcome::Matched);
        assert_eq!(read.actual, Some(read.requested));
    }
}

#[test]
fn no_extra_argument_can_be_reused_or_borrowed_from_the_prefix() {
    let mut doc: Document = serde_json::from_value(sample()).unwrap();
    let fs = doc.unit.as_mut().unwrap().functions.as_mut().unwrap();
    let caller = &mut fs[1];
    caller.nodes[5].children.pop();
    caller.nodes.remove(4);
    let edge = caller.cfg.edges.remove(5);
    caller.cfg.edges[4].target = edge.target;
    let reads = inspect(&doc).unwrap();
    assert_eq!(reads.len(), 2);
    assert_eq!(reads[0].outcome, Outcome::Matched);
    assert_eq!(reads[1].outcome, Outcome::Exhausted);
    assert!(reads[1].operand.is_none() && reads[1].actual.is_none());
}

fn unsigned_first() -> Value {
    let mut d = sample();
    let reader = &mut d["unit"]["functions"][0];
    for index in [0, 2, 3, 4] {
        reader["nodes"][index]["type"] = json!("unsigned");
    }
    reader["refs"][1]["instance_arguments"] = json!(["unsigned"]);
    reader["refs"][1]["signature"]["result"] = json!("unsigned");
    d
}

#[test]
fn opposite_sign_requires_the_integer_and_stops_at_the_first_failure() {
    let mut d = unsigned_first();
    assert_eq!(outcomes(d.clone()), Some(vec![Outcome::Unrepresentable]));
    d["unit"]["functions"][1]["nodes"][2]["value"]["value"] = json!("0");
    assert_eq!(outcomes(d), Some(vec![Outcome::Matched, Outcome::Matched]));
}

#[test]
fn data_dependent_sign_is_unknown_and_never_assumed_zero() {
    let mut d = sample();
    d["unit"]["definitions"][2]["callable"]["parameters"] = json!(["signed"]);
    let f = &mut d["unit"]["functions"][1];
    let id = f["nodes"][4]["id"].clone();
    f["nodes"][4]["kind"] = json!("identifier");
    f["nodes"][4]["type"] = json!("signed");
    f["nodes"][4].as_object_mut().unwrap().remove("value");
    f["signature"]["parameters"] = json!([{
        "position":0, "symbol":"p", "type":"signed", "bindings":["p"]
    }]);
    f["symbols"] = json!([{
        "id":"p", "kind":"parameter", "name":"p", "scope":"caller", "mutable":false, "type":"signed"
    }]);
    f["accesses"] = json!([{"node":id,"mode":"read","symbol":"p"}]);
    f["refs"].as_array_mut().unwrap().push(json!({
        "node":id, "status":"resolved", "target":{"kind":"symbol","id":"p"}
    }));
    assert_eq!(
        outcomes(d),
        Some(vec![Outcome::Matched, Outcome::UnknownValue])
    );
}

#[test]
fn a_closed_frame_requires_local_resolution_and_a_unique_body() {
    let mut missing = sample();
    missing["unit"]["functions"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    assert_eq!(outcomes(missing), None);
    let mut duplicate = sample();
    let mut extra = duplicate["unit"]["functions"][0].clone();
    extra["id"] = json!("clone");
    duplicate["unit"]["functions"]
        .as_array_mut()
        .unwrap()
        .push(extra);
    assert_eq!(outcomes(duplicate), None);
    let mut alias = sample();
    let places = alias["unit"]["functions"][0]["places"]
        .as_array_mut()
        .unwrap();
    places.push(places[0].clone());
    assert_eq!(outcomes(alias), None);
}

#[test]
fn ambiguous_references_escapes_and_unmodeled_paths_abstain_for_the_whole_body() {
    for (path, change) in [
        ("/producer/version", json!("2")),
        ("/producer/name", json!("foreign")),
        ("/producer/namespace", json!("foreign")),
        ("/coverage/capabilities/aliasing/status", json!("unknown")),
        ("/coverage/layers/place/status", json!("unsupported")),
        ("/unit/definitions/3/scope", json!("library")),
        ("/unit/definitions/3/compilation", json!("foreign")),
        ("/unit/definitions/1/operation", json!("sample:other")),
        ("/unit/definitions/1/standard", json!(false)),
        ("/unit/types/3/key", json!("sample:other")),
        ("/unit/functions/1/refs/1/dispatch", json!("function_value")),
        ("/unit/functions/1/refs/1/status", json!("unresolved")),
        ("/unit/functions/0/refs/2/target/id", json!("alias")),
        ("/unit/functions/0/refs/3/calls_back/value", json!(true)),
        ("/unit/functions/0/refs/3/signature/result", json!("signed")),
        ("/unit/functions/0/places/1/escapes", json!(true)),
        ("/unit/functions/0/places/1/escapes", Value::Null),
        ("/unit/functions/0/places/1/root/symbol", Value::Null),
        ("/unit/functions/0/places/1/path", json!([{"deref":true}])),
        ("/unit/functions/0/accesses/1/mode", json!("write")),
        ("/unit/functions/0/cfg/edges/2/kind", json!("true")),
        ("/unit/functions/1/nodes/2/value/value", json!("2147483649")),
        ("/unit/functions/1/nodes/3/operator", json!("other")),
    ] {
        let mut d = sample();
        *d.pointer_mut(path).unwrap() = change;
        assert_eq!(outcomes(d), None, "{path}");
    }
}

#[test]
fn same_width_is_distinct_from_representability_and_category() {
    let contracts = Contracts::parse_all(&[PROFILE]).unwrap();
    let profile = contracts
        .pure_expressions("sample")
        .unwrap()
        .argument_reads
        .as_ref()
        .unwrap();
    let doc: Document = serde_json::from_value(sample()).unwrap();
    let node = &doc.unit.as_ref().unwrap().functions.as_ref().unwrap()[1].nodes[4];
    let signed = profile.scalars["sample:signed"];
    let unsigned = profile.scalars["sample:unsigned"];
    let arg = |n| Argument {
        node,
        domain: Domain::Scalar(unsigned),
        integer: Some(n),
    };
    assert_eq!(
        arg(2_147_483_647).compare(Domain::Scalar(signed)),
        Outcome::Matched
    );
    assert_eq!(
        arg(2_147_483_648).compare(Domain::Scalar(signed)),
        Outcome::Unrepresentable
    );
    let wide = profile.scalars["sample:wide"];
    assert_eq!(arg(1).compare(Domain::Scalar(wide)), Outcome::Incompatible);
    let large = Argument {
        node,
        domain: Domain::Scalar(wide),
        integer: Some(1_i128 << 63),
    };
    assert_eq!(
        large.compare(Domain::Scalar(profile.scalars["sample:float"])),
        Outcome::Incompatible
    );
    let target = Scalar {
        kind: TypeKind::Integer,
        signed: Some(true),
        ..wide
    };
    assert_eq!(
        large.compare(Domain::Scalar(target)),
        Outcome::Unrepresentable
    );
}

#[test]
fn the_same_reader_has_no_shared_argument_or_position() {
    let mut d = unsigned_first();
    let unit = &mut d["unit"];
    let mut def = unit["definitions"][2].clone();
    def["id"] = json!("another");
    def["stable_identity"] = json!("another");
    unit["definitions"].as_array_mut().unwrap().push(def);

    // Node IDs are local to a body and deliberately overlap.
    let mut second = unit["functions"][1].clone();
    second["definition"] = json!("another");
    second["id"] = json!("another-body");
    second["nodes"][2]["value"]["value"] = json!("0");
    unit["functions"].as_array_mut().unwrap().push(second);
    let doc: Document = serde_json::from_value(d).unwrap();
    let contracts = Contracts::parse_all(&[PROFILE]).unwrap();
    let tables = Tables::with_contracts(doc.unit.as_ref().unwrap(), &contracts).unwrap();
    let mut query = Query::new(&doc, &tables).unwrap();
    let first = tables.function("caller").unwrap();
    let before = query.inspect(first).unwrap();
    let after = query.inspect(tables.function("another").unwrap()).unwrap();
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].outcome, Outcome::Unrepresentable);
    assert_eq!(after.len(), 2);
    assert!(after.iter().all(|r| r.outcome == Outcome::Matched));
    assert_eq!(before[0].position, after[0].position);
    assert_ne!(before[0].caller, after[0].caller);
    assert_eq!(before[0].reader, after[0].reader);
    assert_eq!(before, query.inspect(first).unwrap());
}

#[test]
fn ambiguous_bodies_and_a_contradictory_second_read_hide_the_whole_result() {
    let mut d = sample();
    d["unit"]["functions"][1]["id"] = json!("body-reader");
    assert_eq!(outcomes(d), None);
    let mut d = sample();
    d["unit"]["functions"][0]["refs"][3]["instance_arguments"] = json!(["signed"]);
    assert_eq!(outcomes(d), None);
    let mut d = sample();
    d["unit"]["types"][2]["normalized"] = json!("unsigned");
    assert_eq!(outcomes(d), None);
}

#[test]
fn contracts_are_opt_in_and_reject_ambiguous_scalar_or_operation_roles() {
    let (plain, _) = PROFILE
        .split_once("[pure_expressions.argument_reads]")
        .unwrap();
    let contracts = Contracts::parse_all(&[plain]).unwrap();
    let doc: Document = serde_json::from_value(sample()).unwrap();
    let tables = Tables::with_contracts(doc.unit.as_ref().unwrap(), &contracts).unwrap();
    assert!(Query::new(&doc, &tables).is_none());
    for (old, invalid) in [
        ("namespace = \"sample\"", "namespace = \"other\""),
        ("sample:advance", "other:advance"),
        ("sample:advance", "sample:cursor-type"),
        ("operators = [\"neg\"]", "operators = []"),
        ("bits = 32", "bits = 128"),
        ("signed = false", "signed = false, pointer_sized = true"),
        ("signed = true", "pointer_sized = false"),
        ("kind = \"float\"", "kind = \"record\""),
        ("pointer_width = 64", "pointer_width = 16"),
        ("caller = [\"marked\"]", "caller = [\"marked\", \"marked\"]"),
        ("\"sample:wide\" = {", "\"sample:missing\" = {"),
    ] {
        let source = PROFILE.replacen(old, invalid, 1);
        assert_ne!(source, PROFILE);
        assert!(Contracts::parse_all(&[&source]).is_err(), "{invalid}");
    }
}

#[test]
fn two_invocations_in_one_block_are_outside_the_direct_shape() {
    let mut doc: Document = serde_json::from_value(sample()).unwrap();
    let f = &mut doc.unit.as_mut().unwrap().functions.as_mut().unwrap()[1];
    let mut added = Vec::new();
    for (index, id, start, end) in [
        (0, "name", 177, 181),
        (1, "arg", 182, 183),
        (5, "call", 177, 184),
    ] {
        let mut n = f.nodes[index].clone();
        n.id = id.into();
        let span = n.span.as_mut().unwrap();
        span.start = start;
        span.end = end;
        added.push(n);
    }
    added[2].children = vec!["name".into(), "arg".into()];
    f.nodes[6].children.insert(0, "call".into());
    f.nodes.extend(added);
    for (index, id) in [(0, "name"), (1, "call")] {
        let mut reference = f.refs[index].clone();
        reference.node = id.into();
        f.refs.push(reference);
    }
    let entry = &mut f.cfg.edges[0];
    entry.source = "call".into();
    let edges = [("entry", "name"), ("name", "arg"), ("arg", "call")].map(|(from, to)| {
        let mut edge = entry.clone();
        edge.id = format!("earlier-{to}");
        edge.source = from.into();
        edge.target = to.into();
        edge
    });
    f.cfg.edges.extend(edges);
    assert!(inspect(&doc).is_none());
}

#[test]
fn only_finite_decoded_floats_in_the_registered_width_are_arguments() {
    let mut d = sample();
    d["unit"]["types"].as_array_mut().unwrap().push(json!({
        "id":"floating", "kind":"float", "bits":64, "key":"sample:float", "spelling":"floating"
    }));
    let operand = &mut d["unit"]["functions"][1]["nodes"][4];
    operand["type"] = json!("floating");
    operand["value"] = json!({"kind":"float","value":"1.5"});
    assert_eq!(
        outcomes(d.clone()),
        Some(vec![Outcome::Matched, Outcome::Incompatible])
    );
    d["unit"]["functions"][1]["nodes"][4]["value"]["value"] = json!("NaN");
    assert_eq!(outcomes(d), None);
}
