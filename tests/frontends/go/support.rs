//! Extract facts at the final return operand, after all preceding writes.
use rstyle_core::cpg::{bounds::ExactValue, layout, model::NodeKind, records};
use serde_json::Value;
use std::collections::BTreeMap;

pub type Returns = BTreeMap<String, Option<ExactValue>>;

pub fn capture(bytes: &[u8], source: &str) -> Value {
    let raw = zstd::decode_all(bytes).unwrap();
    let doc: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(doc["unit"]["files"][0]["content"], source);
    doc
}

pub fn returns(raw: Value) -> Returns {
    let doc = layout::bundle(vec![raw]).unwrap();
    let demand = records::Demand {
        values: true,
        ..Default::default()
    };
    let records = records::records(&doc, demand).unwrap();
    let functions = doc.unit.unwrap().functions.unwrap();
    assert_eq!(records.len(), functions.len());
    let mut results = BTreeMap::new();
    for (record, function) in records.into_iter().zip(functions) {
        assert_eq!(record.name, function.name);
        let last = function
            .nodes
            .iter()
            .filter(|node| node.kind == NodeKind::Return)
            .max_by_key(|node| node.span.as_ref().unwrap().start);
        if let Some(ret) = last {
            assert_eq!(ret.children.len(), 1);
            let value = record.exact_values.unwrap().get(&ret.children[0]).cloned();
            assert!(results.insert(record.name, value).is_none());
        }
    }
    results
}

pub fn integer(n: i64) -> Option<ExactValue> {
    Some(ExactValue::Integer(n.to_string()))
}
