//! Run scalar transfer functions with the same body, type and source indexes
//! used by the values query, including for edited negative controls.
use super::{Facts, Node, NodeKind, Walk};
use crate::cpg::model::{Document, Unit};
use crate::cpg::source::Sources;
use crate::cpg::tree::{Body, Tables};

pub(super) fn with_walk(source: &str, name: &str, test: impl FnOnce(&mut Walk<'_, '_, '_>)) {
    let doc: Document = serde_json::from_str(source).unwrap();
    with_document(&doc, name, test);
}

pub(super) fn with_document(doc: &Document, name: &str, test: impl FnOnce(&mut Walk<'_, '_, '_>)) {
    with_facts(doc, name, |facts| {
        let profile = facts.tables.scalar_profile().unwrap();
        test(&mut Walk::new(facts, profile, 2048));
    });
}

pub(in crate::cpg::bounds) fn with_facts(
    doc: &Document,
    name: &str,
    test: impl FnOnce(&Facts<'_, '_>),
) {
    let unit = doc.unit.as_ref().unwrap();
    let tables = Tables::for_producer(unit, &doc.producer).unwrap();
    with_tables((unit, &tables), name, test);
}

pub(super) fn with_tables(
    (unit, tables): (&Unit, &Tables<'_>),
    name: &str,
    test: impl FnOnce(&Facts<'_, '_>),
) {
    let function = unit
        .functions
        .as_ref()
        .unwrap()
        .iter()
        .find(|f| f.name == name)
        .expect("missing fixture function");
    let facts = Facts {
        body: &Body::new(function).unwrap(),
        tables,
        sources: &Sources::new(unit).unwrap(),
        pointer_bits: unit.target.pointer_width.try_into().unwrap(),
        destructors_are_calls: false,
    };
    test(&facts);
}

pub(super) fn with_capture(bytes: &[u8], name: &str, test: impl FnOnce(&mut Walk<'_, '_, '_>)) {
    let json = zstd::decode_all(bytes).unwrap();
    with_walk(std::str::from_utf8(&json).unwrap(), name, test);
}

pub(super) fn node<'a>(walk: &Walk<'_, '_, 'a>, kind: NodeKind, nth: usize) -> &'a Node {
    let function = walk.facts.body.function;
    function
        .nodes
        .iter()
        .filter(|n| n.kind == kind)
        .nth(nth)
        .expect("missing fixture node")
}
