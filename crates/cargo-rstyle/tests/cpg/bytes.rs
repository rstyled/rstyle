use super::*;

#[test]
fn binary_literals_retain_invalid_utf8_and_exactly_one_terminator() {
    let dir = one_crate(
        r##"pub fn raw() -> &'static [u8] { b"a\xff\0" }
pub fn cstr() -> &'static core::ffi::CStr { c"\t\xff" }
pub fn raw_cstr() -> &'static core::ffi::CStr { cr"é\n" }
pub fn unicode() -> &'static str { "é" }
"##,
    );
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        for (name, hex) in [
            ("raw", "61ff00"),
            ("cstr", "09ff00"),
            ("raw_cstr", "c3a95c6e00"),
        ] {
            let body = function(&documents, name);
            let literal = body["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|node| node["kind"] == "literal")
                .unwrap();
            let bytes = &body["extensions"]["rust:node-observations"];
            assert_eq!(
                bytes[literal["id"].as_str().unwrap()]["binary_literal"],
                json!({"kind":"string","bytes":hex})
            );
        }
        let text = function(&documents, "unicode");
        assert!(text["extensions"]["rust:node-observations"].is_null());
    }
}
