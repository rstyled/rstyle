//! The bytes of fixed-layout values: initialized, uninitialized or carrying an address.
use serde::Deserialize;

/// An opt-in language layout. Each integer of `bits` bits is `bits / 8` initialized bytes, any
/// pattern of which is a value; a pointer-sized one has the target's pointer width. A `bool`
/// and a `char` have the width of their reinterpretation domain, and only its words are
/// values. A fixed array has its elements' bytes in order, with no padding. `wrapper` has the
/// layout of its single type argument but may hold any bytes, including uninitialized ones.
/// A reference of `reference_mode` to one of those primitives is one pointer of the target's
/// width, every byte initialized and part of an address. Reading any of these primitive types
/// from an uninitialized byte is undefined. The target data layout is a `-`-separated list
/// that states its byte order with exactly one of the two tokens.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ByteStates {
    /// The type key of the wrapper.
    pub wrapper: String,
    /// The wrapper's associated function returning only uninitialized bytes.
    pub uninit: String,
    /// The wrapper's associated function returning only zero bytes.
    pub zeroed: String,
    /// The wrapper's associated function holding the bytes of its argument.
    pub new: String,
    /// The wrapper's method that reads its bytes as the type argument.
    pub assume_init: String,
    pub reference_mode: String,
    pub little_endian: String,
    pub big_endian: String,
}

impl ByteStates {
    pub(super) fn validate(&self, profile: &super::PureExpressions) -> Result<(), String> {
        let names = [
            &self.wrapper,
            &self.uninit,
            &self.zeroed,
            &self.new,
            &self.assume_init,
            &self.reference_mode,
            &self.little_endian,
            &self.big_endian,
        ];
        if names.iter().any(|name| name.trim().is_empty()) {
            return Err("Byte states require every role".into());
        }
        let operations: std::collections::BTreeSet<_> =
            names[1..5].iter().chain(&names[6..]).collect();
        if operations.len() != 6 || names[6].contains('-') || names[7].contains('-') {
            return Err(
                "Byte state operations and byte order tokens must be distinct, single tokens"
                    .into(),
            );
        }
        if profile.reinterpretation.is_none() {
            return Err("Byte states need the reinterpretation".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::Contracts;

    const DECLARATIONS: &str = r#"
schema = "rstyle.library-contracts/1"
namespace = "example"
[pure_expressions]
producer = { name = "frontend", versions = ["1"] }
types = ["example:byte"]
operators = []
casts = []
[pure_expressions.reinterpretation]
operation = "example:convert"
identity = "standard.convert"
[pure_expressions.reinterpretation.domains]
"example:byte" = { kind = "integer", bits = 8, ranges = [[0,255]] }
[pure_expressions.byte_states]
wrapper = "example:cell"
uninit = "example:cell.empty"
zeroed = "example:cell.zero"
new = "example:cell.of"
assume_init = "example:cell.read"
reference_mode = "shared"
little_endian = "l"
big_endian = "b"
"#;

    #[test]
    fn byte_states_need_distinct_roles_and_the_reinterpretation() {
        assert!(Contracts::parse_all(&[DECLARATIONS]).is_ok());
        for (from, to) in [
            ("example:cell.zero", "example:cell.empty"),
            ("\"b\"", "\"l\""),
            ("\"b\"", "\"b-e\""),
            ("example:cell.of", " "),
        ] {
            let broken = DECLARATIONS.replace(from, to);
            let reason = Contracts::parse_all(&[&broken]).unwrap_err();
            assert!(reason.contains("Byte state"), "{from}: {reason}");
        }
        let alone: String = DECLARATIONS
            .lines()
            .filter(|line| !line.contains("reinterpretation") && !line.contains("ranges"))
            .filter(|line| !line.contains("example:convert") && !line.contains("standard."))
            .collect::<Vec<_>>()
            .join("\n");
        let reason = Contracts::parse_all(&[&alone]).unwrap_err();
        assert!(reason.contains("need the reinterpretation"), "{reason}");
        let unknown = DECLARATIONS.replace("big_endian", "middle_endian");
        assert!(Contracts::parse_all(&[&unknown]).is_err());
    }
}
