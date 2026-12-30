use super::*;
use crate::cpg::layout::{self, Parsed};
use crate::runtime_bounds::contracts::{
    ElementAccesses, IntegerOutcomes, Overflow, PureExpressions, RequiredConstants,
};
use serde_json::Value;

const ALL: Demand = Demand {
    graphs: true,
    bounds: true,
    flow: true,
    values: false,
    defects: true,
};

fn example() -> Value {
    serde_json::from_str(include_str!("../../testdata/example.cpg.json")).unwrap()
}

fn document(value: &Value) -> Document {
    layout::bundle(vec![value.clone()]).unwrap()
}

fn keys(value: &Value) -> Vec<Option<String>> {
    let document = document(value);
    let unit = document.unit.as_ref().unwrap();
    Keys::new(&document, unit, "scope", ALL).each(unit.functions.as_deref().unwrap())
}

fn texts(records: &[Record]) -> Vec<String> {
    records.iter().map(|record| format!("{record:?}")).collect()
}

/// The example's file with `from` written as `to`, which must be as long.
fn rewritten(value: &Value, from: &str, to: &str) -> Value {
    assert_eq!(from.len(), to.len());
    let mut value = value.clone();
    let content = value["unit"]["files"][0]["content"].as_str().unwrap();
    assert_eq!(content.matches(from).count(), 1, "{from}");
    value["unit"]["files"][0]["content"] = content.replace(from, to).into();
    value
}

#[test]
fn every_fixture_s_records_read_back_as_they_were_derived() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/cpg/testdata");
    let mut read = 0;
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if !path.to_string_lossy().ends_with(".cpg.json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let Ok(Parsed::Bundled(document)) = layout::parse(&text) else {
            continue;
        };
        let Ok(records) = records::records_with_gaps(&document, ALL) else {
            continue;
        };
        for record in records {
            let back = decoded(&encoded(&record).unwrap(), record.wording).unwrap();
            assert_eq!(
                format!("{back:?}"),
                format!("{record:?}"),
                "{}",
                path.display()
            );
            read += 1;
        }
    }
    assert!(read > 100, "{read}");
}

#[test]
fn a_second_run_reads_every_record_back() {
    let store = tempfile::tempdir().unwrap();
    let document = document(&example());
    let derived = records::records(&document, ALL).unwrap();

    let first = FunctionFacts::new(store.path(), "build", ALL, false);
    assert_eq!(
        texts(&first.records(&document, None).unwrap()),
        texts(&derived)
    );
    let counts = first.finish().unwrap();
    assert_eq!((counts.reused, counts.derived), (0, derived.len()));

    for verify in [false, true] {
        let again = FunctionFacts::new(store.path(), "build", ALL, verify);
        assert_eq!(
            texts(&again.records(&document, None).unwrap()),
            texts(&derived)
        );
        assert_eq!(again.finish().unwrap().reused, derived.len());
    }
}

#[test]
fn a_run_manifest_reads_whole_documents_and_refuses_anything_else() {
    let store = tempfile::tempdir().unwrap();
    let document = document(&with_a_twin());
    let derived = records::records(&document, ALL).unwrap();
    let functions = |records: &[Record]| -> Vec<String> {
        records
            .iter()
            .map(|record| record.function.clone())
            .collect()
    };
    let facts = FunctionFacts::new(store.path(), "build", ALL, false);
    facts.records(&document, Some("sha256:a")).unwrap();
    let whole = facts.finish().unwrap().manifest;
    let (records, packs) = records_in_manifest(store.path(), &whole).unwrap();
    assert_eq!((functions(&records), packs), (functions(&derived), 1));

    // Without its stored bytes a document isn't kept whole: its pack lacks the twins.
    let facts = FunctionFacts::new(store.path(), "another", ALL, false);
    facts.records(&document, None).unwrap();
    let partial = facts.finish().unwrap().manifest;
    let objects = Objects::new(&store.path().join("objects"));
    let mut legacy: Value = serde_json::from_slice(&objects.get(&whole).unwrap()).unwrap();
    legacy.as_object_mut().unwrap().remove("demand");
    let old = objects.put(legacy.to_string().as_bytes()).unwrap();
    let (basic, _, demand) = records_and_demand_in_manifest(store.path(), &old, None).unwrap();
    assert_eq!(demand, Demand::default());
    assert_eq!(functions(&basic), functions(&derived));
    let text = objects.put(b"RSFACT").unwrap();
    let other = objects.put(br#"{"schema": "other"}"#).unwrap();
    let unread = json!({
        "schema": FACTS_MANIFEST_SCHEMA,
        "maps": {DOCUMENTS: {"key": {"pack": text}}},
        "objects": [text],
    });
    let unread = objects.put(unread.to_string().as_bytes()).unwrap();
    for (manifest, reason) in [
        (&partial, "is not a whole document's"),
        (&text, "is not a facts manifest:"),
        (&other, "is not a facts manifest this reads"),
        (&unread, "facts pack"),
    ] {
        let error = records_in_manifest(store.path(), manifest).unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
}

#[test]
fn a_manifest_with_invalid_demand_is_rejected() {
    let store = tempfile::tempdir().unwrap();
    let objects = Objects::new(&store.path().join("objects"));
    let invalid = json!({"schema": FACTS_MANIFEST_SCHEMA, "demand": {"flow": "yes"}});
    let name = objects.put(invalid.to_string().as_bytes()).unwrap();
    let error = records_in_manifest(store.path(), &name).unwrap_err();
    assert!(error.contains("invalid facts demand"), "{error}");
}

#[test]
fn another_build_or_demand_reads_none_of_them() {
    let store = tempfile::tempdir().unwrap();
    let document = document(&example());
    let first = FunctionFacts::new(store.path(), "build", ALL, false);
    first.records(&document, None).unwrap();
    first.finish().unwrap();

    let fewer = Demand {
        defects: false,
        ..ALL
    };
    let values = Demand {
        values: true,
        ..ALL
    };
    for (build, demand) in [("another", ALL), ("build", fewer), ("build", values)] {
        let other = FunctionFacts::new(store.path(), build, demand, false);
        let records = other.records(&document, None).unwrap();
        assert_eq!(
            texts(&records),
            texts(&records::records(&document, demand).unwrap())
        );
        assert_eq!(other.finish().unwrap().reused, 0);
    }
}

#[test]
fn a_function_whose_facts_fail_fails_its_document_as_deriving_it_does() {
    let mut value = example();
    let function = &mut value["unit"]["functions"][0];
    function["span"]["end"] = json!(function["signature"]["span"]["start"].as_u64().unwrap() - 1);
    let document = document(&value);
    let store = tempfile::tempdir().unwrap();
    let facts = FunctionFacts::new(store.path(), "build", Demand::default(), false);

    let expected = records::records(&document, Demand::default()).unwrap_err();
    assert_eq!(facts.records(&document, None).unwrap_err(), expected);
}

#[test]
fn a_store_that_lost_or_spoiled_its_packs_derives_again() {
    let store = tempfile::tempdir().unwrap();
    let document = document(&example());
    let derived = texts(&records::records(&document, ALL).unwrap());
    let kept = |store: &Path| {
        let facts = FunctionFacts::new(store, "build", ALL, false);
        let records = facts.records(&document, None).unwrap();
        (texts(&records), facts.finish().unwrap())
    };
    kept(store.path());
    let packs: Vec<PathBuf> = packs_in(store.path());
    assert_eq!(packs.len(), 1);

    // A pack whose texts no longer decompress is derived again whole.
    let mut bytes = std::fs::read(&packs[0]).unwrap();
    bytes[MAGIC.len() + FORMAT.len() + 8] ^= 0xff;
    std::fs::write(&packs[0], &bytes).unwrap();
    let (records, counts) = kept(store.path());
    assert_eq!(records, derived);
    assert_eq!((counts.reused, counts.derived), (0, 3));
    // The pack made again is the one that was spoiled, and is written again.
    assert_eq!(packs_in(store.path()), packs);
    assert_eq!(kept(store.path()).1.reused, 3);

    // A text that no longer reads as a record is derived again; the others still read.
    let (entries, texts) = unpacked(&std::fs::read(&packs[0]).unwrap()).unwrap();
    let mut frames: Frames = entries
        .iter()
        .map(|(key, place)| (key.clone(), text_at(&texts, *place).unwrap().to_vec()))
        .collect();
    frames[0].1 = br#"{"not": "a record"}"#.to_vec();
    let unit = &document.unit.as_ref().unwrap().id;
    std::fs::write(&packs[0], pack(unit, frames).unwrap()).unwrap();
    let (records, counts) = kept(store.path());
    assert_eq!(records, derived);
    assert_eq!((counts.reused, counts.derived), (2, 1));
    assert_eq!(packs_in(store.path()), packs);
    assert_eq!(kept(store.path()).1.reused, 3);

    // A pack that's gone, or isn't one, reads as holding nothing.
    for spoiled in [None, Some(b"not a pack".to_vec())] {
        for pack in packs_in(store.path()) {
            match &spoiled {
                Some(bytes) => std::fs::write(&pack, bytes).unwrap(),
                None => std::fs::remove_file(&pack).unwrap(),
            }
        }
        let (records, counts) = kept(store.path());
        assert_eq!(records, derived);
        assert_eq!(counts.reused, 0);
    }
}

#[test]
fn a_changed_document_over_a_spoiled_pack_keeps_a_pack_of_its_own() {
    let store = tempfile::tempdir().unwrap();
    let kept = |document: &Document| {
        let facts = FunctionFacts::new(store.path(), "build", ALL, false);
        let records = facts.records(document, None).unwrap();
        (texts(&records), facts.finish().unwrap())
    };
    kept(&document(&example()));
    let packs = packs_in(store.path());
    let mut bytes = std::fs::read(&packs[0]).unwrap();
    bytes[MAGIC.len() + FORMAT.len() + 8] ^= 0xff;
    std::fs::write(&packs[0], &bytes).unwrap();

    // The pack's texts no longer read and the last function changed, so the pack the document
    // makes is another than the spoiled one, which the map no longer names.
    let mut value = example();
    value["unit"]["functions"][2]["nodes"][0]["original_kind"] = "Changed".into();
    let changed = document(&value);
    let (records, counts) = kept(&changed);
    assert_eq!(records, texts(&records::records(&changed, ALL).unwrap()));
    assert_eq!((counts.reused, counts.derived), (0, 3));
    assert_eq!(packs_in(store.path()).len(), 2);
    assert_eq!(kept(&changed).1.reused, 3);
}

#[test]
fn a_document_with_no_function_to_keep_writes_no_pack_unless_kept_whole() {
    let mut value = example();
    let functions = value["unit"]["functions"].as_array_mut().unwrap();
    functions.truncate(1);
    let mut twin = functions[0].clone();
    twin["id"] = "fn:twin".into();
    functions.push(twin);
    let document = document(&value);
    let derived = texts(&records::records(&document, ALL).unwrap());
    let store = tempfile::tempdir().unwrap();
    for _ in 0..2 {
        let facts = FunctionFacts::new(store.path(), "build", ALL, false);
        assert_eq!(texts(&facts.records(&document, None).unwrap()), derived);
        let counts = facts.finish().unwrap();
        assert_eq!((counts.reused, counts.derived), (0, 2));
    }
    assert!(packs_in(store.path()).is_empty());

    // Kept whole, the document's pack holds both, to read back without deriving either.
    let facts = FunctionFacts::new(store.path(), "build", ALL, false);
    facts.records(&document, Some("sha256:twins")).unwrap();
    facts.finish().unwrap();
    let again = FunctionFacts::new(store.path(), "build", ALL, false);
    let kept = again.kept_document("sha256:twins").unwrap();
    assert_eq!(texts(&kept.records), derived);
}

#[test]
fn a_function_short_of_its_syntax_reads_back_with_why() {
    let mut value = example();
    let nodes = value["unit"]["functions"][2]["nodes"]
        .as_array_mut()
        .unwrap();
    let ten = nodes
        .iter_mut()
        .find(|node| node["id"] == "count.ten")
        .unwrap();
    ten["kind"] = "unsupported".into();
    let document = document(&value);
    let record = records::records(&document, ALL).unwrap().remove(2);
    assert!(record.syntax_gap.is_some());
    let text = encoded(&record).unwrap();
    let back = decoded(&text, record.wording).unwrap();
    assert_eq!(format!("{back:?}"), format!("{record:?}"));

    // A reason this build doesn't give doesn't read.
    let mut unknown: Value = serde_json::from_slice(&text).unwrap();
    unknown["syntax_gap"] = "A reason no build gives".into();
    let error = decoded(unknown.to_string().as_bytes(), record.wording).unwrap_err();
    assert!(
        error.contains("no syntax gap reads A reason no build gives"),
        "{error}"
    );
}

/// The facts packs among a store's objects, whatever else a run keeps there, such as its facts
/// manifest.
fn packs_in(store: &Path) -> Vec<PathBuf> {
    let objects = store.join("objects");
    let found = if objects.exists() {
        walk(&objects)
    } else {
        Vec::new()
    };
    let pack = |path: &PathBuf| std::fs::read(path).unwrap().starts_with(MAGIC);
    found.into_iter().filter(pack).collect()
}

fn walk(directory: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        match path.is_dir() {
            true => found.extend(walk(&path)),
            false => found.push(path),
        }
    }
    found
}

#[test]
fn verifying_refuses_a_kept_record_that_differs_and_says_where() {
    let document = document(&example());
    let records = records::records(&document, ALL).unwrap();
    let mut changed = records[0].clone();
    changed.root = "elsewhere".into();

    assert!(same(&records[0], &records[0].clone(), "key").is_ok());
    let error = same(&changed, &records[0], "key").unwrap_err();
    assert!(
        error.contains("differ from what deriving it again gives"),
        "{error}"
    );
    assert!(error.contains("elsewhere"), "{error}");
}

#[test]
fn a_key_is_the_same_for_the_same_document() {
    let keys = keys(&example());
    assert!(keys.iter().all(Option::is_some));
    assert_eq!(keys, self::keys(&example()));
    let distinct: BTreeSet<&Option<String>> = keys.iter().collect();
    assert_eq!(distinct.len(), keys.len());
}

#[test]
fn a_function_s_own_change_changes_its_key_alone() {
    let mut value = example();
    value["unit"]["functions"][2]["nodes"][0]["original_kind"] = "Changed".into();
    let (before, after) = (keys(&example()), keys(&value));
    assert_eq!(before[..2], after[..2]);
    assert_ne!(before[2], after[2]);
}

#[test]
fn a_change_to_the_tables_or_the_document_changes_every_key() {
    let mut types = example();
    types["unit"]["types"][1]["spelling"] = "u64".into();
    let mut files = example();
    files["unit"]["files"][0]["path"] = "src/other.rs".into();
    let mut producer = example();
    producer["producer"]["version"] = "2".into();
    let before = keys(&example());
    for changed in [types, files, producer] {
        let after = keys(&changed);
        assert!(before.iter().zip(&after).all(|(a, b)| a != b), "{after:?}");
    }
}

#[test]
fn where_a_definition_is_written_is_not_read() {
    let mut moved = example();
    moved["unit"]["definitions"][0]["span"]["start"] = json!(1);
    assert_eq!(keys(&moved), keys(&example()));
}

#[test]
fn a_function_reads_its_own_text_and_the_lines_above_it_but_nothing_below() {
    let before = keys(&example());
    // Inside `count`, the last function: only its key reads it.
    let inside = keys(&rewritten(
        &example(),
        "let mut total = 0;",
        "let mut total = 0 ",
    ));
    assert_eq!(before[..2], inside[..2]);
    assert_ne!(before[2], inside[2]);
    // Inside `larger`, the first function: `top` and `count` start within the lines searched
    // above them for a comment, so theirs read it too.
    let above = keys(&rewritten(&example(), "a.max(b)", "a.max(c)"));
    assert!(before.iter().zip(&above).all(|(a, b)| a != b));
    // Past the end of the last function, nothing reads it.
    let mut appended = example();
    let content = appended["unit"]["files"][0]["content"]
        .as_str()
        .unwrap()
        .to_owned();
    appended["unit"]["files"][0]["content"] = format!("{content}\n// later\n").into();
    assert_eq!(keys(&appended), before);
}

#[test]
fn a_file_with_no_text_is_read_as_having_none() {
    let value = example();
    let document = document(&value);
    let unit = document.unit.as_ref().unwrap();
    let keys = Keys::new(&document, unit, "scope", ALL);
    assert!(
        keys.window("file:lib", None, (0, 1))
            .contains("has no content")
    );
}

#[test]
fn a_span_in_a_file_the_document_does_not_hold_reads_no_text() {
    let mut value = example();
    value["unit"]["functions"][2]["nodes"][0]["span"]["file"] = "file:elsewhere".into();
    let (before, after) = (keys(&example()), keys(&value));
    assert_eq!(before[..2], after[..2]);
    assert!(after[2].is_some());
    assert_ne!(before[2], after[2]);
}

#[test]
fn functions_that_share_an_identity_are_never_kept() {
    let mut value = example();
    let functions = value["unit"]["functions"].as_array_mut().unwrap();
    let mut twin = functions[0].clone();
    twin["id"] = "fn:twin".into();
    functions.push(twin);
    let keys = keys(&value);
    assert_eq!(keys[0], None);
    assert_eq!(keys[3], None);
    assert!(keys[1].is_some() && keys[2].is_some());

    let mut unnamed = example();
    unnamed["unit"]["functions"][0]["definition"] = "def:nothing".into();
    let document = layout::bundle(vec![unnamed]).unwrap();
    let unit = document.unit.as_ref().unwrap();
    let function = &unit.functions.as_deref().unwrap()[0];
    assert_eq!(Keys::new(&document, unit, "scope", ALL).key(function), None);
}

#[test]
fn a_facts_pack_lists_where_each_key_s_text_lies() {
    let frames = vec![
        (Some("a".to_owned()), vec![1, 2, 3]),
        (None, vec![5, 6]),
        (Some("b".to_owned()), vec![4]),
    ];
    let bytes = pack("unit:t", frames).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("pack");
    std::fs::write(&path, &bytes).unwrap();
    let index = pack_index(&path).unwrap();
    let expected = [
        (Some("a".to_owned()), [0, 3]),
        (None, [3, 2]),
        (Some("b".to_owned()), [5, 1]),
    ];
    assert_eq!(index, expected);
    let (entries, texts) = unpacked(&bytes).unwrap();
    assert_eq!(entries, expected);
    assert_eq!(texts, [1, 2, 3, 5, 6, 4]);
    assert_eq!(text_at(&texts, [3, 2]), Some([5, 6].as_slice()));
    assert_eq!(text_at(&texts, [5, 2]), None);
    // A pack of the version before, which compressed each text alone, isn't read.
    let mut older = bytes.clone();
    older[MAGIC.len()] = 0;
    assert!(
        unpacked(&older)
            .unwrap_err()
            .contains("not a facts pack this reads")
    );
    // One too short to hold its footer doesn't read either.
    let error = unpacked(&bytes[..MAGIC.len() + FORMAT.len() + 2]).unwrap_err();
    assert!(error.starts_with("a facts pack: "), "{error}");

    let mut unended = bytes.clone();
    let at = unended.len() - 1;
    unended[at] = b'?';
    std::fs::write(&path, &unended).unwrap();
    assert!(pack_index(&path).unwrap_err().contains("index's place"));

    let other = json!({"schema": "another", "functions": []});
    assert!(index_entries(other.to_string().as_bytes()).is_err());
    let unplaced = json!({"schema": FACTS_SCHEMA, "functions": [["a", 1]]});
    assert!(index_entries(unplaced.to_string().as_bytes()).is_err());
    let unlisted = json!({"schema": FACTS_SCHEMA});
    assert!(index_entries(unlisted.to_string().as_bytes()).is_err());
}

#[test]
fn a_run_with_another_demand_than_its_facts_is_refused() {
    let store = tempfile::tempdir().unwrap();
    let facts = FunctionFacts::new(store.path(), "build", ALL, false);
    let pool = crate::cpg::Pool {
        workers: 1,
        demand: Demand::default(),
        on_failure: &|| {},
        on_document: &|_| {},
        on_records: &crate::cpg::keep_records,
        order: crate::cpg::Order::Canonical,
        facts: Some(&facts),
    };
    let jobs = [Ok(example())];
    let error = crate::cpg::pooled_records(jobs, |_, d| Parsed::from_json(&d), &pool).unwrap_err();
    assert!(error.contains("the store's facts are for"), "{error}");
}

#[test]
fn a_pool_with_a_store_gives_what_one_without_gives() {
    let store = tempfile::tempdir().unwrap();
    let pooled = |facts: Option<&FunctionFacts>| {
        let pool = crate::cpg::Pool {
            workers: 2,
            demand: ALL,
            on_failure: &|| {},
            on_document: &|_| {},
            on_records: &crate::cpg::keep_records,
            order: crate::cpg::Order::Canonical,
            facts,
        };
        let mut other = example();
        other["unit"]["id"] = "unit:other".into();
        let jobs = [Ok(example()), Ok(other)];
        let records = crate::cpg::pooled_records(jobs, |_, d| Parsed::from_json(&d), &pool);
        texts(&records.unwrap())
    };
    let expected = pooled(None);
    for reused in [0, expected.len()] {
        let facts = FunctionFacts::new(store.path(), "build", ALL, false);
        assert_eq!(pooled(Some(&facts)), expected);
        assert_eq!(facts.finish().unwrap().reused, reused);
    }
}

/// The example with a twin of its first function, which shares its identity, so neither has a
/// key and both are derived every time a document is read by function.
fn with_a_twin() -> Value {
    let mut value = example();
    let functions = value["unit"]["functions"].as_array_mut().unwrap();
    let mut twin = functions[0].clone();
    twin["id"] = "fn:twin".into();
    functions.push(twin);
    value
}

#[test]
fn a_document_kept_whole_reads_back_as_deriving_it_gives() {
    let store = tempfile::tempdir().unwrap();
    let document = document(&with_a_twin());
    let derived = texts(&records::records(&document, ALL).unwrap());
    let first = FunctionFacts::new(store.path(), "build", ALL, false);
    assert!(first.kept_document("sha256:a").is_none());
    assert_eq!(
        texts(&first.records(&document, Some("sha256:a")).unwrap()),
        derived
    );
    first.finish().unwrap();

    let again = FunctionFacts::new(store.path(), "build", ALL, false);
    let kept = again.kept_document("sha256:a").unwrap();
    assert_eq!(kept.unit, document.unit.as_ref().unwrap().id);
    assert_eq!(texts(&kept.records), derived);
    assert!(again.kept_document("sha256:b").is_none());
    assert_eq!(again.finish().unwrap().reused, derived.len());

    // Another build reads none of it, and a run that verifies derives every document again.
    for (build, verify) in [("another", false), ("build", true)] {
        let other = FunctionFacts::new(store.path(), build, ALL, verify);
        assert!(other.kept_document("sha256:a").is_none());
    }
}

#[test]
fn a_run_that_reads_a_document_whole_still_lists_its_pack_for_its_unit() {
    let store = tempfile::tempdir().unwrap();
    let document = document(&with_a_twin());
    let derived = records::records(&document, ALL).unwrap();
    let first = FunctionFacts::new(store.path(), "build", ALL, false);
    first.records(&document, Some("sha256:a")).unwrap();
    first.finish().unwrap();
    let whole = FunctionFacts::new(store.path(), "build", ALL, false);
    whole.kept_document("sha256:a").unwrap();
    whole.finish().unwrap();

    // Read by function, as when its bytes changed, the document reuses every keyed function.
    let by_function = FunctionFacts::new(store.path(), "build", ALL, false);
    let records = by_function.records(&document, None).unwrap();
    assert_eq!(texts(&records), texts(&derived));
    let counts = by_function.finish().unwrap();
    assert_eq!((counts.reused, counts.derived), (derived.len() - 2, 2));
}

#[test]
fn a_kept_document_reads_only_when_its_entry_and_pack_do() {
    let store = tempfile::tempdir().unwrap();
    let facts = || FunctionFacts::new(store.path(), "build", ALL, false);
    let mut empty = example();
    empty["unit"]["functions"] = json!([]);
    let keep = |value: &Value, digest: &str| {
        let kept = facts();
        kept.records(&document(value), Some(digest)).unwrap();
        kept.finish().unwrap();
    };
    keep(&empty, "sha256:empty");
    let none = facts().kept_document("sha256:empty").unwrap();
    assert!(none.records.is_empty());

    keep(&example(), "sha256:a");
    let entry = facts().document_path("sha256:a");
    let written = std::fs::read(&entry).unwrap();
    let mut other = serde_json::from_slice::<Value>(&written).unwrap();
    for (field, value) in [
        ("schema", json!("another")),
        ("pack", json!(7)),
        ("unit", Value::Null),
    ] {
        let mut changed = other.clone();
        changed[field] = value;
        std::fs::write(&entry, changed.to_string()).unwrap();
        assert!(facts().kept_document("sha256:a").is_none(), "{field}");
    }
    other["pack"] = json!("0".repeat(64));
    std::fs::write(&entry, other.to_string()).unwrap();
    assert!(facts().kept_document("sha256:a").is_none());
    std::fs::write(&entry, b"not an entry").unwrap();
    assert!(facts().kept_document("sha256:a").is_none());
}

/// Each job read as stored under one digest, counting how many were parsed.
fn stored_jobs(
    jobs: Vec<Value>,
    facts: Option<&FunctionFacts>,
    parsed: &std::sync::Arc<AtomicUsize>,
) -> Result<Vec<Record>, String> {
    let pool = crate::cpg::Pool {
        workers: 2,
        demand: ALL,
        on_failure: &|| {},
        on_document: &|_| {},
        on_records: &crate::cpg::keep_records,
        order: crate::cpg::Order::Canonical,
        facts,
    };
    let load = |_, value: Value| -> Result<crate::cpg::Loaded, String> {
        let parsed = std::sync::Arc::clone(parsed);
        let digest = format!("sha256:{}", value["unit"]["id"]);
        let parse = Box::new(move || {
            parsed.fetch_add(1, Ordering::Relaxed);
            Parsed::from_json(&value)
        });
        Ok(crate::cpg::Loaded::Stored { digest, parse })
    };
    crate::cpg::pooled_records(jobs.into_iter().map(Ok), load, &pool)
}

#[test]
fn a_pool_takes_a_document_its_store_kept_whole_without_parsing_it() {
    let store = tempfile::tempdir().unwrap();
    let mut other = with_a_twin();
    other["unit"]["id"] = "unit:other".into();
    let jobs = vec![example(), other];
    let parsed = std::sync::Arc::new(AtomicUsize::new(0));
    let expected = texts(&stored_jobs(jobs.clone(), None, &parsed).unwrap());
    for parses in [2, 0] {
        parsed.store(0, Ordering::Relaxed);
        let facts = FunctionFacts::new(store.path(), "build", ALL, false);
        let records = stored_jobs(jobs.clone(), Some(&facts), &parsed).unwrap();
        assert_eq!(texts(&records), expected);
        assert_eq!(parsed.load(Ordering::Relaxed), parses);
        facts.finish().unwrap();
    }

    // A document kept whole still counts its functions once in a run.
    let facts = FunctionFacts::new(store.path(), "build", ALL, false);
    let twice = stored_jobs(vec![example(), example()], Some(&facts), &parsed).unwrap_err();
    assert!(twice.contains("appears more than once in a run"), "{twice}");
}

/// The facts manifest `name` in `store`.
fn kept_manifest(store: &Path, name: &str) -> Value {
    let path = Objects::new(&store.join("objects")).path(name).unwrap();
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn a_run_s_facts_manifest_names_the_build_whose_keys_find_its_facts() {
    let store = tempfile::tempdir().unwrap();
    let one = document(&example());
    let old = FunctionFacts::new(store.path(), "old build", ALL, false);
    old.records(&one, Some("sha256:one")).unwrap();
    let kept = old.finish().unwrap();
    assert_eq!(
        kept_manifest(store.path(), &kept.manifest)["build"],
        "old build"
    );

    // Another build finds none of those facts, and its manifest says it's another build.
    let new = FunctionFacts::new(store.path(), "new build", ALL, false);
    assert!(new.kept_document("sha256:one").is_none());
    new.records(&one, None).unwrap();
    let kept = new.finish().unwrap();
    assert_eq!((kept.reused, kept.derived > 0), (0, true));
    assert_eq!(
        kept_manifest(store.path(), &kept.manifest)["build"],
        "new build"
    );
}

#[test]
fn a_run_s_facts_manifest_names_only_what_it_read_or_wrote() {
    let store = tempfile::tempdir().unwrap();
    let mut other = example();
    other["unit"]["id"] = "unit:other".into();
    let (one, two) = (document(&example()), document(&other));
    let first = FunctionFacts::new(store.path(), "build", ALL, false);
    first.records(&one, Some("sha256:one")).unwrap();
    first.records(&two, Some("sha256:two")).unwrap();
    let kept = first.finish().unwrap();
    let manifest = |name: &str| -> Value {
        let path = Objects::new(&store.path().join("objects"))
            .path(name)
            .unwrap();
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    };
    let all = manifest(&kept.manifest);
    assert_eq!(all["schema"], FACTS_MANIFEST_SCHEMA);
    assert_eq!(all["maps"][MAP].as_object().unwrap().len(), 2);
    assert_eq!(all["maps"][DOCUMENTS].as_object().unwrap().len(), 2);
    assert_eq!(all["objects"].as_array().unwrap().len(), 2);

    // A later run that reads one document whole names that document's entry and pack alone.
    let again = FunctionFacts::new(store.path(), "build", ALL, false);
    again.kept_document("sha256:one").unwrap();
    let kept = again.finish().unwrap();
    let one_only = manifest(&kept.manifest);
    let documents = one_only["maps"][DOCUMENTS].as_object().unwrap();
    assert_eq!(documents.len(), 1);
    let entry = documents.values().next().unwrap();
    assert_eq!(entry["unit"], one.unit.as_ref().unwrap().id);
    assert_eq!(one_only["maps"][MAP].as_object().unwrap().len(), 1);
    assert_eq!(one_only["objects"], json!([entry["pack"]]));
    for (map, entries) in one_only["maps"].as_object().unwrap() {
        for (key, entry) in entries.as_object().unwrap() {
            let path = store.path().join("maps").join(map).join(key);
            let kept: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(&kept, entry, "{map}/{key}");
        }
    }
}

#[test]
fn parallel_pack_reads_keep_record_and_error_order() {
    let store = tempfile::tempdir().unwrap();
    let objects = Objects::new(store.path());
    let mut record = records::records(&document(&example()), ALL)
        .unwrap()
        .remove(0);
    let mut put = |name: &str| {
        record.name = name.into();
        let bytes = pack("unit:t", vec![(None, encoded(&record).unwrap())]).unwrap();
        objects.put(&bytes).unwrap()
    };
    let first = put("first");
    let second = put("second");
    let rows = read_packs(&objects, &[&second, &first], None).unwrap();
    let names: Vec<_> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["second", "first"]);

    let bad = objects.put(b"invalid").unwrap();
    let other = objects.put(b"also invalid").unwrap();
    let error = read_packs(&objects, &[&first, &bad, &other], None).unwrap_err();
    assert!(error.contains(&bad), "{error}");
}

#[test]
fn a_missing_analysis_is_rejected_before_reading_packs() {
    let store = tempfile::tempdir().unwrap();
    let objects = Objects::new(&store.path().join("objects"));
    let manifest = json!({
        "schema": FACTS_MANIFEST_SCHEMA,
        "maps": {DOCUMENTS: {"key": {"pack": "absent"}}},
        "objects": ["absent"],
    });
    let name = objects.put(manifest.to_string().as_bytes()).unwrap();
    let error = records_and_demand_in_manifest(store.path(), &name, Some(ALL)).unwrap_err();
    assert!(error.contains("does not guarantee"), "{error}");
    let error = records_in_manifest(store.path(), &name).unwrap_err();
    assert!(error.contains("facts pack absent"), "{error}");
}

#[test]
fn a_basic_query_releases_optional_analyses_without_changing_function_facts() {
    let store = tempfile::tempdir().unwrap();
    let facts = FunctionFacts::new(store.path(), "build", ALL, false);
    facts
        .records(&document(&example()), Some("sha256:a"))
        .unwrap();
    let name = facts.finish().unwrap().manifest;
    let read = |wanted| {
        records_and_demand_in_manifest(store.path(), &name, wanted)
            .unwrap()
            .0
    };
    let full = read(None);
    assert_eq!(texts(&full), texts(&read(Some(ALL))));
    assert!(full.iter().any(|record| record.flow.is_some()));
    let basic = read(Some(Demand::default()));
    assert_eq!(basic.len(), full.len());
    for (record, original) in basic.iter().zip(full) {
        assert_eq!(record.identity, original.identity);
        assert!(record.flow.is_none() && record.failures.is_none());
        assert!(record.bounds.is_none() && record.defects.is_none());
        assert!(record.graph.is_none() && record.known_values.is_empty());
        assert!(record.signature_shapes.is_empty());
    }
}

fn caller_key(document: &Document, demand: Demand) -> String {
    let unit = document.unit.as_ref().unwrap();
    let caller = unit
        .functions
        .as_ref()
        .unwrap()
        .iter()
        .find(|f| f.name == "multi")
        .unwrap();
    Keys::new(document, unit, "scope", demand)
        .key(caller)
        .unwrap()
}

fn callee_edit() -> [Document; 2] {
    let before: Value = serde_json::from_str(crate::cpg::test_captures::FRAMES).unwrap();
    let mut after = before.clone();
    let functions = after["unit"]["functions"].as_array_mut().unwrap();
    let callee = functions
        .iter_mut()
        .find(|f| f["name"] == "combine")
        .unwrap();
    let literal = callee["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|n| n["kind"] == "literal")
        .unwrap();
    literal["value"]["value"] = json!("2");
    [document(&before), document(&after)]
}

#[test]
fn changes_to_a_callee_invalidate_queries_that_read_its_body() {
    let [before, after] = callee_edit();
    let [unsupported, unsupported_after] = [before.clone(), after.clone()].map(|mut doc| {
        doc.producer.version = "999.0.0".into();
        doc
    });
    for demand in [
        Demand {
            flow: true,
            ..Default::default()
        },
        Demand {
            values: true,
            ..Default::default()
        },
        Demand {
            bounds: true,
            ..Default::default()
        },
    ] {
        let supported_key = caller_key(&before, demand);
        let unsupported_key = caller_key(&unsupported, demand);
        assert_ne!(supported_key, unsupported_key);
        assert_ne!(supported_key, caller_key(&after, demand));
        assert_eq!(unsupported_key, caller_key(&unsupported_after, demand));
    }

    // Even a query that never reads callees must distinguish producer versions.
    let basic = Demand::default();
    assert_ne!(caller_key(&before, basic), caller_key(&unsupported, basic));
    assert_eq!(caller_key(&before, basic), caller_key(&after, basic));
}

#[test]
fn values_keys_keep_the_producer_revision_and_target_even_under_one_profile() {
    let [before, _] = callee_edit();
    let demand = Demand {
        values: true,
        ..Default::default()
    };
    let original = caller_key(&before, demand);
    let mut revised = before.clone();
    revised.producer.revision = Some("different".into());
    assert_ne!(original, caller_key(&revised, demand));
    let mut retargeted = before.clone();
    retargeted.unit.as_mut().unwrap().target.triple = "another".into();
    assert_ne!(original, caller_key(&retargeted, demand));
    let mut toolchain = before;
    toolchain.unit.as_mut().unwrap().toolchain.commit = Some("changed".into());
    assert_ne!(original, caller_key(&toolchain, demand));
}

fn values_only() -> Demand {
    Demand {
        values: true,
        ..Default::default()
    }
}

fn refused_values(store: &Path, name: &str) {
    let err = records_and_demand_in_manifest(store, name, Some(values_only())).unwrap_err();
    assert!(err.contains("does not guarantee"), "{err}");
}

#[test]
fn an_unrequested_or_missing_values_demand_cannot_supply_an_analysis() {
    let store = tempfile::tempdir().unwrap();
    let facts = FunctionFacts::new(store.path(), "build", ALL, false);
    facts
        .records(&document(&example()), Some("sha256:a"))
        .unwrap();
    let name = facts.finish().unwrap().manifest;
    refused_values(store.path(), &name);
    let objects = Objects::new(&store.path().join("objects"));
    let mut legacy: Value = serde_json::from_slice(&objects.get(&name).unwrap()).unwrap();
    legacy.as_object_mut().unwrap().remove("demand");
    let old = objects.put(legacy.to_string().as_bytes()).unwrap();
    refused_values(store.path(), &old);
    assert!(records_in_manifest(store.path(), &old).is_ok());
}

#[test]
fn the_original_values_scope_cannot_claim_new_comparisons() {
    let store = tempfile::tempdir().unwrap();
    let wanted = values_only();
    let facts = FunctionFacts::new(store.path(), "build", wanted, false);
    let doc = document(&example());
    facts.records(&doc, Some("sha256:a")).unwrap();
    let current = facts.finish().unwrap().manifest;
    let (_, packs, demand) =
        records_and_demand_in_manifest(store.path(), &current, Some(wanted)).unwrap();
    assert_eq!((packs, demand), (1, wanted));

    let objects = Objects::new(&store.path().join("objects"));
    let mut old: Value = serde_json::from_slice(&objects.get(&current).unwrap()).unwrap();
    let units = old["maps"][MAP].as_object_mut().unwrap();
    let unit = &doc.unit.as_ref().unwrap().id;
    let group = units.remove(&facts.entry_key(unit)).unwrap();
    let earlier = "graphs=false bounds=false flow=false defects=false values=true argument-reads=1";
    let scope = sha256(format!("{FACTS_SCHEMA}\nbuild\n{earlier}").as_bytes());
    units.insert(scoped_key(&scope, unit), group);
    let name = objects.put(old.to_string().as_bytes()).unwrap();
    refused_values(store.path(), &name);
    let (historical, _, demand) =
        records_and_demand_in_manifest(store.path(), &name, None).unwrap();
    assert!(!historical.is_empty());
    assert!(!demand.values);
}

#[test]
fn each_values_pack_must_belong_to_its_own_unit_under_the_current_schema() {
    let store = tempfile::tempdir().unwrap();
    let facts = FunctionFacts::new(store.path(), "build", values_only(), false);
    let read = facts.records(&document(&example()), Some("sha256:a"));
    assert!(!read.unwrap().is_empty());
    let name = facts.finish().unwrap().manifest;
    let objects = Objects::new(&store.path().join("objects"));
    let kept: Value = serde_json::from_slice(&objects.get(&name).unwrap()).unwrap();
    for (map, field) in [
        (DOCUMENTS, "unit"),
        (DOCUMENTS, "schema"),
        (MAP, "unit"),
        (MAP, "schema"),
    ] {
        let mut edited = kept.clone();
        let entries = edited["maps"][map].as_object_mut().unwrap();
        entries.values_mut().next().unwrap()[field] = json!("another");
        let name = objects.put(edited.to_string().as_bytes()).unwrap();
        refused_values(store.path(), &name);
        assert!(records_in_manifest(store.path(), &name).is_ok());
    }
}

#[test]
fn a_document_without_functions_has_no_missing_values() {
    let store = tempfile::tempdir().unwrap();
    let mut empty = example();
    empty["unit"]["functions"] = json!([]);
    empty["unit"]["id"] = json!("unit:empty");
    let facts = FunctionFacts::new(store.path(), "build", values_only(), false);
    for (doc, digest) in [(empty, "sha256:a"), (example(), "sha256:b")] {
        facts.records(&document(&doc), Some(digest)).unwrap();
        let name = facts.finish().unwrap().manifest;
        let (rows, _, demand) =
            records_and_demand_in_manifest(store.path(), &name, Some(values_only())).unwrap();
        assert_eq!(rows.is_empty(), digest == "sha256:a");
        assert!(demand.values);
    }
}

#[test]
fn removing_an_optional_type_key_changes_the_values_cache_key() {
    let mut doc: Document =
        serde_json::from_str(include_str!("../../argument_reads/sample.json")).unwrap();
    let key = |doc: &Document| {
        let unit = doc.unit.as_ref().unwrap();
        let caller = &unit.functions.as_ref().unwrap()[1];
        let keys = Keys::new(doc, unit, "scope", values_only());
        keys.key(caller).unwrap()
    };
    let before = key(&doc);
    let ty = &mut doc.unit.as_mut().unwrap().types[2];
    assert_eq!(ty.key.take().as_deref(), Some("sample:signed"));
    assert_ne!(before, key(&doc));
}

#[test]
fn a_run_that_kept_no_document_does_not_answer_for_values() {
    let store = tempfile::tempdir().unwrap();
    let facts = FunctionFacts::new(store.path(), "build", values_only(), false);
    refused_values(store.path(), &facts.finish().unwrap().manifest);
}

/// The value rules as they are, then a copy for each single change to one of them.
fn changed_value_rules(rules: &PureExpressions) -> Vec<PureExpressions> {
    let mut edited = vec![rules.clone(); 14];
    assert!(edited[1].interval_membership.take().is_some());
    assert!(edited[2].argument_reads.take().is_some());
    assert!(edited[3].integer_outcomes.take().is_some());
    let outcomes = |rules: &mut PureExpressions, edit: fn(&mut IntegerOutcomes)| {
        edit(rules.integer_outcomes.as_mut().unwrap());
    };
    outcomes(&mut edited[4], |rules| {
        let moved = rules.by_mode.pop_first().unwrap();
        rules.always.insert(moved);
    });
    outcomes(&mut edited[5], |rules| rules.masked_distance = false);
    outcomes(&mut edited[6], |rules| rules.transparent_modifiers.clear());
    outcomes(&mut edited[7], |rules| {
        rules.in_order.insert("and".into(), "&&".into());
    });
    assert!(edited[8].element_accesses.take().is_some());
    assert!(edited[9].required_constants.take().is_some());
    let accesses = |rules: &mut PureExpressions, edit: fn(&mut ElementAccesses)| {
        edit(rules.element_accesses.as_mut().unwrap());
    };
    accesses(&mut edited[10], |rules| rules.checked_index = false);
    accesses(&mut edited[11], |rules| rules.lookups.clear());
    let constants = |rules: &mut PureExpressions, edit: fn(&mut RequiredConstants)| {
        edit(rules.required_constants.as_mut().unwrap());
    };
    constants(&mut edited[12], |rules| rules.overflow = Overflow::Wrapping);
    constants(&mut edited[13], |rules| rules.modifiers.clear());
    edited
}

#[test]
fn a_changed_value_rule_changes_only_the_keys_of_values_queries() {
    let mut doc = document(&example());
    doc.producer.name = "rstyle-driver".into();
    let unit = doc.unit.as_ref().unwrap();
    let contracts = crate::runtime_bounds::contracts::Contracts::embedded();
    let profiles = contracts.profiles(&unit.language.name, &doc.producer);
    let edited = changed_value_rules(profiles.pure_expressions.unwrap());
    let keys = |demand: Demand| -> Vec<_> {
        let edited = edited.iter().map(|rules| {
            let selected = Profiles {
                pure_expressions: Some(rules),
                ..Default::default()
            };
            let mut hashing = Hashing::default();
            hashing.analyses(unit, &selected, demand);
            hex(&hashing.0.finalize())
        });
        edited.collect()
    };
    let values = keys(values_only());
    assert_eq!(values.iter().collect::<BTreeSet<_>>().len(), values.len());
    for unrelated in [
        ALL,
        Demand {
            bounds: true,
            ..Default::default()
        },
        Demand {
            flow: true,
            ..Default::default()
        },
    ] {
        let kept = keys(unrelated);
        assert!(kept.iter().all(|key| *key == kept[0]));
    }
}

/// Each supported set of value queries before this one, as its scope named it.
const EARLIER_VALUES: [&str; 9] = [
    "",
    " interval-membership=1",
    " argument-type-pair=1",
    " argument-type-pair=1 interval-membership=1",
    " argument-type-pair=1 interval-membership=1 integer-outcomes=1",
    " argument-type-pair=1 interval-membership=1 storage=1",
    " argument-type-pair=1 interval-membership=1 storage=1 integer-outcomes=1",
    concat!(
        " argument-type-pair=1 interval-membership=1 storage=1 integer-outcomes=1",
        " element-accesses=1 required-constants=1"
    ),
    concat!(
        " argument-type-pair=1 interval-membership=1 storage=1 integer-outcomes=1",
        " element-accesses=1 required-constants=1 call-targets=1 reached-places=1 settled-branches=1"
    ),
];

#[test]
fn a_new_value_query_leaves_the_scope_of_every_other_demand() {
    let named = |asked: &str| sha256(format!("{FACTS_SCHEMA}\nbuild\n{asked}").as_bytes());
    let scope = |demand| analysis_scope("build", demand);
    assert_eq!(
        scope(ALL),
        named(concat!(
            "graphs=true bounds=true flow=true defects=true",
            " parameter-entries=1 capture-sources=1 repeat-demands=1",
            " record-updates=1 byte-states=1 nested-records=1"
        ))
    );
    // Answers kept before nested records were derived stay out of scope.
    assert_ne!(
        scope(ALL),
        named(concat!(
            "graphs=true bounds=true flow=true defects=true",
            " parameter-entries=1 capture-sources=1 repeat-demands=1",
            " record-updates=1 byte-states=1"
        ))
    );
    assert_eq!(
        scope(Demand::default()),
        named("graphs=false bounds=false flow=false defects=false")
    );
    let base = "graphs=false bounds=false flow=false defects=false values=true argument-reads=1";
    for queries in EARLIER_VALUES {
        assert_ne!(scope(values_only()), named(&format!("{base}{queries}")));
    }
}

/// A copy of a manifest that says it's of another build or under another scope's names.
fn renamed(store: &Path, name: &str, (build, scope): (&str, &str)) -> String {
    let objects = Objects::new(&store.join("objects"));
    let mut manifest: Value = serde_json::from_slice(&objects.get(name).unwrap()).unwrap();
    for map in [MAP, DOCUMENTS] {
        let entries = manifest["maps"][map].as_object_mut().unwrap();
        let old = std::mem::take(entries);
        for (_, entry) in old {
            let digest = if map == MAP {
                entry["unit"].as_str().unwrap()
            } else {
                "sha256:a"
            };
            entries.insert(scoped_key(scope, digest), entry.clone());
        }
    }
    manifest["build"] = build.into();
    objects.put(manifest.to_string().as_bytes()).unwrap()
}

#[test]
fn a_manifest_of_an_earlier_value_scope_is_history_but_no_answer() {
    let store = tempfile::tempdir().unwrap();
    let facts = FunctionFacts::new(store.path(), "build", values_only(), false);
    facts
        .records(&document(&example()), Some("sha256:a"))
        .unwrap();
    let current = facts.finish().unwrap().manifest;
    // The names are read back as written, so the refusals below are of the scope alone.
    let same = renamed(store.path(), &current, ("build", &facts.scope));
    assert!(records_and_demand_in_manifest(store.path(), &same, Some(values_only())).is_ok());

    let base = "graphs=false bounds=false flow=false defects=false values=true argument-reads=1";
    for build in ["build", "another"] {
        for queries in EARLIER_VALUES {
            let asked = format!("{FACTS_SCHEMA}\n{build}\n{base}{queries}");
            let scope = sha256(asked.as_bytes());
            let stale = renamed(store.path(), &current, (build, &scope));
            refused_values(store.path(), &stale);
            let (kept, _) = records_in_manifest(store.path(), &stale).unwrap();
            assert!(!kept.is_empty(), "{queries}");
        }
    }
}

/// A captured body the outcomes are read from, and its key when values are asked for.
fn outcome_key(value: &Value, name: &str, demand: Demand) -> String {
    let document = document(value);
    let unit = document.unit.as_ref().unwrap();
    let functions = unit.functions.as_deref().unwrap();
    let function = functions.iter().find(|f| f.name == name).unwrap();
    let keys = Keys::new(&document, unit, "scope", demand);
    keys.key(function).unwrap()
}

fn captured_outcomes() -> Value {
    serde_json::from_str(include_str!("../../testdata/integer-outcomes.cpg.json")).unwrap()
}

/// Puts a call in the text of `later` that no table has. Every span stays as it was.
fn with_a_call_in_later(content: &mut Value) {
    let before = content.as_str().unwrap().to_owned();
    let after = before.replace("later() -> i32 { let x", "later() -> i32 { f();x");
    assert_ne!(before, after);
    assert_eq!(before.len(), after.len());
    *content = json!(after);
}

fn place(doc: &Value, name: &str) -> usize {
    let functions = doc["unit"]["functions"].as_array().unwrap();
    functions.iter().position(|f| f["name"] == name).unwrap()
}

fn without_its_last_edge(doc: &mut Value, function: usize) {
    let edges = &mut doc["unit"]["functions"][function]["cfg"]["edges"];
    edges.as_array_mut().unwrap().pop();
}

type Edit<'e> = (&'e str, &'e dyn Fn(&mut Value));

#[test]
fn everything_an_outcome_is_read_from_is_in_its_key() {
    let doc = captured_outcomes();
    let later = place(&doc, "later");
    let partial = json!({"status":"approximated","description":"stated"});
    let edits: [Edit<'_>; 9] = [
        ("overflow mode", &|d| {
            d["unit"]["semantics"]["integer_overflow"] = json!("wrapping")
        }),
        ("tree layer", &|d| {
            d["coverage"]["layers"]["ast"] = partial.clone()
        }),
        ("flow layer", &|d| {
            d["coverage"]["layers"]["cfg"] = json!({"status":"unsupported","description":"no"});
        }),
        ("order capability", &|d| {
            d["coverage"]["capabilities"]["evaluation-order"] = partial.clone();
        }),
        ("own coverage", &|d| {
            d["unit"]["functions"][later]["coverage"] =
                json!({"capabilities":{"evaluation-order":partial}});
        }),
        ("flow edge", &|d| without_its_last_edge(d, later)),
        ("statement", &|d| {
            with_a_call_in_later(&mut d["unit"]["files"][0]["content"]);
        }),
        ("comment language", &|d| {
            d["producer"]["namespace"] = json!("another")
        }),
        ("producer", &|d| d["producer"]["version"] = json!("0.2.0")),
    ];
    let before = outcome_key(&doc, "later", values_only());
    for (what, edit) in edits {
        let mut edited = doc.clone();
        edit(&mut edited);
        assert_ne!(
            before,
            outcome_key(&edited, "later", values_only()),
            "{what}"
        );
    }
}

/// Values read callees' bodies too, so their keys do hold it.
#[test]
fn a_key_without_callees_leaves_out_another_functions_flow() {
    let doc = captured_outcomes();
    let mut other = doc.clone();
    without_its_last_edge(&mut other, place(&doc, "guarded"));
    let basic = Demand::default();
    assert_eq!(
        outcome_key(&doc, "later", basic),
        outcome_key(&other, "later", basic)
    );
}

fn outcome_records(
    store: &Path,
    (build, demand): (&str, Demand),
    doc: &Value,
) -> (Vec<Record>, Kept) {
    let facts = FunctionFacts::new(store, build, demand, false);
    let digest = sha256(doc.to_string().as_bytes());
    let records = match facts.kept_document(&digest) {
        Some(kept) => kept.records,
        None => facts.records(&document(doc), Some(&digest)).unwrap(),
    };
    (records, facts.finish().unwrap())
}

/// The reach and ending of `later`'s operations, in the order of their names.
fn endings(records: &[Record]) -> Vec<(String, String)> {
    let record = records
        .iter()
        .find(|r| r.function.contains("later"))
        .unwrap();
    let facts = record.integer_outcomes.values();
    let mut found: Vec<_> = facts
        .map(|fact| {
            (
                fact.operation.clone(),
                format!("{:?} {:?}", fact.reach, fact.status),
            )
        })
        .collect();
    found.sort();
    found
}

#[test]
fn an_edited_document_never_reads_the_outcomes_of_the_one_before() {
    let store = tempfile::tempdir().unwrap();
    let asked = ("build", values_only());
    let doc = captured_outcomes();
    let ends = |add: &str, div: &str| {
        vec![
            ("add".to_owned(), add.to_owned()),
            ("div".to_owned(), div.to_owned()),
        ]
    };
    let whole = ends("Never Unknown", "Always Raises");
    let (cold, first) = outcome_records(store.path(), asked, &doc);
    assert_eq!((endings(&cold), first.reused), (whole.clone(), 0));
    let (warm, again) = outcome_records(store.path(), asked, &doc);
    assert_eq!((texts(&warm), again.derived), (texts(&cold), 0));

    let mut partial = doc.clone();
    partial["coverage"]["capabilities"]["evaluation-order"]["status"] = json!("approximated");
    let mut lost = doc.clone();
    with_a_call_in_later(&mut lost["unit"]["files"][0]["content"]);
    for edited in [partial, lost] {
        let (records, _) = outcome_records(store.path(), asked, &edited);
        assert_eq!(endings(&records), ends("Unknown Unknown", "Unknown Raises"));
    }
    let (back, kept) = outcome_records(store.path(), asked, &doc);
    assert_eq!((endings(&back), kept.derived), (whole, 0));
}

#[test]
fn asking_for_values_leaves_the_other_demands_reusable() {
    let store = tempfile::tempdir().unwrap();
    let doc = captured_outcomes();
    let (_, before) = outcome_records(store.path(), ("build", ALL), &doc);
    let (_, values) = outcome_records(store.path(), ("build", values_only()), &doc);
    assert_eq!(values.reused, 0);
    let (_, after) = outcome_records(store.path(), ("build", ALL), &doc);
    assert!(before.derived > 0);
    assert_eq!((after.derived, after.reused), (0, before.derived));
}

#[test]
fn a_changed_storage_rule_changes_only_the_keys_of_values_queries() {
    let mut doc = document(&example());
    doc.producer.name = "rstyle-driver".into();
    doc.producer.version = "0.1.0".into();
    let unit = doc.unit.as_ref().unwrap();
    let contracts = crate::runtime_bounds::contracts::Contracts::embedded();
    let profiles = contracts.profiles("rust", &doc.producer);
    let rules = profiles.storage.unwrap().clone();
    let mut edited = [rules.clone(), rules.clone(), rules];
    assert!(edited[1].shared_write.pop().is_some());
    edited[2].section.push('x');
    let keys = |demand: Demand| {
        edited.each_ref().map(|rules| {
            let selected = Profiles {
                storage: Some(rules),
                ..Default::default()
            };
            let mut hashing = Hashing::default();
            hashing.analyses(unit, &selected, demand);
            hex(&hashing.0.finalize())
        })
    };
    let [all, fewer_types, other_section] = keys(values_only());
    assert_ne!(all, fewer_types);
    assert_ne!(all, other_section);
    assert_ne!(fewer_types, other_section);
    let bounds = keys(Demand {
        bounds: true,
        ..Default::default()
    });
    assert!(bounds.iter().all(|key| *key == bounds[0]));
}

#[test]
fn a_changed_target_rule_or_body_changes_the_keys_of_the_queries_that_read_it() {
    let mut doc = document(&example());
    doc.producer.name = "rstyle-driver".into();
    doc.producer.version = "0.1.0".into();
    let unit = doc.unit.as_ref().unwrap();
    let mut changed = unit.clone();
    let functions = changed.functions.as_mut().unwrap();
    functions[0].signature.modifiers.push("async".into());
    let contracts = crate::runtime_bounds::contracts::Contracts::embedded();
    let profiles = contracts.profiles("rust", &doc.producer);
    let rules = profiles.targets.unwrap().clone();
    let mut edited = [(); 6].map(|()| rules.clone());
    assert!(edited[1].transparent_blocks.pop().is_some());
    edited[2].function_pointer.push('x');
    assert!(edited[3].fixed_bodies.pop().is_some());
    edited[4].parameters.kinds.push('x');
    edited[5].replaceable.push('x');
    let key = |unit: &Unit, rules, demand: Demand| {
        let selected = Profiles {
            targets: Some(rules),
            ..Default::default()
        };
        let mut hashing = Hashing::default();
        hashing.analyses(unit, &selected, demand);
        hex(&hashing.0.finalize())
    };
    let keys = |demand: Demand| {
        let of_rules = edited.each_ref().map(|rules| key(unit, rules, demand));
        [&of_rules[..], &[key(&changed, &rules, demand)]].concat()
    };
    let mut values = keys(values_only());
    // Only a caller's cost reads the last rule.
    assert_eq!(values.remove(5), values[0]);
    let distinct: BTreeSet<_> = values.into_iter().collect();
    assert_eq!(distinct.len(), 6);
    let mut bounds = keys(Demand {
        bounds: true,
        ..Default::default()
    });
    assert_ne!(bounds.remove(5), bounds[0]);
    assert!(bounds.iter().all(|key| *key == bounds[0]));
}

#[test]
fn upgrading_values_scope_invalidates_both_lookup_paths_once() {
    for old in EARLIER_VALUES {
        upgraded_once(old);
    }
}

/// A run with one of the earlier query sets, then two runs with the current one.
fn upgraded_once(queries: &str) {
    let store = tempfile::tempdir().unwrap();
    let doc = document(&example());
    let wanted = values_only();
    let digest = "sha256:a";
    let mut earlier = FunctionFacts::new(store.path(), "build", wanted, false);
    let asked = "graphs=false bounds=false flow=false defects=false values=true argument-reads=1";
    let text = format!("{FACTS_SCHEMA}\nbuild\n{asked}{queries}");
    earlier.scope = sha256(text.as_bytes());
    assert_ne!(earlier.scope, analysis_scope("build", wanted));
    let original = earlier.records(&doc, Some(digest)).unwrap();
    assert!(!original.is_empty());
    let legacy = earlier.finish().unwrap();
    refused_values(store.path(), &legacy.manifest);

    let current = FunctionFacts::new(store.path(), "build", wanted, false);
    assert!(current.kept_document(digest).is_none());
    let fresh = current.records(&doc, Some(digest)).unwrap();
    assert_eq!(texts(&fresh), texts(&original));
    let upgraded = current.finish().unwrap();
    assert_eq!(upgraded.reused, 0);
    assert_eq!(upgraded.derived, fresh.len());

    let warm = FunctionFacts::new(store.path(), "build", wanted, false);
    let entries = warm.kept_document(digest).unwrap();
    assert_eq!(texts(&entries.records), texts(&fresh));
    let kept = warm.finish().unwrap();
    assert_eq!(kept.reused, fresh.len());
    let (rows, _, demand) =
        records_and_demand_in_manifest(store.path(), &kept.manifest, Some(wanted)).unwrap();
    assert_eq!(demand, wanted);
    assert_eq!(rows.len(), fresh.len());
    for (read, expected) in rows.iter().zip(&fresh) {
        assert_eq!(read.function, expected.function);
        assert_eq!(read.exact_values, expected.exact_values);
        assert_eq!(read.argument_type_pair, expected.argument_type_pair);
    }
}

#[test]
fn an_older_flow_is_history_even_if_its_stored_demand_includes_flow() {
    let store = tempfile::tempdir().unwrap();
    let facts = FunctionFacts::new(store.path(), "build", ALL, false);
    facts
        .records(&document(&example()), Some("sha256:a"))
        .unwrap();
    let current = facts.finish().unwrap().manifest;
    let prior = "graphs=true bounds=true flow=true defects=true";
    let scope = sha256(format!("{FACTS_SCHEMA}\nbuild\n{prior}").as_bytes());
    let old = renamed(store.path(), &current, ("build", &scope));
    let read =
        |name: &str, demand| records_and_demand_in_manifest(store.path(), name, Some(demand));
    assert!(read(&current, ALL).is_ok());
    for demand in [
        Demand {
            flow: true,
            ..Demand::default()
        },
        Demand {
            bounds: true,
            ..Demand::default()
        },
    ] {
        assert!(
            read(&old, demand)
                .unwrap_err()
                .contains("does not guarantee")
        );
    }
    assert!(
        read(
            &old,
            Demand {
                graphs: true,
                ..Demand::default()
            }
        )
        .is_ok()
    );
    assert!(
        !records_in_manifest(store.path(), &old)
            .unwrap()
            .0
            .is_empty()
    );
}

#[test]
fn entry_and_update_contracts_change_only_the_keys_of_their_consumers() {
    let contracts = crate::runtime_bounds::contracts::Contracts::embedded();
    let mut doc = document(&example());
    doc.producer.name = "rstyle-driver".into();
    let profiles = contracts.profiles("rust", &doc.producer);
    let mut plain = profiles.projected_flow.unwrap().clone();
    assert!(plain.parameter_parts.take().is_some());
    let mut scalar = profiles.pure_expressions.unwrap().clone();
    assert!(scalar.record_update_base);
    scalar.record_update_base = false;
    let mut flat = profiles.pure_expressions.unwrap().clone();
    assert!(flat.nested_records);
    flat.nested_records = false;
    let no_parts = Profiles {
        projected_flow: Some(&plain),
        ..profiles
    };
    let no_update = Profiles {
        pure_expressions: Some(&scalar),
        ..profiles
    };
    let no_nesting = Profiles {
        pure_expressions: Some(&flat),
        ..profiles
    };
    for d in [
        Demand::default(),
        Demand {
            flow: true,
            ..Demand::default()
        },
        Demand {
            bounds: true,
            ..Demand::default()
        },
        values_only(),
        ALL,
    ] {
        let current = rules_read(&profiles, d);
        assert_eq!(current != rules_read(&no_parts, d), d.flow);
        assert_eq!(current != rules_read(&no_update, d), d.bounds || d.values);
        assert_eq!(current != rules_read(&no_nesting, d), d.bounds || d.values);
    }
}
