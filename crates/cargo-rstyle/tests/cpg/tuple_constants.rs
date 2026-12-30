//! The declaration table stores boolean tuple constants in field order.
use super::{Value, captured_and_emitted, function, json, one_crate, parsed};

const PATTERNS: &str = r#"
const FLAGS: [bool; 4] = [true, false, false, true];
pub fn flags(value: [bool; 4]) -> bool { matches!(value, FLAGS) }
const TWO: (bool, bool) = (true, false);
const THREE: (bool, bool, bool) = (false, true, true);
const MIXED: (bool, u8) = (true, 1);
pub fn pair(value: (bool, bool)) -> bool { matches!(value, TWO) }
pub fn triple(value: (bool, bool, bool)) -> bool { matches!(value, THREE) }
pub fn mixed(value: (bool, u8)) -> bool { matches!(value, MIXED) }
"#;

fn declaration<'a>(documents: &'a [Value], name: &str) -> Option<&'a Value> {
    let body = function(documents, name);
    let pattern = body["nodes"]
        .as_array()?
        .iter()
        .find(|n| n["kind"] == "pattern_literal")
        .unwrap();
    let reference = body["refs"]
        .as_array()?
        .iter()
        .find(|r| r["node"] == pattern["id"])
        .unwrap();
    assert_eq!(reference["target"]["kind"], "definition");
    documents
        .iter()
        .flat_map(|d| d["unit"]["values"].as_array().unwrap())
        .find(|row| {
            row["definition"] == reference["target"]["id"] && row["type"] == pattern["type"]
        })
}

#[test]
fn flat_boolean_tuples_and_arrays_keep_declaration_order() {
    let dir = one_crate(PATTERNS);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        let yes = json!({"kind":"bool","value":"true"});
        let no = json!({"kind":"bool","value":"false"});
        assert_eq!(
            declaration(&documents, "pair").unwrap()["value"],
            json!({"kind":"tuple","items":[yes,no]})
        );
        assert_eq!(
            declaration(&documents, "triple").unwrap()["value"],
            json!({"kind":"tuple","items":[no,yes,yes]})
        );
        assert_eq!(
            declaration(&documents, "flags").unwrap()["value"],
            json!({"kind":"array","items":[yes,no,no,yes]})
        );
        assert!(declaration(&documents, "mixed").is_none());
    }
}
