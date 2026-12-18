//! The raw producer captures used by the small transfer-function tests.
//! The conformance suite separately pairs complete captures with native programs.
use crate::runtime_bounds::contracts::{Contracts, ScalarProfile};

pub fn contract() -> toml::Table {
    toml::from_str(include_str!(
        "../../crates/rstyle-core/src/runtime_bounds/contracts/go.toml"
    ))
    .unwrap()
}

pub fn scalars() -> &'static ScalarProfile {
    Contracts::embedded().scalar("go").unwrap()
}

pub const CLOSURE_FRAMES: &str = include_str!("go/testdata/closure-frames-go.cpg.json");
pub const FLOW: &[u8] = include_bytes!("go/testdata/go-flow.cpg.json.zst");
pub const FRAMES: &str = include_str!("go/testdata/frames-go.cpg.json");
pub const METADATA: &[u8] = include_bytes!("go/testdata/go-metadata.cpg.json.zst");
pub const METHODS: &str = include_str!("go/testdata/methods-go.cpg.json");
pub const NUMERIC_RECORDS: &str = include_str!("go/testdata/go-numeric-records.cpg.json");
pub const SCALARS: &str = include_str!("go/testdata/scalars-go.cpg.json");
pub const STORAGE: &[u8] = include_bytes!("go/testdata/go-storage.cpg.json.zst");
pub const UNSAFE_MEMORY: &str = include_str!("go/testdata/unsafe-memory-go.cpg.json");
pub const VALUES: &[u8] = include_bytes!("go/testdata/go-values.cpg.json.zst");
