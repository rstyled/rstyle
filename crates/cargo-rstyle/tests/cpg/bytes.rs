use super::*;

fn binary_payload(body: &Value) -> Option<&Value> {
    let literal = body["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["kind"] == "literal")
        .unwrap();
    assert_eq!(literal["value"], json!({"kind":"string"}));
    let id = literal["id"].as_str().unwrap();
    body["extensions"]["rust:node-observations"][id].get("binary_literal")
}

fn boundary_examples() -> String {
    let prefix = "a".repeat(4095);
    format!(
        r#"
pub fn raw_fit() -> &'static [u8] {{ b"{prefix}b" }}
pub fn raw_over() -> &'static [u8] {{ b"{prefix}bc" }}
pub fn cstr_fit() -> &'static core::ffi::CStr {{ c"{prefix}" }}
pub fn cstr_over() -> &'static core::ffi::CStr {{ c"{prefix}b" }}
"#
    )
}

#[test]
fn binary_literals_retain_invalid_utf8_and_exactly_one_terminator() {
    let examples = r##"pub fn raw() -> &'static [u8] { b"a\xff\0" }
pub fn cstr() -> &'static core::ffi::CStr { c"\t\xff" }
pub fn raw_cstr() -> &'static core::ffi::CStr { cr"é\n" }
pub fn unicode() -> &'static str { "é" }
"##;
    let dir = one_crate(&format!("{examples}{}", boundary_examples()));
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    let prefix = "61".repeat(4095);
    let bytes = format!("{prefix}62");
    let terminated = format!("{prefix}00");
    for documents in [parsed(&captured), parsed(&emitted)] {
        for (name, hex) in [
            ("raw", "61ff00"),
            ("cstr", "09ff00"),
            ("raw_cstr", "c3a95c6e00"),
            ("raw_fit", bytes.as_str()),
            ("cstr_fit", terminated.as_str()),
        ] {
            assert_eq!(
                binary_payload(function(&documents, name)),
                Some(&json!({"kind":"string","bytes":hex}))
            );
        }
        // A C literal's implicit NUL counts toward the same byte budget.
        for name in ["raw_over", "cstr_over"] {
            assert!(
                binary_payload(function(&documents, name)).is_none(),
                "{name}"
            );
        }
        let text = function(&documents, "unicode");
        assert!(text["extensions"]["rust:node-observations"].is_null());
    }
}
