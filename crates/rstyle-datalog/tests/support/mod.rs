use std::fs;
use std::path::{Path, PathBuf};

const DIRECTORIES: [(&str, usize); 4] = [
    ("../rstyle-core/src/cpg/testdata", 46),
    ("../rstyle-core/tests/testdata", 3),
    ("../../tests/frontends/go/testdata", 13),
    ("tests/data", 3),
];

pub fn fixtures() -> impl Iterator<Item = PathBuf> {
    DIRECTORIES.into_iter().flat_map(|(dir, minimum)| {
        let mut paths: Vec<_> = fixtures_in(dir).collect();
        assert!(paths.len() >= minimum, "missing fixtures in {dir}");
        paths.sort();
        paths
    })
}

fn fixtures_in(dir: &str) -> impl Iterator<Item = PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    fs::read_dir(root.join(dir))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| is_document(path))
}

fn is_document(path: &Path) -> bool {
    let name = path.to_string_lossy();
    name.ends_with(".cpg.json") || name.ends_with(".cpg.json.zst")
}
