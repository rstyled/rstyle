//! Datafox evaluation engine over emitted Rstyle CPG facts + demand-driven stdlib.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use datafox::{
    Clause, DatafoxClient, DatafoxConfig, DatafoxEnvironment, Derived, FactStore, InMemoryStorage,
    Layered, Program, Query, Term, Value,
};
use rstyle_core::cpg::model::Document;
use rstyle_core::cpg::store::{self, MANIFEST_SCHEMA, Objects};
use serde::Serialize;

use crate::emit::{
    BASE_SCHEMA, EmitLayers, EmittedFacts, emit_documents_with_layers, emit_records_with_layers,
};
use crate::emit_flow::FLOW_SCHEMA;
use crate::stdlib::{STDLIB_DL, STDLIB_SCHEMA};

const MAX_QUERY_NESTING: usize = 64;

/// Per-candidate work limit for selective CFG path validation.
pub const DEFAULT_PATH_BUDGET: NonZeroUsize = NonZeroUsize::new(4096).unwrap();

/// Maximum incomparable guard sets retained per origin or effect by default.
pub const DEFAULT_SUMMARY_ALTERNATIVES: NonZeroUsize = NonZeroUsize::new(128).unwrap();

/// Serializable value bound to a query variable.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(untagged)]
pub enum Cell {
    Str(String),
    Int(i64),
}

impl std::fmt::Display for Cell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Str(s) => f.write_str(s),
            Self::Int(n) => write!(f, "{n}"),
        }
    }
}

/// Answer table for one Datalog query.
#[derive(Debug, Clone, Serialize)]
pub struct QueryTable {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    pub elapsed_ms: f64,
}

/// Result of running a Datalog program (one or more queries) over a CPG store.
#[derive(Debug, Clone, Serialize)]
pub struct RunReport {
    pub tables: Vec<QueryTable>,
    pub total_eval_ms: f64,
    /// Owners that exceeded the alternative budget before any user projection.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub widened_functions: Vec<String>,
}

/// Loaded CPG fact store with pre-parsed stdlib and shared datafox planning cache.
pub struct CpgEngine {
    path_budget: NonZeroUsize,
    summary_alternatives: NonZeroUsize,
    layers: EmitLayers,
    storage: InMemoryStorage,
    counts: BTreeMap<String, usize>,
    fn_files: HashMap<String, String>,
    total_facts: usize,
    documents_loaded: usize,
    packs_loaded: usize,
    functions_loaded: usize,
    load_elapsed: Duration,
    stdlib: Program,
    stdlib_relations: BTreeSet<String>,
    env: DatafoxEnvironment,
}

impl CpgEngine {
    /// Bound work per path candidate. Exhaustion yields unknown/path_budget for that pair.
    #[must_use]
    pub fn with_path_budget(mut self, budget: NonZeroUsize) -> Self {
        self.path_budget = budget;
        self
    }

    /// Set the per-fact guard budget for all queries on this engine, including strict queries.
    /// Defaults to [`DEFAULT_SUMMARY_ALTERNATIVES`]. Larger limits can increase time and memory use.
    #[must_use]
    pub fn with_summary_alternatives(mut self, limit: NonZeroUsize) -> Self {
        self.summary_alternatives = limit;
        self
    }

    /// Builds a query engine from already-parsed CPG documents, emitting all fact layers.
    pub fn from_documents(documents: &[Document]) -> Result<Self, String> {
        Self::from_documents_with_layers(documents, EmitLayers::all())
    }

    /// Builds a query engine from already-parsed CPG documents, emitting only `layers`.
    pub fn from_documents_with_layers(
        documents: &[Document],
        layers: EmitLayers,
    ) -> Result<Self, String> {
        let started = Instant::now();
        let emitted: EmittedFacts = emit_documents_with_layers(documents, layers)?;
        Self::from_emitted(started, emitted, layers, false)
    }

    fn from_emitted(
        started: Instant,
        emitted: EmittedFacts,
        layers: EmitLayers,
        from_store: bool,
    ) -> Result<Self, String> {
        let storage = InMemoryStorage::from_numbered(emitted.numbered);
        let stdlib = datafox::parse_program(STDLIB_DL).expect("built-in stdlib parses");
        let stdlib_relations: BTreeSet<String> = stdlib
            .defined()
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
        Ok(Self {
            path_budget: DEFAULT_PATH_BUDGET,
            summary_alternatives: DEFAULT_SUMMARY_ALTERNATIVES,
            layers,
            storage,
            counts: emitted.counts,
            fn_files: emitted.fn_files,
            total_facts: emitted.total_facts,
            documents_loaded: if from_store {
                0
            } else {
                emitted.documents_loaded
            },
            packs_loaded: if from_store {
                emitted.documents_loaded
            } else {
                0
            },
            functions_loaded: emitted.functions_loaded,
            load_elapsed: started.elapsed(),
            stdlib,
            stdlib_relations,
            env: DatafoxEnvironment::new(),
        })
    }

    /// Loads one or more `.cpg.json` / `.cpg.json.zst` files (or directories) with all layers.
    pub fn from_paths<P: AsRef<Path>>(paths: &[P]) -> Result<Self, String> {
        Self::from_paths_with_layers(paths, EmitLayers::all())
    }

    /// Loads CPG documents from `paths`, deriving and emitting only the layers needed by `source`.
    pub fn from_paths_for_query<P: AsRef<Path>>(paths: &[P], source: &str) -> Result<Self, String> {
        Self::from_paths_for_queries(paths, &[source])
    }

    /// Loads CPG documents once, emitting every layer referenced by the query sources.
    pub fn from_paths_for_queries<P: AsRef<Path>>(
        paths: &[P],
        sources: &[&str],
    ) -> Result<Self, String> {
        let layers = layers_for_queries(sources)?;
        Self::from_paths_with_layers(paths, layers)
    }

    /// Loads a run kept by `rstyle --store`, named by either manifest it prints. A run's manifest
    /// gives its CPG documents, which answer every query. A facts manifest gives each function's
    /// derived facts, which load faster: a source that reads a relation of the document itself is
    /// refused, never answered from an empty relation. Without sources, every layer the input
    /// holds is emitted.
    // rstyle-allow(side_effect_density): store input boundary: reads a manifest and builds the engine
    pub fn from_store_manifest_for_queries(
        store: &Path,
        manifest: &str,
        sources: &[&str],
    ) -> Result<Self, String> {
        let started = Instant::now();
        let objects = Objects::new(&store.join("objects"));
        let named: serde_json::Value = serde_json::from_slice(&objects.get(manifest)?)
            .map_err(|error| format!("{manifest} is not a manifest: {error}"))?;
        if named["schema"] == MANIFEST_SCHEMA {
            let layers = match sources {
                [] => EmitLayers::all(),
                _ => layers_for_queries(sources)?,
            };
            let documents = run_documents(&objects, &named)?;
            let mut engine = Self::from_documents_with_layers(&documents, layers)?;
            engine.load_elapsed = started.elapsed();
            return Ok(engine);
        }
        let layers = layers_for_queries(sources)?;
        let missing = layers.document_only();
        if !missing.is_empty() {
            return Err(format!(
                "a facts manifest holds no {} facts: pass the run's manifest to read its documents",
                missing.join(", ")
            ));
        }
        let (records, packs_loaded, demand) =
            rstyle_core::cpg::store::facts::records_and_demand_in_manifest(
                store,
                manifest,
                (!sources.is_empty()).then(|| layers.demand()),
            )?;
        let available = EmitLayers::available_in_store(demand);
        let layers = if sources.is_empty() {
            available
        } else {
            layers
        };
        let emitted = emit_records_with_layers(&records, packs_loaded, layers);
        Self::from_emitted(started, emitted, layers, true)
    }

    // rstyle-allow(side_effect_density): IO boundary: loads CPG JSON/zstd documents from files and directories
    fn from_paths_with_layers<P: AsRef<Path>>(
        paths: &[P],
        layers: EmitLayers,
    ) -> Result<Self, String> {
        let started = Instant::now();
        let files = expand_paths(paths)?;
        let docs = read_documents(&files)?;
        let mut engine = Self::from_documents_with_layers(&docs, layers)?;
        engine.load_elapsed = started.elapsed();
        Ok(engine)
    }

    pub fn counts(&self) -> &BTreeMap<String, usize> {
        &self.counts
    }

    pub fn fn_file(&self, fn_id: &str) -> Option<&str> {
        self.fn_files.get(fn_id).map(String::as_str)
    }

    pub fn total_facts(&self) -> usize {
        self.total_facts
    }

    pub fn documents_loaded(&self) -> usize {
        self.documents_loaded
    }

    pub fn packs_loaded(&self) -> usize {
        self.packs_loaded
    }

    pub fn functions_loaded(&self) -> usize {
        self.functions_loaded
    }

    pub fn load_elapsed(&self) -> Duration {
        self.load_elapsed
    }

    /// Formats base + stdlib schema with current row counts.
    pub fn format_schema(&self) -> String {
        let input = if self.packs_loaded > 0 {
            format!("{} fact pack(s)", self.packs_loaded)
        } else {
            format!("{} document(s)", self.documents_loaded)
        };
        let header = format!(
            "Loaded {input}, {} function(s), {} total facts in {:.2}ms\n",
            self.functions_loaded,
            self.total_facts(),
            self.load_elapsed.as_secs_f64() * 1000.0
        );
        let base_lines = BASE_SCHEMA
            .iter()
            .chain(FLOW_SCHEMA.iter())
            .map(|(name, sig)| {
                let count = self.counts.get(*name).copied().unwrap_or(0);
                format!("  {name:<16} {count:>6} rows  {sig}")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let stdlib_lines = STDLIB_SCHEMA
            .iter()
            .map(|(name, sig)| format!("  {name:<20} {sig}"))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "{header}\nBase relations (from compat.cpg + rstyle-core):\n{base_lines}\n\nDerived stdlib relations (evaluated lazily on demand):\n{stdlib_lines}\n"
        )
    }

    /// Runs a Datalog program (optional facts/rules ending with `.`, followed by one or
    /// more `;`-separated queries without a trailing `.`).
    pub fn run(&self, input: &str) -> Result<RunReport, String> {
        self.run_program(input, false).map(|(report, _)| report)
    }

    /// Refuse queries depending on a function that exceeded the summary budget.
    pub fn run_strict(&self, input: &str) -> Result<RunReport, String> {
        let (report, errors) = self.run_strict_batch(input)?;
        if errors.is_empty() {
            Ok(report)
        } else {
            Err(errors.join("\n"))
        }
    }

    /// Retain independent tables in source order alongside numbered strict errors.
    pub fn run_strict_batch(&self, input: &str) -> Result<(RunReport, Vec<String>), String> {
        self.run_program(input, true)
    }

    fn run_program(&self, input: &str, strict: bool) -> Result<(RunReport, Vec<String>), String> {
        let started = Instant::now();
        check_query_depth(input)?;
        let mut program = datafox::parse_program(input.trim())
            .map_err(|e| format!("Datalog parse error: {e}"))?;

        if program.queries.is_empty() {
            return Err(
                "Datalog input has no query (write a trailing query clause without a period)"
                    .to_owned(),
            );
        }

        let layers = program_layers(&program);
        if !self.layers.contains(layers) {
            return Err(
                "query requires facts this engine did not load: include it when loading the engine"
                    .into(),
            );
        }
        if layers.has(EmitLayers::PATH_TESTS) {
            crate::paths::prepare(&mut program)?;
        }
        let stdlib_derived = self.evaluate_stdlib(&program, layers);
        let below = Layered::new(&self.storage, &stdlib_derived);
        let source;
        let mut summaries = if layers.has(EmitLayers::CASES) {
            source = program.clone();
            crate::summaries::derive(&below, &source, self.summary_alternatives)?
        } else {
            crate::summaries::Analysis::default()
        };
        program.facts.append(&mut summaries.facts);
        let (program, errors) = if strict {
            summaries.reject_widened(program, self.summary_alternatives)
        } else {
            (program, Vec::new())
        };
        let tables = self.query_tables(program, &below, &summaries)?;
        let report = RunReport {
            tables,
            total_eval_ms: started.elapsed().as_secs_f64() * 1000.0,
            widened_functions: summaries.widened_functions,
        };
        Ok((report, errors))
    }

    fn query_tables(
        &self,
        mut program: Program,
        below: &impl FactStore,
        summaries: &crate::summaries::Analysis<'_>,
    ) -> Result<Vec<QueryTable>, String> {
        if self.layers.has(EmitLayers::PATH_TESTS) {
            let validation = crate::paths::Validation {
                budget: self.path_budget,
                cases: &summaries.cases,
                frames: &summaries.frames,
            };
            crate::paths::materialize(&self.env, &mut program, below, validation)?;
        }
        let user_derived = if program.facts.is_empty() && program.rules.is_empty() {
            Derived::default()
        } else {
            datafox::evaluate_in(&self.env, &program, below, None)
                .map_err(|e| format!("rule evaluation error: {e}"))?
        };
        let store = Layered::new(below, &user_derived);

        program
            .queries
            .iter()
            .map(|query| eval_one_query(&self.env, &store, query))
            .collect()
    }

    fn evaluate_stdlib(&self, program: &Program, layers: EmitLayers) -> Derived {
        let mut needed_stdlib = self.referenced_stdlib_relations(program);
        if layers.has(EmitLayers::CASES) {
            needed_stdlib.extend([
                "summary_origin".into(),
                "summary_closure".into(),
                "value_field_source".into(),
            ]);
        }
        if needed_stdlib.is_empty() {
            Derived::default()
        } else {
            let wanted: Vec<&str> = needed_stdlib.iter().map(String::as_str).collect();
            datafox::evaluate_in(&self.env, &self.stdlib, &self.storage, Some(&wanted))
                .expect("built-in stdlib evaluates")
        }
    }

    fn referenced_stdlib_relations(&self, program: &Program) -> BTreeSet<String> {
        let shadowed: BTreeSet<&str> = program.defined().into_iter().collect();
        let mut refs = BTreeSet::new();
        for rule in &program.rules {
            for clause in &rule.body {
                collect_clause_predicates(clause, &self.stdlib_relations, &shadowed, &mut refs);
            }
        }
        for query in &program.queries {
            for clause in query.clauses() {
                collect_clause_predicates(&clause, &self.stdlib_relations, &shadowed, &mut refs);
            }
        }
        refs
    }
}

fn layers_for_query(source: &str) -> Result<EmitLayers, String> {
    check_query_depth(source)?;
    let program =
        datafox::parse_program(source.trim()).map_err(|e| format!("Datalog parse error: {e}"))?;
    Ok(program_layers(&program))
}

fn program_layers(program: &Program) -> EmitLayers {
    let mut layers = EmitLayers::empty();
    for rule in &program.rules {
        for clause in &rule.body {
            add_clause_layer(clause, &mut layers);
        }
    }
    for query in &program.queries {
        for clause in query.clauses() {
            add_clause_layer(&clause, &mut layers);
        }
    }
    layers
}

/// Each unit document a run's manifest names, unpacked in parallel from the store's packs.
fn run_documents(objects: &Objects, run: &serde_json::Value) -> Result<Vec<Document>, String> {
    let units = run["units"]
        .as_array()
        .ok_or("a run manifest lists its units")?;
    let packs: Vec<&str> = units
        .iter()
        .map(|unit| {
            unit["pack"]
                .as_str()
                .ok_or_else(|| "a run manifest's unit names its pack".to_owned())
        })
        .collect::<Result<_, _>>()?;
    if packs.is_empty() {
        return Ok(Vec::new());
    }
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(packs.len());
    let chunk_size = packs.len().div_ceil(workers);
    std::thread::scope(|scope| {
        let handles: Vec<_> = packs
            .chunks(chunk_size)
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|pack| {
                            rstyle_core::cpg::layout::bundle(vec![store::unpack(
                                &objects.get(pack)?,
                            )?])
                        })
                        .collect::<Result<Vec<_>, String>>()
                })
            })
            .collect();
        let mut docs = Vec::with_capacity(packs.len());
        for handle in handles {
            docs.extend(handle.join().expect("unpack worker")?);
        }
        Ok(docs)
    })
}

fn layers_for_queries(sources: &[&str]) -> Result<EmitLayers, String> {
    sources
        .iter()
        .try_fold(EmitLayers::empty(), |layers, source| {
            Ok(layers.union(layers_for_query(source)?))
        })
}

fn add_clause_layer(clause: &Clause, layers: &mut EmitLayers) {
    if let Clause::Atom(atom) | Clause::Negated(atom) = clause {
        layers.add_predicate(&atom.predicate);
    }
}

fn check_query_depth(input: &str) -> Result<(), String> {
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    for byte in input.bytes() {
        if in_str {
            in_str = escaped || byte != b'"';
            escaped = !escaped && byte == b'\\';
            continue;
        }
        match byte {
            b'"' => in_str = true,
            b'(' => {
                depth += 1;
                if depth > MAX_QUERY_NESTING {
                    return Err(format!(
                        "Datalog query nesting exceeds limit ({MAX_QUERY_NESTING})"
                    ));
                }
            }
            b')' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Ok(())
}

fn collect_clause_predicates(
    clause: &Clause,
    stdlib_relations: &BTreeSet<String>,
    shadowed: &BTreeSet<&str>,
    out: &mut BTreeSet<String>,
) {
    match clause {
        Clause::Atom(atom) | Clause::Negated(atom) => {
            if stdlib_relations.contains(&atom.predicate)
                && !shadowed.contains(atom.predicate.as_str())
            {
                out.insert(atom.predicate.clone());
            }
        }
        Clause::Builtin { .. } => {}
    }
}

fn eval_one_query<S: FactStore + Sync>(
    env: &DatafoxEnvironment,
    store: &S,
    query: &Query,
) -> Result<QueryTable, String> {
    let started = Instant::now();
    let columns = query_variables(query);
    let config = DatafoxConfig::new(store).with_environment(env.clone());
    let client = DatafoxClient::new(config).expect("valid datafox config");

    let mut seen: BTreeSet<Vec<Cell>> = BTreeSet::new();
    for answer in client
        .eval(query)
        .map_err(|e| format!("query eval error: {e}"))?
    {
        let row = columns
            .iter()
            .map(
                |col| match answer.lookup(col).expect("query variable bound") {
                    Value::Integer(n) => Cell::Int(*n),
                    Value::String(s) => Cell::Str(s.to_string()),
                },
            )
            .collect();
        seen.insert(row);
    }

    Ok(QueryTable {
        columns,
        rows: seen.into_iter().collect(),
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

fn query_variables(query: &Query) -> Vec<String> {
    let mut cols = Vec::new();
    for clause in query.clauses() {
        let terms: &[Term] = match &clause {
            Clause::Atom(atom) | Clause::Negated(atom) => &atom.args,
            Clause::Builtin { args, .. } => args,
        };
        collect_term_vars(terms, &mut cols);
    }
    cols
}

fn collect_term_vars(terms: &[Term], cols: &mut Vec<String>) {
    for term in terms {
        match term {
            Term::Var(name) => {
                if !name.starts_with('_') && !cols.contains(name) {
                    cols.push(name.clone());
                }
            }
            Term::Call { args, .. } => collect_term_vars(args, cols),
            Term::Const(_) | Term::Wildcard => {}
        }
    }
}

// rstyle-allow(side_effect_density): file read and JSON/zstd decode boundary for one CPG document
fn read_document(path: &Path) -> Result<Document, String> {
    rstyle_core::cpg::transport::read_json(path)
        .map_err(|e| format!("failed to load {}: {e}", path.display()))
}

fn read_documents(files: &[PathBuf]) -> Result<Vec<Document>, String> {
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(files.len().max(1));
    let chunk_size = files.len().div_ceil(workers);
    std::thread::scope(|scope| {
        let handles: Vec<_> = files
            .chunks(chunk_size)
            .map(|chunk| scope.spawn(move || chunk.iter().map(|p| read_document(p)).collect()))
            .collect();
        let mut docs = Vec::with_capacity(files.len());
        for handle in handles {
            let parsed: Result<Vec<Document>, String> = handle.join().expect("reader thread");
            docs.extend(parsed?);
        }
        Ok(docs)
    })
}

fn expand_paths<P: AsRef<Path>>(paths: &[P]) -> Result<Vec<PathBuf>, String> {
    let mut expanded = Vec::with_capacity(paths.len());
    for path in paths {
        let path = path.as_ref();
        if path.is_dir() {
            let mut found = Vec::new();
            collect_dir_cpgs(path, &mut found)?;
            if found.is_empty() {
                return Err(format!(
                    "no .cpg.json or .cpg.json.zst files found in {}",
                    path.display()
                ));
            }
            found.sort();
            expanded.extend(found);
        } else {
            expanded.push(path.to_path_buf());
        }
    }
    Ok(expanded)
}

fn is_cpg_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(".cpg.json") || n.ends_with(".cpg.json.zst"))
}

// rstyle-allow(side_effect_density): directory walker boundary for recursive CPG document discovery
fn collect_dir_cpgs(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|e| format!("failed to read {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let file_type = entry.file_type().ok();
        if file_type.is_some_and(|ft| ft.is_dir()) {
            collect_dir_cpgs(&path, out)?;
        } else if file_type.is_some_and(|ft| ft.is_file()) && is_cpg_file(&path) {
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstyle_core::cpg::transport::{self, Encoding};
    use std::path::PathBuf;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../rstyle-core/src/cpg/testdata")
            .join(name)
    }

    #[test]
    fn accessors_display_and_schema_work() {
        let engine = CpgEngine::from_paths(&[fixture("callables-go.cpg.json")]).unwrap();
        assert_eq!(engine.documents_loaded(), 1);
        assert!(engine.functions_loaded() > 0);
        assert!(engine.counts().contains_key("fn_def"));
        assert!(engine.load_elapsed().as_nanos() > 0);
        assert!(engine.format_schema().contains("fn_def"));
        assert_eq!(Cell::Str("hi".into()).to_string(), "hi");
        assert_eq!(Cell::Int(42).to_string(), "42");
    }

    #[test]
    fn from_paths_reports_missing_and_invalid_files() {
        let missing = CpgEngine::from_paths(&["/nonexistent-cpg.json"]).is_err();
        let bad =
            std::env::temp_dir().join(format!("rstyle-datalog-bad-{}.json", std::process::id()));
        let wrote = fs::write(&bad, "not-json").is_ok();
        let invalid = CpgEngine::from_paths(&[&bad]).is_err();
        let _ = fs::remove_file(&bad);
        assert!(missing && wrote && invalid);
    }

    fn fresh_dir(label: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("rstyle-datalog-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir(&root).unwrap();
        root
    }

    fn stage_dir_fixture() -> (PathBuf, PathBuf) {
        let root = fresh_dir("dir");
        let (nested, empty) = (root.join("sub"), root.join("empty"));
        fs::create_dir(&nested).unwrap();
        fs::create_dir(&empty).unwrap();
        stage_mixed_files(&nested);
        (root, empty)
    }

    fn stage_mixed_files(dir: &Path) {
        fs::copy(fixture("callables-go.cpg.json"), dir.join("a.cpg.json")).unwrap();
        let raw: serde_json::Value = transport::read_json(&fixture("example.cpg.json")).unwrap();
        transport::write_json_unsealed(&dir.join("b.cpg.json.zst"), Encoding::Zstd, &raw).unwrap();
        fs::write(dir.join("ignore.txt"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("..", dir.join("up")).unwrap();
    }

    #[test]
    fn from_paths_recursively_expands_directories_and_rejects_empty() {
        let (root, empty) = stage_dir_fixture();
        let loaded = CpgEngine::from_paths(&[&root]).map(|e| e.documents_loaded());
        let empty_err = CpgEngine::from_paths(&[&empty]).is_err();
        let missing_dir = collect_dir_cpgs(Path::new("/nonexistent-rstyle-dir"), &mut Vec::new());
        let _ = fs::remove_dir_all(&root);
        assert!(loaded == Ok(2) && empty_err && missing_dir.is_err());
    }

    const BAD_QUERIES: &[&str] = &[
        "bad :-",
        "only_fact(1).",
        "bad(X) :- !bad(X).\nbad(X)",
        "unit(U, _, _, _), X > 0",
    ];

    #[test]
    fn run_reports_parse_empty_rule_and_eval_errors() {
        let engine = CpgEngine::from_paths(&[fixture("callables-go.cpg.json")]).unwrap();
        let all_err = BAD_QUERIES.iter().all(|q| engine.run(q).is_err());
        assert!(all_err);
    }

    #[test]
    fn builtins_and_call_terms_collect_variables() {
        let engine = CpgEngine::from_paths(&[fixture("callables-go.cpg.json")]).unwrap();
        let query =
            "r(Fn, Cyc) :- fn_def(Fn, _, _, _, _, _, Cyc, _), Cyc > 0.\nr(Fn, Cyc), Cyc > 0";
        let report = engine.run(query);
        let rows = report.map(|r| r.tables[0].rows.len()).unwrap_or(0);
        let name = "f".to_owned();
        let var = Term::Var("X".to_owned());
        let call = Term::Call {
            name,
            args: vec![var, Term::Wildcard],
        };
        let mut cols = Vec::new();
        collect_term_vars(&[call], &mut cols);
        let ok = rows > 0 && cols == ["X"];
        assert!(ok);
    }

    #[test]
    fn stdlib_shadowing_and_deep_nesting_are_handled_safely() {
        let engine = CpgEngine::from_paths(&[fixture("example.cpg.json")]).unwrap();
        let shadowed = engine
            .run("reaches(A, B) :- fn_def(A, B, _, _, _, _, _, _).\nreaches(A, B)")
            .unwrap();
        let deep = format!("{}1{}", "(".repeat(80), ")".repeat(80));
        let quoted_parens = engine.run(r#"unit(_, "((((", _, _)"#).is_ok();
        let deep_err = engine.run(&deep).is_err();
        assert!(shadowed.tables[0].rows.len() == 3 && quoted_parens && deep_err);
    }

    #[test]
    fn from_paths_for_query_emits_only_demanded_layers() {
        let path = fixture("taint-go.cpg.json");
        let full = CpgEngine::from_paths(&[&path]).unwrap();
        let unit_only = CpgEngine::from_paths_for_query(&[&path], "unit(U, _, _, _)").unwrap();
        let taint = CpgEngine::from_paths_for_query(&[&path], crate::TAINT_FLOW_DL).unwrap();
        let dead = CpgEngine::from_paths_for_query(&[&path], crate::DEAD_STORE_DL).unwrap();
        let writes_only =
            CpgEngine::from_paths_for_query(&[&path], "flow_write(Fn, _, _, _, _)").unwrap();
        let ctrl_only =
            CpgEngine::from_paths_for_query(&[&path], "flow_ctrl_dep(Fn, _, _, _)").unwrap();
        let ignored = CpgEngine::from_paths_for_query(&[&path], crate::IGNORED_RESULT_DL).unwrap();
        let cb_path = fixture("for-iterator-chains.cpg.json");
        let reaches_eff =
            CpgEngine::from_paths_for_query(&[&path, &cb_path], "reaches_effect(Fn, K, O, D, _)")
                .unwrap();
        let cpg_only =
            CpgEngine::from_paths_for_query(&[&cb_path], "cpg_node(Fn, _, _, _, _)").unwrap();
        let cfg_only = CpgEngine::from_paths_for_query(&[&path], "cfg_in_loop(Fn, _)").unwrap();
        let bad = CpgEngine::from_paths_for_query(&[&path], "bad :-").is_err();
        assert!(
            unit_only.total_facts() < full.total_facts()
                && !unit_only.counts().contains_key("fn_def")
                && !taint.counts().contains_key("cpg_node")
                && !taint.counts().contains_key("pdg_node")
                && !dead.counts().contains_key("flow_ctrl_dep")
                && !writes_only.counts().contains_key("flow_def_use")
                && !ctrl_only.counts().contains_key("flow_def_use")
                && !ignored.counts().contains_key("flow_call")
                && !reaches_eff.counts().contains_key("cpg_node")
                && reaches_eff.counts().contains_key("callback_edge")
                && !cpg_only.counts().contains_key("callback_edge")
                && !cpg_only.counts().contains_key("cfg_edge")
                && !cfg_only.counts().contains_key("cpg_node")
                && cfg_only.counts().contains_key("cfg_edge")
                && taint.run(crate::TAINT_FLOW_DL).unwrap().tables[0].rows
                    == full.run(crate::TAINT_FLOW_DL).unwrap().tables[0].rows
                && bad
        );
    }

    fn taint_store(label: &str, demand: rstyle_core::cpg::records::Demand) -> (PathBuf, String) {
        use rstyle_core::cpg::store::facts::FunctionFacts;

        let value = transport::read_json(&fixture("taint-go.cpg.json")).unwrap();
        let document = rstyle_core::cpg::layout::bundle(vec![value]).unwrap();
        let store = fresh_dir(&format!("store-{label}"));
        let facts = FunctionFacts::new(&store, "test-build", demand, false);
        facts.records(&document, Some("sha256:taint-go")).unwrap();
        let manifest = facts.finish().unwrap().manifest;
        (store, manifest)
    }

    #[test]
    fn basic_store_rejects_optional_analyses() {
        let (store, lean_manifest) = taint_store("basic", Default::default());
        let functions = ["fn_def(F, _, _, _, _, _, _, _)"];
        let direct_fns =
            CpgEngine::from_paths_for_queries(&[fixture("taint-go.cpg.json")], &functions).unwrap();
        let rows =
            |engine: &CpgEngine, rule: &str| engine.run(rule).unwrap().tables[0].rows.clone();
        for query in [
            crate::TAINT_FLOW_DL,
            crate::IGNORED_RESULT_DL,
            "pdg_node(F, N, K, _, _, _)",
            "flow_ctrl_dep(F, A, B, C)",
            "dominates(F, A, B)",
        ] {
            let error =
                CpgEngine::from_store_manifest_for_queries(&store, &lean_manifest, &[query])
                    .err()
                    .unwrap();
            assert!(error.contains("does not guarantee"), "{error}");
        }
        let lean_schema =
            CpgEngine::from_store_manifest_for_queries(&store, &lean_manifest, &[]).unwrap();
        let error = lean_schema.run(crate::TAINT_FLOW_DL).unwrap_err();
        assert!(
            error.contains("requires facts this engine did not load"),
            "{error}"
        );
        let basic =
            CpgEngine::from_store_manifest_for_queries(&store, &lean_manifest, &functions).unwrap();
        fs::remove_dir_all(store).unwrap();
        let cached = rows(&basic, functions[0]);
        assert!(!cached.is_empty());
        assert_eq!(cached, rows(&direct_fns, functions[0]));
    }

    #[test]
    fn flow_only_packs_keep_order_but_refuse_document_joins() {
        let demand = rstyle_core::cpg::records::Demand {
            flow: true,
            ..Default::default()
        };
        let (store, manifest) = taint_store("order", demand);
        let load = |query| CpgEngine::from_store_manifest_for_queries(&store, &manifest, &[query]);
        let path = fixture("taint-go.cpg.json");
        for query in [
            "dominates(F, A, B)",
            "post_dominates(F, A, B)",
            "must_precede(F, A, B)",
        ] {
            let cached = load(query).unwrap();
            let direct = CpgEngine::from_paths_for_query(&[&path], query).unwrap();
            let result = cached.run(query).unwrap();
            assert!(!result.tables[0].rows.is_empty());
            assert_eq!(
                result.tables[0].rows,
                direct.run(query).unwrap().tables[0].rows
            );
        }
        for query in [
            "branch_condition(F, B, P)",
            "operand(F, A, I, B)",
            "call_node(F, I, N)",
            "function_summary(F, E, P, K, D, C)",
            "summary_guard(F, E, S, T, B)",
            "value_at(F, K, O, N)",
            "value_pass(F, C, P, K, O, M)",
            "closure_entry(F, C, E)",
            "flow_member(F, E, N)",
        ] {
            let error = load(query).err().unwrap();
            assert!(error.contains("pass the run's manifest"), "{error}");
        }
        fs::remove_dir_all(store).unwrap();
    }

    #[test]
    fn a_store_manifest_answers_as_cpg_documents_do_or_refuses() {
        use rstyle_core::cpg::records::Demand;
        let path = fixture("taint-go.cpg.json");
        let demand = Demand {
            graphs: true,
            bounds: false,
            values: false,
            flow: true,
            defects: true,
        };
        let (store, manifest) = taint_store("full", demand);
        let kept = [crate::TAINT_FLOW_DL, crate::IGNORED_RESULT_DL];

        let cached = CpgEngine::from_store_manifest_for_queries(&store, &manifest, &kept).unwrap();
        let direct = CpgEngine::from_paths_for_queries(&[path], &kept).unwrap();
        let rows =
            |engine: &CpgEngine, rule: &str| engine.run(rule).unwrap().tables[0].rows.clone();
        let schema = CpgEngine::from_store_manifest_for_queries(&store, &manifest, &[]).unwrap();
        let functions = ["fn_def(Fn, Name, File, Line, Params, Statements, Cyclomatic, Cognitive)"];
        let (store_path, paths) = (store.as_path(), [fixture("taint-go.cpg.json")]);
        let cached_fns =
            CpgEngine::from_store_manifest_for_queries(store_path, &manifest, &functions).unwrap();
        let direct_fns = CpgEngine::from_paths_for_queries(&paths, &functions).unwrap();
        let refused =
            CpgEngine::from_store_manifest_for_queries(&store, &manifest, &[crate::DEAD_STORE_DL])
                .err();
        fs::remove_dir_all(store).unwrap();
        assert_eq!(rows(&cached, kept[0]), rows(&direct, kept[0]));
        assert_eq!(rows(&cached, kept[1]), rows(&direct, kept[1]));
        assert_eq!(rows(&cached, kept[0]).len(), 5);
        assert_eq!(
            rows(&cached_fns, functions[0]),
            rows(&direct_fns, functions[0])
        );
        assert_eq!((cached.packs_loaded(), cached.documents_loaded()), (1, 0));
        assert!(schema.format_schema().starts_with("Loaded 1 fact pack(s)"));
        assert_eq!(
            refused.as_deref(),
            Some(
                "a facts manifest holds no flow_write, flow_unreliable_sym facts: pass the run's manifest to read its documents"
            )
        );
    }

    #[test]
    fn a_run_manifest_answers_every_rule_as_its_cpg_documents_do() {
        let path = fixture("taint-go.cpg.json");
        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let bundled = serde_json::to_value(rstyle_core::cpg::layout::bundle(vec![value]).unwrap());
        let store = std::env::temp_dir().join(format!("rstyle-datalog-run-{}", std::process::id()));
        let _ = fs::remove_dir_all(&store);
        let objects = Objects::new(&store.join("objects"));
        let pack = objects
            .put(&store::pack(&bundled.unwrap(), 3).unwrap().bytes)
            .unwrap();
        let manifest = |units: serde_json::Value| {
            let manifest = serde_json::json!({"schema": MANIFEST_SCHEMA, "units": units});
            objects.put(manifest.to_string().as_bytes()).unwrap()
        };
        let run = manifest(serde_json::json!([{ "pack": pack }]));
        let rules = [
            crate::TAINT_FLOW_DL,
            crate::IGNORED_RESULT_DL,
            crate::DEAD_STORE_DL,
        ];

        let stored = CpgEngine::from_store_manifest_for_queries(&store, &run, &rules).unwrap();
        let direct = CpgEngine::from_paths_for_queries(&[path], &rules).unwrap();
        let rows =
            |engine: &CpgEngine, rule: &str| engine.run(rule).unwrap().tables[0].rows.clone();
        for rule in rules {
            assert_eq!(rows(&stored, rule), rows(&direct, rule));
        }
        assert_eq!(rows(&stored, crate::DEAD_STORE_DL).len(), 1);
        assert_eq!(stored.documents_loaded(), 1);
        let empty = manifest(serde_json::json!([]));
        let empty_engine = CpgEngine::from_store_manifest_for_queries(&store, &empty, &[]).unwrap();
        assert_eq!(empty_engine.documents_loaded(), 0);
        let schema = CpgEngine::from_store_manifest_for_queries(&store, &run, &[]).unwrap();
        assert!(schema.format_schema().starts_with("Loaded 1 document(s)"));

        let unread = objects.put(b"RSPACK").unwrap();
        let bad_pack = objects.put(b"not-a-pack").unwrap();
        for (manifest, reason) in [
            (unread.clone(), "is not a manifest:"),
            (manifest(serde_json::json!(null)), "lists its units"),
            (manifest(serde_json::json!([{}])), "names its pack"),
            (manifest(serde_json::json!([{"pack": bad_pack}])), "pack"),
        ] {
            let refused = CpgEngine::from_store_manifest_for_queries(&store, &manifest, &[]);
            let error = refused.err().unwrap_or_default();
            assert!(error.contains(reason), "{error}");
        }
        fs::remove_dir_all(store).unwrap();
    }

    #[test]
    fn reused_engine_refuses_unloaded_layers() {
        let path = fixture("taint-go.cpg.json");
        let engine = CpgEngine::from_paths_for_query(&[path], "unit(U, _, _, _)").unwrap();
        assert!(engine.run(crate::TAINT_FLOW_DL).is_err());
    }

    #[test]
    fn query_sources_union_demanded_fact_layers() {
        let path = fixture("taint-go.cpg.json");
        let engine = CpgEngine::from_paths_for_queries(
            &[&path],
            &[crate::IGNORED_RESULT_DL, crate::DEAD_STORE_DL],
        )
        .unwrap();
        assert!(engine.counts().contains_key("result_use"));
        assert!(engine.counts().contains_key("flow_write"));
        assert!(engine.run(crate::IGNORED_RESULT_DL).is_ok());
        assert!(engine.run(crate::DEAD_STORE_DL).is_ok());
    }
}
