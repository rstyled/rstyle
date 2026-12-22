use super::{fixture, verify};
use serde_json::{Value, json};

fn discard_last() -> Value {
    let mut doc = fixture(false);
    let f = &mut doc["unit"]["functions"][1];
    wildcard_tree(f["nodes"].as_array_mut().unwrap());
    let removed = ["other-base", "write-index", "q", "v", "other"];
    for group in ["accesses", "refs", "places", "symbols"] {
        f[group]
            .as_array_mut()
            .unwrap()
            .retain(|row| !row["node"].as_str().is_some_and(|id| removed.contains(&id)));
    }
    let edges = f["cfg"]["edges"].as_array_mut().unwrap();
    edges.retain(|edge| edge["source"] != "other-base" && edge["source"] != "write-index");
    let edge = edges.iter_mut().find(|e| e["source"] == "part").unwrap();
    edge["target"] = json!("other");
    let data = &mut f["extensions"]["example:node-data"]["assignment"];
    data["transfers"][1] = json!({"input":"second","discard":"other"});
    doc
}

fn wildcard_tree(nodes: &mut Vec<Value>) {
    let absent = ["q", "v", "set-q", "last-step", "other-base", "write-index"];
    nodes.retain(|n| !absent.contains(&n["id"].as_str().unwrap()));
    for n in nodes {
        match n["id"].as_str().unwrap() {
            "other" => {
                n["kind"] = json!("pattern_wildcard");
                n["original_kind"] = json!("pattern_wildcard");
                n["children"] = json!([]);
            }
            "read-index" => n["value"]["value"] = json!("0"),
            "assignment" => n["children"] = json!(["targets", "values", "lower", "first-step"]),
            "lower" => n["children"] = json!(["p"]),
            _ => {}
        }
    }
}

#[test]
fn discarded_component_executes_its_marker_without_an_extra_store() {
    verify(discard_last(), true, true, Some(3));
    let mut doc = discard_last();
    let f = &mut doc["unit"]["functions"][1];
    let links = &mut f["extensions"]["example:node-data"]["assignment"]["transfers"];
    links[1]["input"] = json!("rhs");
    verify(doc, true, true, None);
}

#[test]
fn offset_and_product_must_have_exact_declarations_and_unsigned_indices() {
    for (path, bad) in [
        ("/symbols/0/mutable", json!(false)),
        ("/nodes/1/children", json!(["store", "read"])),
        ("/nodes/17/kind", json!("block")),
        ("/nodes/20/kind", json!("local_declaration")),
        ("/nodes/15/type", json!("scalar")),
        ("/nodes/19/kind", json!("operator")),
        ("/nodes/2/children", json!(["binding"])),
        ("/nodes/4/type", json!("pair")),
        ("/nodes/5/type", json!("index")),
    ] {
        let mut doc = fixture(false);
        *doc["unit"]["functions"][1].pointer_mut(path).unwrap() = bad;
        verify(doc, true, true, None);
    }
}

#[test]
fn a_later_target_needs_its_own_index_access_and_write_place() {
    for malformed in [false, true] {
        let mut doc = fixture(false);
        let f = &mut doc["unit"]["functions"][1];
        f["places"]
            .as_array_mut()
            .unwrap()
            .retain(|p| p["node"] != "other");
        if malformed {
            f["accesses"]
                .as_array_mut()
                .unwrap()
                .retain(|a| a["node"] != "other");
            let nodes = f["nodes"].as_array_mut().unwrap();
            let other = nodes.iter_mut().find(|n| n["id"] == "other").unwrap();
            other["kind"] = json!("block");
        }
        verify(doc, true, true, None);
    }
}

#[test]
fn a_new_offset_must_be_in_bounds_only_when_the_next_store_uses_it() {
    for (reverse, expected) in [(false, None), (true, Some(2))] {
        let mut doc = fixture(reverse);
        let nodes = doc["unit"]["functions"][1]["nodes"].as_array_mut().unwrap();
        let next = nodes.iter_mut().find(|n| n["id"] == "next").unwrap();
        next["value"]["value"] = json!("2");
        verify(doc, true, true, expected);
    }
}

#[test]
fn uniform_tuple_storage_does_not_authorize_indexed_transfers() {
    let mut doc = fixture(false);
    verify(doc.clone(), true, true, Some(5));
    let unit = &mut doc["unit"];
    let types = unit["types"].as_array_mut().unwrap();
    let product = types.iter_mut().find(|t| t["id"] == "product").unwrap();
    *product = json!({
        "id":"product","kind":"tuple","spelling":"pair","items":["scalar","scalar"]
    });
    let nodes = unit["functions"][1]["nodes"].as_array_mut().unwrap();
    let initial = nodes.iter_mut().find(|n| n["id"] == "initial").unwrap();
    initial["kind"] = json!("tuple");
    initial["original_kind"] = json!("tuple");
    verify(doc, true, true, None);
}
