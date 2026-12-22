//! A bit-preserving conversion with explicit domains for its primitive types.
use crate::cpg::model::TypeKind;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reinterpretation {
    pub operation: String,
    pub identity: String,
    pub domains: BTreeMap<String, BitDomain>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BitDomain {
    pub kind: TypeKind,
    pub bits: u32,
    /// Disjoint inclusive intervals in increasing order.
    pub ranges: Vec<[u64; 2]>,
}

impl Reinterpretation {
    pub(super) fn validate(&self, profile: &super::PureExpressions) -> Result<(), String> {
        if self.operation.is_empty() || self.identity.is_empty() || self.domains.is_empty() {
            return Err("A reinterpretation requires an operation, identity and domains".into());
        }
        for (key, domain) in &self.domains {
            if !profile.types.contains(key) || !domain.well_formed() {
                return Err(format!("Invalid representation domain for {key}"));
            }
        }
        Ok(())
    }
}

impl BitDomain {
    fn well_formed(&self) -> bool {
        if !matches!(self.bits, 8 | 16 | 32 | 64) || self.ranges.is_empty() {
            return false;
        }
        let limit = u64::MAX >> (64 - self.bits);
        let ordered = self.ranges.windows(2).all(|pair| pair[0][1] < pair[1][0]);
        let bounded = self.ranges.iter().all(|&[lo, hi]| lo <= hi && hi <= limit);
        match self.kind {
            TypeKind::Integer => self.ranges == [[0, limit]],
            TypeKind::Bool | TypeKind::Char => ordered && bounded,
            _ => false,
        }
    }

    pub fn contains(&self, word: u64) -> bool {
        self.ranges
            .iter()
            .any(|&[lo, hi]| (lo..=hi).contains(&word))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Contracts;

    #[test]
    fn a_bit_conversion_needs_its_operation_identity_and_at_least_one_domain() {
        let declarations = r#"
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
"#;
        assert!(Contracts::parse_all(&[declarations]).is_ok());
        for incomplete in [
            declarations.replace("example:convert", ""),
            declarations.replace("standard.convert", ""),
            declarations
                .lines()
                .filter(|line| !line.contains("ranges"))
                .collect::<Vec<_>>()
                .join("\n"),
        ] {
            let reason = Contracts::parse_all(&[&incomplete]).unwrap_err();
            assert!(
                reason.contains("operation, identity and domains"),
                "{reason}"
            );
        }
    }
}
