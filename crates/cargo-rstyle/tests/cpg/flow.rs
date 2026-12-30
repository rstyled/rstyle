//! The control flow the Rust frontend emits and what core derives from it, read back in
//! terms of the source each node is written as.

use super::*;
use std::collections::BTreeSet;

const SOURCE: &str = r#"
pub fn sink(_value: u32) {}
pub fn source() -> u32 { 1 }

pub fn early(flag: bool) -> u32 {
    if flag {
        return 11;
    }
    source()
}

pub fn short(left: bool, right: bool) -> u32 {
    if left && right { source() } else { 22 }
}

pub fn repeating(limit: u32) -> u32 {
    let mut total = 0;
    let mut index = 0;
    while index < limit {
        if index == 3 { index += 2; continue; }
        if index == 9 { break; }
        total += index;
        index += 1;
    }
    total
}

pub fn nested(items: &[u32]) -> u32 {
    let mut total = 0;
    'all: for item in items {
        for other in items {
            if other == item { continue 'all; }
            total += *other;
        }
    }
    total
}

pub fn selecting(value: Option<u32>) -> u32 {
    match value {
        Some(0) => source(),
        Some(n) if n > 3 => n,
        Some(n) => n + 1,
        None => 33,
    }
}

pub fn retry(left: u32, right: u32) -> u32 {
    let mut count = 0;
    match (left, right) {
        (x, _) | (_, x) if { count += 1; x == 2 } => count,
        _ => 0,
    }
}

pub fn guarded_empty(value: core::convert::Infallible, first: bool, second: bool) -> u8 {
    match value {
        _ if first => 1,
        _ if second => 2,
    }
}

pub fn refutable(left: u32, right: u32) -> u32 {
    match (left, right) {
        (x, 1) | (0, x) if x == 2 => x,
        _ => 0,
    }
}

const FIRST: (u32, u32) = (1, 2);
const SECOND: (u32, u32) = (2, 1);
pub fn named_pairs(left: u32, right: u32) -> u32 {
    match (left, right) {
        FIRST | SECOND if left == 1 => right,
        _ => 0,
    }
}

pub fn nested_pairs(left: Option<u32>, right: Option<u32>) -> u32 {
    match (left, right) {
        (Some(x), _) | (_, Some(x)) if x == 2 => x,
        _ => 0,
    }
}

pub fn question(value: Result<u32, String>) -> Result<u32, String> {
    let inner = value?;
    Ok(inner + 1)
}

pub fn elsewise(value: Option<u32>) -> u32 {
    let Some(inner) = value else { return 44 };
    inner
}

pub fn chained(value: Option<u32>, flag: bool) -> u32 {
    if let Some(inner) = value && flag { inner } else { 55 }
}

pub fn panicking(flag: bool) -> u32 {
    if flag {
        panic!("no");
    }
    source()
}

pub fn endless() -> ! {
    loop { sink(source()); }
}

pub fn labeled(flag: bool) -> u32 {
    let value = 'done: {
        if flag { break 'done 66; }
        77
    };
    value
}

pub fn overwriting() -> u32 {
    let mut value = 1;
    value = source();
    value
}

pub fn joining(flag: bool) -> u32 {
    let mut value = 0;
    if flag {
        value = 1;
    }
    value
}

pub fn updating() -> u32 {
    let mut value = 0;
    value += 1;
    value
}

pub fn borrowing() -> u32 {
    let mut value = 0;
    let held = &mut value;
    *held = 3;
    value
}

pub fn pushing() -> usize {
    let mut items = Vec::new();
    items.push(1u32);
    items.len()
}

pub fn fields() -> u32 {
    let mut pair = (0u32, 0u32);
    pair.0 = 1;
    pair.1
}

pub fn closing() -> u32 {
    let mut count = 0;
    let mut bump = || count += 1;
    bump();
    count
}

pub fn mapping(value: Option<u32>, limit: u32) -> Option<u32> {
    value.map(|item| {
        let mut kept = item + limit;
        if kept > 3 {
            return 0;
        }
        kept += 1;
        kept
    })
}

pub async fn sleeping(flag: bool) -> u32 {
    if flag { return 88; }
    other().await
}

pub async fn other() -> u32 { 2 }

pub async fn counting(limit: u32) -> u32 {
    let mut tries = 0;
    let mut last = 1;
    while tries < limit {
        tries += 1;
        last = other().await;
    }
    last
}

pub async fn gathering() -> usize {
    let mut items = Vec::new();
    items.push(1u32);
    items.len()
}

pub fn swapping() -> u32 {
    let (mut a, mut b) = (1, 2);
    (a, b) = (b, a);
    a + b
}

pub fn leaving(limit: u32) -> Result<u32, String> {
    let mut index = 0;
    while index < limit {
        if index == 5 { return Ok(index); }
        let parsed: Result<u32, String> = Ok(index);
        index += parsed?;
    }
    let done = 'block: {
        loop {
            if index == 9 { break 'block index; }
            index += 1;
        }
    };
    Ok(done)
}

pub fn appending(mut text: String) -> String {
    text += "x";
    text
}

pub fn settled() -> u32 {
    const {
        let mut step = 3;
        step = 1;
        step
    }
}

pub fn settling() -> u32 {
    const {
        let mut step = 3;
        step -= 1;
        let held = &mut step;
        *held = 4;
        step
    }
}

pub fn settling_later() -> u32 {
    let mut step = 3;
    step -= 1;
    let held = &mut step;
    *held = 4;
    step
}

pub fn sum_pair((first, second): (usize, usize)) -> usize { first + second }

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
pub fn split_pair((first, second): (usize, usize), stop: bool) -> usize {
    unsafe {
        core::arch::asm!("/* {0} {1} {2} */", in(reg) first, label {},
                         in(reg) if stop { return 7; } else { second }, options(noreturn));
    }
    5
}

pub fn embedding() {
    unsafe { std::arch::asm!("/* {} */", const { let mut step = 3; step = 1; step }) }
}
"#;

struct Emitted {
    document: Value,
    flow: Value,
    source: String,
    _directory: TempDir,
}

fn emitted() -> &'static Emitted {
    static EMITTED: OnceLock<Emitted> = OnceLock::new();
    EMITTED.get_or_init(|| {
        let directory = clone_workspace();
        std::fs::write(directory.path().join("src/lib.rs"), SOURCE).unwrap();
        // A let chain needs the current edition.
        let manifest = directory.path().join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(&manifest, text.replace("edition='2021'", "edition='2024'")).unwrap();
        let out = directory.path().join("cpg");
        let emit = rstyle(
            directory.path(),
            &["rstyle", "cpg", "emit", "--out", out.to_str().unwrap()],
        );
        assert_eq!(emit.status.code(), Some(0), "{emit:?}");
        let paths = documents_in(&out);
        let [path] = paths.as_slice() else {
            panic!("one document, not {paths:?}");
        };
        let flow = rstyle(
            directory.path(),
            &["rstyle", "--format", "json", "cpg", "flow", path],
        );
        assert_eq!(flow.status.code(), Some(0), "{flow:?}");
        let document: Value = rstyle_core::cpg::transport::read_json(Path::new(path)).unwrap();
        let source = document["unit"]["files"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|file| file["content"].as_str())
            .unwrap()
            .to_owned();
        Emitted {
            document,
            flow: serde_json::from_slice(&flow.stdout).unwrap(),
            source,
            _directory: directory,
        }
    })
}

/// One function: its document record and what core derived of it. A closure written in it is
/// read the same way, by its own flow.
struct Function {
    record: &'static Value,
    cfg: &'static Value,
    derived: &'static Value,
}

fn function(name: &str) -> Function {
    let emitted = emitted();
    let record = emitted.document["unit"]["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|function| function["name"] == name)
        .unwrap_or_else(|| panic!("no function {name}"));
    let derived = emitted.flow["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == name)
        .map(|row| &row["flow"])
        .unwrap();
    Function {
        record,
        cfg: &record["cfg"],
        derived,
    }
}

impl Function {
    /// The one closure written in the function, as the flow of its own it is.
    fn closure(&self) -> Function {
        let cfg = &self.record["cfg"]["closures"][0];
        Function {
            record: self.record,
            cfg,
            derived: &self.derived["closures"][cfg["node"].as_str().unwrap()],
        }
    }

    /// What a node is written as, or its kind where the compiler wrote it.
    fn text(&self, id: &str) -> String {
        let boundaries = ["entry", "exit"].into_iter();
        let boundary = |name: &&str| id == *name || id.ends_with(&format!(":{name}"));
        if let Some(name) = boundaries.into_iter().find(boundary) {
            return name.to_owned();
        }
        let node = self.record["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["id"] == id)
            .unwrap_or_else(|| panic!("no node {id}"));
        match node["span"].as_object() {
            Some(span) => {
                let (start, end) = (
                    span["start"].as_u64().unwrap(),
                    span["end"].as_u64().unwrap(),
                );
                emitted().source[start as usize..end as usize].to_owned()
            }
            None => node["kind"].as_str().unwrap().to_owned(),
        }
    }

    fn standing(&self) -> &str {
        self.derived["standing"].as_str().unwrap()
    }

    fn reasons(&self) -> String {
        self.derived["reasons"].to_string()
    }

    fn control(&self) -> BTreeSet<(String, String, String)> {
        self.derived["control"]
            .as_array()
            .unwrap()
            .iter()
            .map(|edge| {
                (
                    self.text(edge["source"].as_str().unwrap()),
                    edge["kind"].as_str().unwrap().to_owned(),
                    self.text(edge["target"].as_str().unwrap()),
                )
            })
            .collect()
    }

    fn depends(&self, source: &str, kind: &str, target: &str) -> bool {
        self.control()
            .contains(&(source.to_owned(), kind.to_owned(), target.to_owned()))
    }

    fn data(&self) -> BTreeSet<(String, String)> {
        self.derived["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|edge| {
                (
                    self.text(edge["source"].as_str().unwrap()),
                    self.text(edge["target"].as_str().unwrap()),
                )
            })
            .collect()
    }

    /// What each access is written as, with its mode.
    fn modes(&self) -> Vec<(String, String)> {
        let accesses = self.record["accesses"].as_array().unwrap().iter();
        let mut modes: Vec<_> = accesses
            .map(|access| {
                let node = self.text(access["node"].as_str().unwrap());
                (node, access["mode"].as_str().unwrap().to_owned())
            })
            .collect();
        modes.sort();
        modes
    }

    /// The transfers leaving the vertex written as `source`.
    fn transfers(&self, source: &str) -> BTreeSet<(String, String)> {
        self.cfg["edges"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|edge| self.text(edge["source"].as_str().unwrap()) == source)
            .map(|edge| {
                (
                    edge["kind"].as_str().unwrap().to_owned(),
                    self.text(edge["target"].as_str().unwrap()),
                )
            })
            .collect()
    }

    fn edges_with(&self, kind: &str) -> Vec<&'static Value> {
        self.cfg["edges"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|edge| edge["kind"] == kind)
            .collect()
    }

    fn loops(&self) -> Vec<(String, usize)> {
        self.derived["loops"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(head, sources)| (self.text(head), sources.as_array().unwrap().len()))
            .collect()
    }
}

fn pair(source: &str, target: &str) -> (String, String) {
    (source.to_owned(), target.to_owned())
}

/// A closure's body runs when the closure is called, so it's a flow of its own. Where it's
/// written is one vertex of the function's flow, nothing in its body is, and a `return` there
/// leaves by the closure's exit.
#[test]
fn a_closure_s_body_is_a_flow_of_its_own() {
    let mapping = function("mapping");
    assert!(mapping.transfers("return 0").is_empty());
    assert!(mapping.transfers("kept > 3").is_empty());
    let made: Vec<_> = mapping.transfers("value").into_iter().collect();
    assert!(made[0].1.starts_with("|item| {"), "{made:?}");

    let closure = mapping.closure();
    assert_eq!(
        closure.transfers("return 0"),
        BTreeSet::from([pair("return", "exit")])
    );
    assert!(closure.depends("kept > 3", "true", "return 0"));
    assert!(closure.depends("kept > 3", "false", "kept += 1"));
    assert_eq!(closure.standing(), "known", "{}", closure.reasons());
}

/// What a closure captures is written at the entry of its flow, as a parameter is at a
/// function's, and what it declares is written where it's declared. A write in its body reaches
/// the reads after it there.
#[test]
fn what_a_closure_captures_is_written_at_its_entry() {
    let closure = function("mapping").closure();
    let data = closure.data();

    assert!(data.contains(&pair("entry", "limit")), "{data:?}");
    assert!(data.contains(&pair("item", "item")), "{data:?}");
    assert!(data.contains(&pair("mut kept", "kept")), "{data:?}");
    // In the function's own flow the closure's node holds `limit`, and no read in the body does.
    let outside = function("mapping").data();
    let held =
        |(source, target): &(String, String)| source == "entry" && target.starts_with("|item|");
    assert!(outside.iter().any(held), "{outside:?}");
    assert!(!outside.contains(&pair("entry", "limit")), "{outside:?}");
}

#[test]
fn what_follows_an_early_return_depends_on_the_branch_it_did_not_take() {
    let early = function("early");

    assert!(early.depends("flag", "true", "return 11"));
    assert!(early.depends("flag", "false", "source()"));
    assert_eq!(early.standing(), "known", "{}", early.reasons());
    assert!(early.data().contains(&pair("entry", "flag")));
}

#[test]
fn both_operands_of_a_short_circuit_branch() {
    let short = function("short");

    assert!(short.depends("left", "true", "right"));
    assert!(short.depends("right", "true", "source()"));
    assert!(short.depends("left", "false", "22"));
    assert!(short.depends("right", "false", "22"));
}

#[test]
fn continue_and_the_end_of_the_body_repeat_a_loop_and_break_leaves_it() {
    let repeating = function("repeating");
    // The loop repeats from what it tests first, and rejoins at its own vertex.
    assert_eq!(repeating.loops(), vec![("index".to_owned(), 2)]);
    assert!(repeating.depends("index == 9", "true", "break"));
    assert!(repeating.depends("index < limit", "true", "index == 3"));
    let leaving: Vec<_> = repeating
        .edges_with("break")
        .into_iter()
        .filter(|edge| edge["loop_role"] == "loop_exit")
        .collect();
    assert_eq!(leaving.len(), 1);
}

#[test]
fn a_labeled_continue_repeats_the_loop_it_names() {
    let nested = function("nested");
    let continues = nested.edges_with("continue");
    let [continued] = continues.as_slice() else {
        panic!("one continue, not {continues:?}");
    };

    assert_eq!(continued["loop_role"], "back_edge");
    assert!(
        nested
            .text(continued["target"].as_str().unwrap())
            .starts_with("'all: for")
    );
    assert_eq!(nested.loops().len(), 2);
    assert_eq!(nested.standing(), "known", "{}", nested.reasons());
}

#[test]
fn a_failed_guard_falls_to_the_next_arm() {
    let selecting = function("selecting");
    let cases: Vec<_> = selecting.edges_with("case");

    assert_eq!(cases.len(), 4);
    assert!(
        cases
            .iter()
            .all(|edge| selecting.text(edge["source"].as_str().unwrap()) == "value")
    );
    let failed: Vec<_> = selecting
        .edges_with("false")
        .into_iter()
        .filter(|edge| selecting.text(edge["source"].as_str().unwrap()) == "n > 3")
        .collect();
    let [failed] = failed.as_slice() else {
        panic!("one way out of a failed guard, not {failed:?}");
    };
    // The next arm's pattern binds `n` first.
    assert_eq!(selecting.text(failed["target"].as_str().unwrap()), "n");
    assert!(selecting.depends("n > 3", "true", "n"));
}

fn unique_kind<'a>(record: &'a Value, kind: &str) -> &'a Value {
    let mut nodes = record["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["kind"] == kind);
    let node = nodes.next().unwrap();
    assert!(nodes.next().is_none());
    node
}

#[test]
fn a_failed_guard_retries_the_other_binding_before_the_default() {
    let observed = function("retry");
    let record = observed.record;
    let guard = unique_kind(record, "match_guard");
    let choices = unique_kind(record, "pattern_or");
    let subject = unique_kind(record, "tuple");
    let child = |id: &Value| {
        record["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == *id)
            .unwrap()
    };
    let first = child(&choices["children"][0]);
    let second = child(&choices["children"][1]);
    let root = unique_kind(record, "match");
    let wildcard = &child(&root["children"][2])["children"][0];
    let edges = observed.cfg["edges"].as_array().unwrap();
    let linked = |from: &Value, kind: &str, to: &Value| {
        edges
            .iter()
            .any(|e| e["source"] == *from && e["target"] == *to && e["kind"] == kind)
    };
    assert!(linked(&subject["id"], "case", &first["children"][0]));
    assert!(linked(&first["id"], "normal", &choices["id"]));
    assert!(linked(&second["id"], "normal", &choices["id"]));
    assert!(linked(&guard["children"][0], "false", &guard["id"]));
    assert!(linked(&guard["id"], "case", &second["children"][0]));
    assert!(linked(&guard["id"], "default", wildcard));
    assert!(!linked(&subject["id"], "default", wildcard));
    assert_eq!(observed.edges_with("case").len(), 2);
    assert!(observed.loops().is_empty());
    let skipped = function("refutable");
    let wrapper = &unique_kind(skipped.record, "match_guard")["id"];
    assert!(
        skipped.cfg["edges"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["source"] != *wrapper && e["target"] != *wrapper)
    );
}

#[test]
fn a_guarded_last_arm_is_not_a_default_even_for_an_empty_type() {
    // By-value Infallible is exhaustive without any unguarded arm.
    let observed = function("guarded_empty");
    let nodes = observed.record["nodes"].as_array().unwrap();
    let guards = nodes.iter().filter(|node| node["kind"] == "match_guard");
    assert_eq!(guards.count(), 2);
    assert!(observed.edges_with("default").is_empty());
    assert_eq!(function("refutable").edges_with("default").len(), 1);
}

#[test]
fn guarded_refutable_pairs_can_reach_default_without_running_the_guard() {
    for name in ["named_pairs", "nested_pairs"] {
        let observed = function(name);
        let choices = observed.transfers("(left, right)");
        assert!(choices.contains(&("default".into(), "_".into())), "{name}");
        let guard = unique_kind(observed.record, "match_guard");
        let fallback = observed.edges_with("default");
        assert_eq!(fallback.len(), 1, "{name}");
        assert_ne!(fallback[0]["source"], guard["id"], "{name}");
    }
}

#[test]
fn a_question_mark_returns_or_continues() {
    let question = function("question");
    let leaving = question.transfers("value?");

    assert!(leaving.contains(&("return".to_owned(), "exit".to_owned())));
    assert!(leaving.iter().any(|(kind, _)| kind == "normal"));
    assert!(question.depends("value?", "normal", "Ok(inner + 1)"));
}

#[test]
fn a_let_else_binds_or_diverges_and_a_let_chain_binds_only_when_it_holds() {
    let elsewise = function("elsewise");
    assert!(elsewise.depends(
        "let Some(inner) = value else { return 44 };",
        "false",
        "return 44"
    ));
    assert!(elsewise.depends(
        "let Some(inner) = value else { return 44 };",
        "true",
        "inner"
    ));

    let chained = function("chained");
    assert!(chained.depends("let Some(inner) = value", "true", "flag"));
    assert!(chained.depends("flag", "true", "inner"));
    assert!(chained.depends("let Some(inner) = value", "false", "55"));
}

#[test]
fn whatever_leaves_a_loop_is_marked_as_leaving_it() {
    let leaving = function("leaving");
    let roles = |kind: &str| -> Vec<&Value> {
        leaving
            .edges_with(kind)
            .into_iter()
            .map(|edge| &edge["loop_role"])
            .collect()
    };

    assert_eq!(
        roles("return"),
        vec!["loop_exit", "loop_exit"],
        "return and ?"
    );
    assert_eq!(
        roles("break"),
        vec!["loop_exit"],
        "a break out of a block around a loop"
    );
    assert_eq!(
        function("labeled").edges_with("break")[0].get("loop_role"),
        None,
        "a break out of a block with no loop in it"
    );
}

#[test]
fn a_panic_ends_its_path_without_reaching_the_exit() {
    let panicking = function("panicking");

    assert!(panicking.depends("flag", "false", "source()"));
    assert!(
        panicking.record["cfg"]["edges"]
            .as_array()
            .unwrap()
            .iter()
            .all(|edge| !(edge["target"] == "exit"
                && panicking
                    .text(edge["source"].as_str().unwrap())
                    .starts_with("panic!")))
    );
    assert_eq!(panicking.edges_with("return").len(), 0);
}

#[test]
fn a_loop_nothing_leaves_never_reaches_the_exit() {
    let endless = function("endless");
    let exits = endless.record["cfg"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|edge| edge["target"] == "exit")
        .count();

    assert_eq!(exits, 0);
    assert_eq!(endless.loops().len(), 1);
}

#[test]
fn a_labeled_block_is_where_its_break_lands() {
    let labeled = function("labeled");
    let breaks = labeled.edges_with("break");
    let [broke] = breaks.as_slice() else {
        panic!("one break, not {breaks:?}");
    };

    assert!(
        labeled
            .text(broke["target"].as_str().unwrap())
            .starts_with("'done: {")
    );
    assert!(broke.get("loop_role").is_none());
}

#[test]
fn a_read_sees_the_last_write_of_each_path() {
    let overwriting = function("overwriting");
    assert!(overwriting.data().contains(&pair("value", "value")));
    assert!(!overwriting.data().contains(&pair("mut value", "value")));

    let joining = function("joining");
    assert!(joining.data().contains(&pair("mut value", "value")));
    assert!(joining.data().contains(&pair("value", "value")));

    let updating = function("updating");
    assert!(updating.data().contains(&pair("mut value", "value")));
    assert_eq!(updating.standing(), "known", "{}", updating.reasons());
}

#[test]
fn what_a_borrow_or_capture_can_change_is_marked_approximate() {
    for (name, symbol) in [
        ("borrowing", "value"),
        ("pushing", "items"),
        ("closing", "count"),
    ] {
        let function = function(name);
        assert_eq!(function.standing(), "approximated", "{name}");
        assert!(
            function.reasons().contains(symbol),
            "{}",
            function.reasons()
        );
        assert!(
            function.derived["data"]
                .as_array()
                .unwrap()
                .iter()
                .any(|edge| edge["approximate"] == true),
            "{name}"
        );
    }
    let fields = function("fields");
    assert_eq!(fields.standing(), "approximated");
    assert!(fields.reasons().contains("in part"), "{}", fields.reasons());
    // Only the frontend's own statement of unwinding is left to assume.
    assert_eq!(fields.derived["assumptions"].as_array().unwrap().len(), 1);
}

#[test]
fn an_async_function_has_a_flow_and_its_return_stays_inside_it() {
    let sleeping = function("sleeping");

    assert!(sleeping.depends("flag", "true", "return 88"));
    assert!(sleeping.depends("flag", "false", "other()"));
    let returns = sleeping.edges_with("return");
    assert!(!returns.is_empty());
    assert!(returns.iter().all(|edge| edge["target"] != "exit"));
    // `.await` polls until the future is ready.
    assert_eq!(sleeping.loops().len(), 1);
}

#[test]
fn what_an_async_body_writes_reaches_what_it_reads() {
    let counting = function("counting");
    let data = counting.data();

    // The update keeps counting up, and what is assigned in the loop reaches the end.
    assert!(
        data.contains(&pair("tries", "tries < limit")) || data.contains(&pair("tries", "tries"))
    );
    assert!(data.contains(&pair("last", "last")), "{data:?}");
    assert!(data.contains(&pair("mut last", "last")), "{data:?}");
    assert_eq!(counting.standing(), "known", "{}", counting.reasons());

    let gathering = function("gathering");
    assert_eq!(gathering.standing(), "approximated");
    assert!(
        gathering.reasons().contains("items"),
        "{}",
        gathering.reasons()
    );
}

#[test]
fn every_assignment_records_a_write_of_its_target() {
    for row in emitted().flow["functions"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        let record = function(name).record;
        let nodes = record["nodes"].as_array().unwrap();
        let targets = nodes
            .iter()
            .filter(|node| node["synthetic"] != true)
            .filter(|node| {
                matches!(
                    node["kind"].as_str(),
                    Some("assignment" | "compound_assignment")
                )
            })
            .filter_map(|node| node["children"][0].as_str());
        for target in targets {
            let identifier = nodes
                .iter()
                .any(|node| node["id"] == target && node["kind"] == "identifier");
            let written = record["accesses"]
                .as_array()
                .unwrap()
                .iter()
                .any(|access| access["node"] == target && access["mode"] != "read");
            assert!(!identifier || written, "{name}: {target} is only read");
        }
    }
}

/// A constant block runs where it is written, so what it writes reaches what it reads.
#[test]
fn a_constant_block_writes_what_it_assigns() {
    let settled = function("settled");
    assert_eq!(
        settled.modes(),
        [
            pair("mut step", "write"),
            pair("step", "read"),
            pair("step", "write")
        ]
    );
    assert_eq!(settled.data(), BTreeSet::from([pair("step", "step")]));
    assert_eq!(settled.standing(), "known", "{}", settled.reasons());
}

/// What it changes in place or lends is recorded as it is outside one.
#[test]
fn a_constant_block_s_accesses_are_those_of_a_body() {
    let (early, later) = (function("settling"), function("settling_later"));
    let changed = pair("step", "read_write");
    let changes = early.modes().into_iter().filter(|mode| *mode == changed);
    assert_eq!(changes.count(), 2, "{:?}", early.modes());
    assert_eq!(early.modes(), later.modes());
    assert_eq!(early.data(), later.data());
    assert_eq!(early.standing(), later.standing());
}

/// Inline assembly isn't in the tree, so neither is what a constant operand of it writes.
#[test]
fn a_constant_the_tree_leaves_out_has_no_accesses() {
    assert_eq!(function("embedding").modes(), []);
}

#[test]
fn a_destructuring_assignment_writes_each_place_after_its_value() {
    let swapping = function("swapping");

    assert!(
        swapping
            .transfers("(b, a)")
            .contains(&("normal".to_owned(), "a".to_owned()))
    );
    assert!(swapping.data().contains(&pair("a", "a")));
    assert!(swapping.data().contains(&pair("mut b", "b")));
}

#[test]
fn an_overloaded_compound_assignment_runs_its_operands_in_written_order() {
    let appending = function("appending");

    assert!(
        appending
            .transfers("text")
            .contains(&("normal".to_owned(), "\"x\"".to_owned()))
    );
    assert!(appending.data().contains(&pair("entry", "text")));
}

#[test]
fn every_read_in_the_fixture_has_a_definition_that_reaches_it() {
    let emitted = emitted();
    for row in emitted.flow["functions"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        let record = function(name).record;
        let vertices: BTreeSet<&str> = record["cfg"]["edges"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|edge| {
                [
                    edge["source"].as_str().unwrap(),
                    edge["target"].as_str().unwrap(),
                ]
            })
            .collect();
        let seen: BTreeSet<(&str, &str)> = row["flow"]["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|edge| {
                (
                    edge["target"].as_str().unwrap(),
                    edge["symbol"].as_str().unwrap(),
                )
            })
            .collect();
        for access in record["accesses"].as_array().unwrap() {
            let (node, symbol) = (
                access["node"].as_str().unwrap(),
                access["symbol"].as_str().unwrap(),
            );
            if access["mode"] != "write" && vertices.contains(node) {
                assert!(
                    seen.contains(&(node, symbol)),
                    "{name}: {node} reads {symbol}"
                );
            }
        }
    }
}

#[test]
fn function_selection_narrows_the_report_and_text_states_each_standing() {
    let directory = clone_workspace();
    std::fs::write(
        directory.path().join("src/lib.rs"),
        "pub fn only() {}\npub fn other() {}\n",
    )
    .unwrap();
    let out = directory.path().join("cpg");
    let emit = rstyle(
        directory.path(),
        &["rstyle", "cpg", "emit", "--out", out.to_str().unwrap()],
    );
    assert_eq!(emit.status.code(), Some(0), "{emit:?}");
    let paths = documents_in(&out);
    let mut arguments = vec!["rstyle", "cpg", "flow", "--function", "only"];
    arguments.extend(paths.iter().map(String::as_str));

    let output = rstyle(directory.path(), &arguments);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("Known  only"), "{text}");
    assert!(text.contains("1 functions"), "{text}");
    assert!(!text.contains("other"), "{text}");
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn assembly_reads_destructured_inputs_before_dispatch_but_does_not_certify_entries() {
    let plain = function("sum_pair");
    assert_eq!(
        plain.derived["parameter_entries"]
            .as_object()
            .unwrap()
            .len(),
        2
    );
    let body = function("split_pair");
    super::parameter_parts::check_parts(body.record, json!([[[0], [1]], [[]]]));
    assert!(body.derived.get("parameter_entries").is_none());
    assert_eq!(
        body.data(),
        BTreeSet::from([
            pair("entry", "first"),
            pair("entry", "second"),
            pair("entry", "stop")
        ])
    );
    assert_eq!(
        body.transfers("first"),
        BTreeSet::from([pair("normal", "stop")])
    );
    assert_eq!(
        body.transfers("return 7"),
        BTreeSet::from([pair("return", "exit")])
    );
    check_assembly_path(&body);
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn check_assembly_path(body: &Function) {
    let branches = body.edges_with("case");
    assert_eq!(branches.len(), 1);
    let site = &branches[0]["source"];
    let label = &branches[0]["target"];
    assert_eq!(body.text(label.as_str().unwrap()), "{}");
    let edges = body.cfg["edges"].as_array().unwrap();
    assert_eq!(
        edges.iter().filter(|edge| &edge["source"] == site).count(),
        1
    );
    let normal = input_path(body, "false");
    let index = normal.iter().position(|id| id == site).unwrap();
    assert_eq!(normal[index + 1], *label);
    assert_eq!(
        body.text(normal[index - 1].as_str().unwrap()),
        "if stop { return 7; } else { second }"
    );
    assert_eq!(normal[normal.len() - 2], body.record["root"]);
    assert_eq!(body.text(normal[normal.len() - 3].as_str().unwrap()), "5");
    let early = input_path(body, "true");
    assert!(!early.contains(site));
    assert_eq!(
        body.text(early[early.len() - 2].as_str().unwrap()),
        "return 7"
    );
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn input_path(body: &Function, outcome: &str) -> Vec<Value> {
    let edges = body.cfg["edges"].as_array().unwrap();
    let mut path = vec![json!("entry")];
    while path.last().unwrap() != "exit" {
        let current = path.last().unwrap();
        let mut choices = edges
            .iter()
            .filter(|edge| edge["source"] == *current)
            .filter(|edge| {
                !matches!(edge["kind"].as_str(), Some("true" | "false")) || edge["kind"] == outcome
            });
        let next = &choices.next().unwrap()["target"];
        assert!(choices.next().is_none() && !path.contains(next));
        path.push(next.clone());
    }
    let names: Vec<_> = path
        .iter()
        .map(|id| body.text(id.as_str().unwrap()))
        .collect();
    assert_eq!(&names[1..3], ["first", "stop"]);
    assert_eq!(names[3], if outcome == "true" { "7" } else { "second" });
    path
}
