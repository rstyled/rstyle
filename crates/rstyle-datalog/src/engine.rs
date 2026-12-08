//! Datafox evaluation engine over emitted Rstyle CPG facts + demand-driven stdlib.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use datafox::{
    Clause, DatafoxClient, DatafoxConfig, DatafoxEnvironment, Derived, FactStore, InMemoryStorage,
    Layered, Program, Query, Term, Value,
};
use rstyle_core::cpg::model::Document;
use serde::Serialize;

use crate::emit::{BASE_SCHEMA, EmittedFacts, emit_documents};
use crate::stdlib::{STDLIB_DL, STDLIB_SCHEMA};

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
}

/// Loaded CPG fact store with pre-parsed stdlib and shared datafox planning cache.
pub struct CpgEngine {
    storage: InMemoryStorage,
    counts: BTreeMap<String, usize>,
    total_facts: usize,
    documents_loaded: usize,
    functions_loaded: usize,
    load_elapsed: Duration,
    stdlib: Program,
    stdlib_relations: BTreeSet<String>,
    env: DatafoxEnvironment,
}

impl CpgEngine {
    /// Builds a query engine from already-parsed CPG documents.
    pub fn from_documents(documents: &[Document]) -> Result<Self, String> {
        let started = Instant::now();
        let emitted: EmittedFacts = emit_documents(documents)?;
        let storage = InMemoryStorage::from_numbered(emitted.numbered);
        let stdlib = datafox::parse_program(STDLIB_DL)
            .map_err(|e| format!("built-in stdlib failed to parse: {e}"))?;
        let stdlib_relations: BTreeSet<String> = stdlib
            .defined()
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
        Ok(Self {
            storage,
            counts: emitted.counts,
            total_facts: emitted.total_facts,
            documents_loaded: emitted.documents_loaded,
            functions_loaded: emitted.functions_loaded,
            load_elapsed: started.elapsed(),
            stdlib,
            stdlib_relations,
            env: DatafoxEnvironment::new(),
        })
    }

    /// Loads one or more `.cpg.json` files from disk and builds the query engine.
    pub fn from_paths<P: AsRef<Path>>(paths: &[P]) -> Result<Self, String> {
        let started = Instant::now();
        let mut docs = Vec::with_capacity(paths.len());
        for path in paths {
            let path = path.as_ref();
            let raw = fs::read_to_string(path)
                .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
            let doc: Document = serde_json::from_str(&raw)
                .map_err(|e| format!("failed to parse {}: {e}", path.display()))?;
            docs.push(doc);
        }
        let mut engine = Self::from_documents(&docs)?;
        engine.load_elapsed = started.elapsed();
        Ok(engine)
    }

    pub fn counts(&self) -> &BTreeMap<String, usize> {
        &self.counts
    }

    pub fn total_facts(&self) -> usize {
        self.total_facts
    }

    pub fn documents_loaded(&self) -> usize {
        self.documents_loaded
    }

    pub fn functions_loaded(&self) -> usize {
        self.functions_loaded
    }

    pub fn load_elapsed(&self) -> Duration {
        self.load_elapsed
    }

    /// Formats base + stdlib schema with current row counts.
    pub fn format_schema(&self) -> String {
        let header = format!(
            "Loaded {} document(s), {} function(s), {} total facts in {:.2}ms\n",
            self.documents_loaded,
            self.functions_loaded,
            self.total_facts(),
            self.load_elapsed.as_secs_f64() * 1000.0
        );
        let base_lines = BASE_SCHEMA
            .iter()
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
        let started = Instant::now();
        let program = datafox::parse_program(input.trim())
            .map_err(|e| format!("Datalog parse error: {e}"))?;

        if program.queries.is_empty() {
            return Err(
                "Datalog input has no query (write a trailing query clause without a period)"
                    .to_owned(),
            );
        }

        let needed_stdlib = self.referenced_stdlib_relations(&program);
        let stdlib_derived = if needed_stdlib.is_empty() {
            Derived::default()
        } else {
            let wanted: Vec<&str> = needed_stdlib.iter().map(String::as_str).collect();
            datafox::evaluate_in(&self.env, &self.stdlib, &self.storage, Some(&wanted))
                .map_err(|e| format!("stdlib evaluation error: {e}"))?
        };

        let below = Layered::new(&self.storage, &stdlib_derived);
        let user_derived = if program.facts.is_empty() && program.rules.is_empty() {
            Derived::default()
        } else {
            datafox::evaluate_in(&self.env, &program, &below, None)
                .map_err(|e| format!("rule evaluation error: {e}"))?
        };
        let store = Layered::new(&below, &user_derived);

        let mut tables = Vec::with_capacity(program.queries.len());
        for query in &program.queries {
            tables.push(eval_one_query(&self.env, &store, query)?);
        }

        Ok(RunReport {
            tables,
            total_eval_ms: started.elapsed().as_secs_f64() * 1000.0,
        })
    }

    fn referenced_stdlib_relations(&self, program: &Program) -> BTreeSet<String> {
        let mut refs = BTreeSet::new();
        for rule in &program.rules {
            for clause in &rule.body {
                collect_clause_predicates(clause, &self.stdlib_relations, &mut refs);
            }
        }
        for query in &program.queries {
            for clause in query.clauses() {
                collect_clause_predicates(&clause, &self.stdlib_relations, &mut refs);
            }
        }
        refs
    }
}

fn collect_clause_predicates(
    clause: &Clause,
    stdlib_relations: &BTreeSet<String>,
    out: &mut BTreeSet<String>,
) {
    match clause {
        Clause::Atom(atom) | Clause::Negated(atom) => {
            if stdlib_relations.contains(&atom.predicate) {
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
    let client = DatafoxClient::new(config).map_err(|e| format!("query init error: {e}"))?;

    let mut seen: BTreeSet<Vec<Cell>> = BTreeSet::new();
    for answer in client
        .eval(query)
        .map_err(|e| format!("query eval error: {e}"))?
    {
        let mut row = Vec::with_capacity(columns.len());
        for col in &columns {
            let cell = match answer.lookup(col) {
                Some(Value::String(s)) => Cell::Str(s.to_string()),
                Some(Value::Integer(n)) => Cell::Int(*n),
                None => Cell::Str(String::new()),
            };
            row.push(cell);
        }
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
