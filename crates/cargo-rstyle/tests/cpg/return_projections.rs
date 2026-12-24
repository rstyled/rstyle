//! The compiler prints an anonymous return type of a trait method by its bounds alone, so
//! one spelling can stand for several types. Each of them has a record of its own, and
//! every mention of one type leads to the same record.

use super::{Value, captured_and_emitted, json, one_crate, parsed};
use std::collections::BTreeSet;

/// The rows of a unit's types without the compiler's identities of anonymous return types.
fn unmarked(unit: &Value) -> Vec<String> {
    let rows = unit["types"].as_array().unwrap().iter();
    let mut rows: Vec<String> = rows
        .map(|row| {
            let text = row.to_string();
            let mut parts = text.split("projection=");
            let first = parts.next().unwrap().to_owned();
            parts.fold(first, |text, part| text + "projection=" + &part[32..])
        })
        .collect();
    rows.sort();
    rows
}

/// The unit of a library, as a capture and as an emit records it. Cargo compiles the library
/// twice and gives each compilation its own crate identity. The hashes include that identity,
/// so they differ, and the rest is the same.
fn units(source: &str) -> [Value; 2] {
    let dir = one_crate(source);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    let units = [captured, emitted].map(|documents| {
        let documents = parsed(&documents);
        assert_eq!(documents.len(), 1);
        documents[0]["unit"].clone()
    });
    assert_eq!(unmarked(&units[0]), unmarked(&units[1]));
    units
}

fn row<'a>(unit: &'a Value, table: &str, key: &str, value: &Value) -> &'a Value {
    let rows = unit[table].as_array().unwrap();
    let mut found = rows.iter().filter(|row| &row[key] == value);
    let row = found.next();
    assert!(found.next().is_none(), "two {table} with {key} {value}");
    row.unwrap_or_else(|| panic!("no {table} with {key} {value}"))
}

/// The type of a variable of the only function with this name.
fn variable<'a>(unit: &'a Value, function: &str, name: &str) -> &'a Value {
    let function = row(unit, "functions", "name", &json!(function));
    let symbol = row(function, "symbols", "name", &json!(name));
    row(unit, "types", "id", &symbol["type"])
}

/// The type of a method where it is called on a value of this type.
fn method<'a>(unit: &'a Value, definition: &str, receiver: &str) -> &'a Value {
    let types = unit["types"].as_array().unwrap();
    types
        .iter()
        .find(|ty| ty["definition"] == definition && ty["parameters"] == json!([receiver]))
        .unwrap_or_else(|| panic!("no use of {definition} on {receiver}"))
}

const PAIR: &str = r#"
pub trait Source {
    fn pair(&self) -> (impl Copy, impl Copy);
    fn inherited(&self) {
        let both = self.pair();
        let (left, right) = both;
        let _ = (left, right);
    }
}
pub struct Wrap<T>(pub T);
pub fn read<T: Source>(input: &T) {
    let (left, right) = T::pair(input);
    let (again, _) = T::pair(input);
    let direct = (left, right);
    let reverse = (right, left);
    let repeat = (left, left);
    let wrapped = Wrap((left, right));
    let swapped = Wrap((right, left));
    let first = [left; 2];
    let second = [right; 2];
    let lent = &left;
    let other = &right;
    let _ = (direct, reverse, repeat, again, wrapped.0, swapped.0, first, second, lent, other);
}
impl Source for u8 {
    fn pair(&self) -> (u16, u32) { (1, 2) }
}
impl Source for i8 {
    fn pair(&self) -> (u32, u16) { (1, 2) }
}
pub fn concrete(one: &u8, other: &i8) {
    let _ = (<u8 as Source>::pair(one), <i8 as Source>::pair(other));
}
"#;

#[test]
fn equal_bounds_do_not_merge_the_places_of_a_result() {
    for unit in units(PAIR) {
        let ty = |name| variable(&unit, "read", name);
        let (left, right) = (&ty("left")["id"], &ty("right")["id"]);
        assert_ne!(left, right);
        assert_eq!(ty("left")["spelling"], ty("right")["spelling"]);
        assert_eq!(&ty("again")["id"], left);
        assert_eq!(ty("direct")["items"], json!([left, right]));
        assert_eq!(ty("reverse")["items"], json!([right, left]));
        assert_eq!(ty("repeat")["items"], json!([left, left]));
        assert_eq!(ty("wrapped")["arguments"], json!([ty("direct")["id"]]));
        assert_eq!(ty("swapped")["arguments"], json!([ty("reverse")["id"]]));
        for (one, other) in [("first", "second"), ("lent", "other")] {
            assert_ne!(ty(one)["id"], ty(other)["id"]);
            assert_eq!(ty(one)["spelling"], ty(other)["spelling"]);
        }
    }
}

/// A signature binds the receiver's lifetime and has not normalized its result. The body
/// that calls the method has done both, and it is still the same type.
#[test]
fn a_declared_result_is_the_type_that_its_caller_receives() {
    for unit in units(PAIR) {
        let ty = |name| variable(&unit, "Source::inherited", name);
        let definition = json!("def:single::Source::pair");
        let declared = row(&unit, "definitions", "id", &definition);
        assert_eq!(declared["callable"]["result"], ty("both")["id"]);
        let items = json!([ty("left")["id"], ty("right")["id"]]);
        assert_eq!(ty("both")["items"], items);

        let generic = method(&unit, "def:single::Source::pair", "type:&T#T=0");
        assert_eq!(generic["result"], variable(&unit, "read", "direct")["id"]);
    }
}

#[test]
fn every_implementor_assigns_its_own_type_to_each_place() {
    for unit in units(PAIR) {
        for (receiver, keys) in [
            ("type:&u8", ["rust:u16", "rust:u32"]),
            ("type:&i8", ["rust:u32", "rust:u16"]),
        ] {
            let used = method(&unit, "def:single::Source::pair", receiver);
            let result = row(&unit, "types", "id", &used["result"]);
            let items = result["items"].as_array().unwrap();
            assert_eq!(items.len(), 2);
            for (item, key) in items.iter().zip(keys) {
                let place = row(&unit, "types", "id", item);
                assert_eq!(place["kind"], "opaque");
                assert_eq!(place["modifiers"], json!(["rust:alias"]));
                let assigned = row(&unit, "types", "id", &place["normalized"]);
                assert_eq!(assigned["key"], key, "{receiver}");
            }
        }
    }
}

const DECLARATIONS: &str = r#"
pub trait Source<A, const N: usize> {
    fn one(&self) -> impl Copy;
    fn two(&self) -> impl Copy;
}
pub trait Other {
    fn one(&self) -> impl Copy;
    fn lent<'a>(&'a self, by: &'a u8) -> impl Copy;
}
pub fn read<T: Source<u8, 1> + Source<u8, 2> + Source<u16, 1> + Other, U: Other>(t: &T, u: &U) {
    let a = <T as Source<u8, 1>>::one(t);
    let b = <T as Source<u8, 1>>::two(t);
    let c = <T as Source<u8, 2>>::one(t);
    let d = <T as Source<u16, 1>>::one(t);
    let e = <T as Other>::one(t);
    let f = <U as Other>::one(u);
    let g = <T as Other>::lent(t, &1);
    let near = 2;
    let h = <T as Other>::lent(t, &near);
    let _ = (a, b, c, d, e, f, g, h);
}
"#;

#[test]
fn the_declaration_and_its_arguments_tell_anonymous_results_apart() {
    for unit in units(DECLARATIONS) {
        let ty = |name| variable(&unit, "read", name);
        let names = ["a", "b", "c", "d", "e", "f", "g"];
        let ids: BTreeSet<&str> = names.map(|name| ty(name)["id"].as_str().unwrap()).into();
        assert_eq!(ids.len(), names.len(), "{ids:?}");
        for name in names {
            assert_eq!(ty(name)["kind"], "opaque");
        }
        // A lifetime does not make another type.
        assert_eq!(ty("g")["id"], ty("h")["id"]);
    }
}

const CONTROLS: &str = r#"
pub trait Named {
    type First: Copy;
    fn named(&self) -> Self::First;
    fn anonymous(&self) -> impl Copy;
    async fn later(&self) -> u8;
}
pub fn plain() -> impl Copy { 1u8 }
pub fn read<T: Named>(input: &T, value: T::First) {
    let named = input.named();
    let free = plain();
    let anonymous = input.anonymous();
    let future = input.later();
    let _ = (named, free, anonymous, value);
    drop(future);
}
"#;

#[test]
fn only_an_anonymous_result_of_a_trait_adds_to_the_id() {
    for unit in units(CONTROLS) {
        let marked = |name| {
            let ty = variable(&unit, "read", name);
            let parts = ty["id"].as_str().unwrap().split("projection=");
            let marks: Vec<&str> = parts.skip(1).collect();
            assert!(marks.iter().all(|mark| mark.len() == 32), "{ty}");
            marks.len()
        };
        for (name, marks) in [
            ("named", 0),
            ("value", 0),
            ("free", 0),
            ("anonymous", 1),
            ("future", 1),
        ] {
            assert_eq!(marked(name), marks, "{name}");
        }
    }
}
