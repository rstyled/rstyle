//! A cast between an unsigned integer and a thin raw pointer keeps the pointer's number.
use serde::Deserialize;
use std::collections::BTreeSet;

/// An integer cast to a raw pointer of one of the `pointees` is that pointer's address, once
/// the integer is converted to the target's pointer width. A cast of such a pointer to an
/// integer gives its address, converted to the destination like an integer. The casts run no
/// code. Only the number is kept: nothing says the pointer is valid, aligned, dereferenceable,
/// points to an object or carries provenance.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddressTransfer {
    /// The pointer type's mode for an unchecked pointer.
    pub mode: String,
    /// Sized integer pointees. A pointer to one has no metadata, so it is its address alone.
    pub pointees: BTreeSet<String>,
    /// The target pointer widths, in bits, for which pointers are plain integers of that width.
    pub pointer_widths: BTreeSet<u32>,
}

impl AddressTransfer {
    pub(super) fn validate(&self, profile: &super::PureExpressions) -> Result<(), String> {
        if self.mode.trim().is_empty()
            || self.pointees.is_empty()
            || self.pointer_widths.is_empty()
            || !profile.casts.contains("integer_to_integer")
        {
            return Err(
                "An address transfer requires a mode, pointees, pointer widths and integer conversions"
                    .into(),
            );
        }
        if let Some(key) = self
            .pointees
            .iter()
            .find(|key| !profile.types.contains(*key))
        {
            return Err(format!(
                "Address transfer pointee {key} is not an evaluated type"
            ));
        }
        match self
            .pointer_widths
            .iter()
            .find(|w| !matches!(w, 16 | 32 | 64))
        {
            Some(width) => Err(format!(
                "Unsupported address transfer pointer width {width}"
            )),
            None => Ok(()),
        }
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
types = ["example:byte", "example:word"]
operators = []
casts = ["integer_to_integer"]
[pure_expressions.address_transfer]
mode = "raw"
pointees = ["example:byte"]
pointer_widths = [32, 64]
"#;

    fn reason(text: &str) -> String {
        Contracts::parse_all(&[text]).unwrap_err()
    }

    #[test]
    fn an_address_transfer_needs_every_role_and_the_integer_conversion() {
        assert!(Contracts::parse_all(&[DECLARATIONS]).is_ok());
        for incomplete in [
            DECLARATIONS.replace("mode = \"raw\"", "mode = \" \""),
            DECLARATIONS.replace("pointees = [\"example:byte\"]", "pointees = []"),
            DECLARATIONS.replace("[32, 64]", "[]"),
            DECLARATIONS.replace("casts = [\"integer_to_integer\"]", "casts = []"),
        ] {
            assert!(
                reason(&incomplete).contains("requires a mode"),
                "{incomplete}"
            );
        }
        let missing = DECLARATIONS.replace("mode = \"raw\"\n", "");
        assert!(reason(&missing).contains("mode"));
        let extra = DECLARATIONS.replace("mode = \"raw\"", "mode = \"raw\"\nprovenance = true");
        assert!(reason(&extra).contains("provenance"));
    }

    #[test]
    fn pointees_and_widths_are_checked_against_the_profile_and_the_target_model() {
        let unknown = DECLARATIONS.replace(
            "pointees = [\"example:byte\"]",
            "pointees = [\"example:cell\"]",
        );
        assert!(reason(&unknown).contains("example:cell"));
        for width in ["8", "128", "0"] {
            let odd = DECLARATIONS.replace("[32, 64]", &format!("[32, {width}]"));
            assert!(reason(&odd).contains(&format!("width {width}")), "{width}");
        }
    }
}
