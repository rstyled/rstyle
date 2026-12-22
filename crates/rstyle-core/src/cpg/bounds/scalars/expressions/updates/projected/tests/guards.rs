use super::fixtures::{
    Form::{Array, Tuple},
    document, node,
};
use super::{check, evaluate, indexed, projected_profile, verify};
use serde_json::json;

#[test]
fn no_partial_or_implicitly_converted_initializer_can_seed_a_write() {
    for (path, bad) in [
        ("/nodes/1/type", json!("index")),
        ("/nodes/2/children", json!(["binding"])),
        ("/nodes/2/type", json!("scalar")),
        ("/nodes/5/type", json!("index")),
        ("/nodes/5/provenance/origin", json!("analysis")),
        ("/nodes/7/children", json!([])),
        ("/nodes/8/children", json!(["part"])),
    ] {
        let mut doc = document(Array, 0);
        *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = bad;
        check(doc, true, None);
    }
    let mut doc = document(Array, 0);
    doc["unit"]["functions"][1]["refs"]
        .as_array_mut()
        .unwrap()
        .pop()
        .unwrap();
    check(doc, true, None);
}

#[test]
fn a_whole_initializer_cannot_also_select_one_slot() {
    for (field, value) in [("member", json!("0")), ("member_index", json!(0))] {
        let mut doc = document(Tuple, 0);
        doc["unit"]["functions"][1]["nodes"][4][field] = value;
        check(doc, true, None);
    }
}

#[test]
fn final_load_requires_the_original_aggregate_shape_and_a_numeric_slot() {
    let mut tuple = document(Tuple, 0);
    tuple["unit"]["functions"][1]["nodes"][13]["member"] = json!("1");
    check(tuple, true, None);

    let mut array = document(Array, 0);
    array["unit"]["functions"][1]["nodes"][13]["kind"] = json!("field_access");
    check(array, true, None);
    let mut doc = document(Array, 0);
    doc["unit"]["types"].as_array_mut().unwrap().push(json!({
        "id":"flag","kind":"bool","spelling":"flag","key":"example:flag"
    }));
    let read = &mut doc["unit"]["functions"][1]["nodes"][15];
    read["type"] = json!("flag");
    read["value"] = json!({"kind":"bool","value":"false"});
    let mut roles = projected_profile(true, false);
    roles.types.insert("example:flag".into());
    evaluate(doc, roles, None);
}

#[test]
fn an_offset_is_a_separate_unsigned_local_with_a_complete_initializer() {
    let mut doc = indexed::example(0);
    let types = doc["unit"]["types"].as_array_mut().unwrap();
    let index = types.iter_mut().find(|t| t["id"] == "index").unwrap();
    index["signed"] = json!(true);
    verify(doc, true, true, None);
    for (path, bad) in [
        ("/accesses/1/node", json!("unrecorded")),
        ("/nodes/17/children", json!(["offset"])),
    ] {
        let mut doc = indexed::example(0);
        *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = bad;
        verify(doc, true, true, None);
    }
}

#[test]
fn interleaved_declarations_cannot_change_the_offset_scope() {
    let mut doc = indexed::example(0);
    let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
    let children = nodes[1]["children"].as_array_mut().unwrap();
    children.insert(1, json!("item"));
    nodes.push(node("item", "item_declaration", None, &[]));
    verify(doc, true, true, None);
}
