//! A call through an object is answered with the one implementation there can be for its type.
//! An implementation that takes the default body, or that another crate has, is no function of
//! the graph, and two types can be printed alike.

use super::values::{answers, value_report};
use super::{TempDir, Value, captured_and_emitted, function, one_crate, parsed};

const DEFAULTS: &str = r#"
pub struct Unit;
pub trait Scale<const N: usize> { fn scale(&self) -> usize { N } }
impl Scale<1> for Unit { fn scale(&self) -> usize { 100 } }
impl Scale<2> for Unit {}
pub fn by_default() -> usize { let unit = Unit; let object: &dyn Scale<2> = &unit; object.scale() }
pub fn hand(object: &dyn Scale<2>) -> usize { object.scale() }
pub fn by_chain() -> usize { let unit = Unit; hand(&unit) }

pub trait Speak { fn say(&self) -> usize; fn name(&self) -> usize { 0 } }
impl Speak for Unit { fn say(&self) -> usize { 1 } fn name(&self) -> usize { 1 } }
pub fn stated() -> usize { let unit = Unit; let object: &dyn Speak = &unit; object.say() }
pub fn defined() -> usize { let unit = Unit; let object: &dyn Speak = &unit; object.name() }
pub fn hear(object: &dyn Speak) -> usize { object.say() }
pub fn heard() -> usize { let unit = Unit; hear(&unit) }
"#;

const SPELLINGS: &str = r#"
pub trait Speak { fn say(&self) -> usize; fn name(&self) -> usize { 0 } }
pub trait Go { fn go() -> usize; }
pub struct First;
pub struct Second;
const _: () = {
    mod m {
        pub struct X(pub u8);
        impl crate::Speak for X { fn say(&self) -> usize { 1 } fn name(&self) -> usize { 1 } }
    }
    impl Go for First {
        fn go() -> usize { let x = m::X(1); let object: &dyn Speak = &x; object.say() + object.name() }
    }
};
const _: () = {
    mod m {
        pub struct X(pub u16);
        impl crate::Speak for X { fn say(&self) -> usize { 2 } }
    }
    impl Go for Second {
        fn go() -> usize { let x = m::X(1); let object: &dyn Speak = &x; object.say() + object.name() }
    }
};
"#;

const AUXILIARY: &str = r#"
pub struct Usual<T = u8>(pub T);
pub trait Marker {}
pub trait Talk<const N: usize> { fn talk(&self) -> usize; }
impl<T: Marker> Talk<2> for T { fn talk(&self) -> usize { 2 } }
"#;

const LIBRARIES: &str = r#"
mod auxiliary { pub struct Usual; }
pub trait Speak { fn say(&self) -> usize; }
impl Speak for crate::auxiliary::Usual { fn say(&self) -> usize { 1 } }
impl<T> Speak for ::auxiliary::Usual<T> { fn say(&self) -> usize { 2 } }
pub fn usual() -> usize { let x = ::auxiliary::Usual(1u8); let object: &dyn Speak = &x; object.say() }

pub struct Unit;
impl ::auxiliary::Marker for Unit {}
impl ::auxiliary::Talk<1> for Unit { fn talk(&self) -> usize { 1 } }
pub fn across() -> usize { let unit = Unit; let object: &dyn ::auxiliary::Talk<2> = &unit; object.talk() }

pub trait Name { fn name(&self) -> usize; }
impl Name for first_twin::X { fn name(&self) -> usize { 1 } }
pub fn twin() -> usize { let x = first_twin::X; let object: &dyn Name = &x; object.name() }

pub trait Own { fn own(&self) -> usize; }
impl Own for Unit { fn own(&self) -> usize { 1 } }
impl Own for &second_twin::X { fn own(&self) -> usize { 2 } }
pub fn here() -> usize { let unit = Unit; let object: &dyn Own = &unit; object.own() }
"#;

const ON_THE_WAY: &str = r#"
pub struct Fault(u16);
impl From<u16> for Fault { fn from(n: u16) -> Fault { Fault(n) } }
pub fn fails(n: u16) -> Result<u8, u16> { Err(n) }
pub fn converted(n: u16) -> Result<u8, Fault> { let v = fails(n)?; Ok(v) }
pub fn direct(n: u16) -> Fault { Fault::from(n) }

pub fn plain(way: fn(u8) -> u8) -> u8 { way(1) }
pub fn named<'a>(way: fn(&'a u8) -> u8, x: &'a u8) -> u8 { way(x) }
"#;

const NESTED: &str = r#"
pub trait Both { fn both(&self) -> u8; }
pub fn nested() -> (u8, u8) {
    let first = {
        mod m {
            pub struct R;
            pub trait T { fn t(&self) -> u8; }
            impl T for R { fn t(&self) -> u8 { 3 } }
            impl crate::Both for R { fn both(&self) -> u8 { 5 } }
        }
        let r = m::R;
        let own: &dyn m::T = &r;
        let both: &dyn Both = &r;
        own.t() * 10 + both.both()
    };
    let second = {
        mod m {
            pub struct R;
            pub trait T { fn t(&self) -> u8; }
            impl T for R { fn t(&self) -> u8 { 4 } }
            impl crate::Both for R { fn both(&self) -> u8 { 6 } }
        }
        let r = m::R;
        let own: &dyn m::T = &r;
        let both: &dyn Both = &r;
        own.t() * 10 + both.both()
    };
    (first, second)
}
"#;

const REFERENCES: &str = r#"
pub struct A;
pub trait Pick { fn pick(&self) -> u8; }
impl Pick for A { fn pick(&self) -> u8 { 1 } }
impl<T> Pick for &T { fn pick(&self) -> u8 { 2 } }
pub fn owned() -> u8 { let a = A; let object: &dyn Pick = &a; object.pick() }
pub fn borrowed() -> u8 { let a = A; let r = &a; let object: &dyn Pick = &r; object.pick() }
"#;

const PROJECTED: &str = r#"
pub trait Config { type Item; const K: usize; }
pub struct X;
pub struct Y;
impl Config for X { type Item = Y; const K: usize = 2; }
pub trait Slot<const N: usize> { fn get(&self) -> u8; }
impl Slot<1> for Y { fn get(&self) -> u8 { 1 } }
impl Slot<{ X::K }> for <X as Config>::Item { fn get(&self) -> u8 { 2 } }
pub fn first() -> u8 { let y = Y; let object: &dyn Slot<1> = &y; object.get() }
pub fn second() -> u8 { let y = Y; let object: &dyn Slot<{ X::K }> = &y; object.get() }

pub trait Plain { fn plain(&self) -> u8; }
impl Plain for Y { fn plain(&self) -> u8 { 5 } }
pub fn plain() -> u8 { let y = Y; let object: &dyn Plain = &y; object.plain() }
"#;

/// What each call of a function enters, by name, or why that isn't known.
fn entered(report: &Value, name: &str) -> Vec<String> {
    let functions = report["functions"].as_array().unwrap();
    let named = |id: &Value| {
        let mut rows = functions.iter();
        let row = rows.find(|row| row["function"] == *id).unwrap();
        row["name"].as_str().unwrap().to_owned()
    };
    let calls = answers(report, name, "call_targets");
    let calls = calls.as_array().unwrap().iter();
    calls
        .map(|call| match call["bodies"].as_array() {
            Some(bodies) => bodies.iter().map(named).collect::<Vec<_>>().join("|"),
            None => format!("?{}", call["because"].as_str().unwrap()),
        })
        .collect()
}

fn answered(dir: &TempDir, expected: &[(&str, &[&str])]) {
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for paths in [captured, emitted] {
        let report = serde_json::from_str(&value_report(&paths, "json")).unwrap();
        for (name, calls) in expected {
            assert_eq!(entered(&report, name), *calls, "{name}");
        }
    }
}

#[test]
fn a_member_that_an_implementation_can_leave_out_has_no_answer() {
    answered(
        &one_crate(DEFAULTS),
        &[
            ("by_default", &["?implementation"]),
            ("by_chain", &["hand"]),
            ("defined", &["?implementation"]),
            ("stated", &["<Unit as Speak>::say"]),
            ("heard", &["hear", "<Unit as Speak>::say"]),
        ],
    );
}

#[test]
fn an_object_of_a_type_that_is_printed_like_another_has_no_answer() {
    let unknown: &[&str] = &["?implementation"; 2];
    answered(
        &one_crate(SPELLINGS),
        &[
            ("_::<impl Go for First>::go", unknown),
            ("_::<impl Go for Second>::go", unknown),
        ],
    );
}

#[test]
fn an_implementation_that_involves_another_crate_has_no_answer() {
    let dir = one_crate(LIBRARIES);
    let mut manifest = String::from(
        "[package]\nname = \"single\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n\
         exclude = [\"auxiliary\", \"first\", \"second\"]\n\n[dependencies]\n",
    );
    for (name, library, dependency, source) in [
        ("auxiliary", "auxiliary", "auxiliary", AUXILIARY),
        ("first", "twin", "first_twin", "pub struct X;"),
        ("second", "twin", "second_twin", "pub struct X;"),
    ] {
        let at = dir.path().join(name);
        std::fs::create_dir_all(at.join("src")).unwrap();
        let own = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
             [lib]\nname = \"{library}\"\n"
        );
        std::fs::write(at.join("Cargo.toml"), own).unwrap();
        std::fs::write(at.join("src/lib.rs"), source).unwrap();
        manifest += &format!("{dependency} = {{ path = \"{name}\", package = \"{name}\" }}\n");
    }
    std::fs::write(dir.path().join("Cargo.toml"), manifest).unwrap();
    answered(
        &dir,
        &[
            ("usual", &["?implementation"]),
            ("across", &["?implementation"]),
            ("twin", &["?implementation"]),
            ("here", &["<Unit as Own>::own"]),
        ],
    );
}

#[test]
fn what_runs_on_the_way_is_not_what_a_call_enters() {
    answered(
        &one_crate(ON_THE_WAY),
        &[
            ("converted", &["fails", "?implicit"]),
            ("direct", &["<Fault as std::convert::From<u16>>::from"]),
            ("plain", &["?parameter"]),
            ("named", &["?converted"]),
        ],
    );
}

/// The row of a list that has this ID in a field.
fn identified<'a>(rows: &'a Value, field: &str, id: &Value) -> &'a Value {
    let mut rows = rows.as_array().unwrap().iter();
    rows.find(|row| row[field] == *id).unwrap()
}

/// The two traits `T`, and their bodies, are printed alike. So only the IDs tell which one a call
/// means. The two types `R` still share one ID, so what both of them implement has no answer.
#[test]
fn traits_that_are_printed_alike_are_told_apart_by_their_ids() {
    let dir = one_crate(NESTED);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for paths in [captured, emitted] {
        let documents = parsed(&paths);
        let unit = &documents[0]["unit"];
        let report = serde_json::from_str(&value_report(&paths, "json")).unwrap();
        let alike = "<nested::m::R as nested::m::T>::t";
        assert_eq!(
            entered(&report, "nested"),
            [alike, "?implementation", alike, "?implementation"]
        );

        let calls = answers(&report, "nested", "call_targets");
        let references = &function(&documents, "nested")["refs"];
        let [first, second] = [(0, "3"), (2, "4")].map(|(at, value)| {
            let reference = identified(references, "node", &calls[at]["chain"][0]);
            let member = reference["target"]["id"].as_str().unwrap();
            let body = &calls[at]["bodies"][0];
            let definition = &identified(&unit["functions"], "id", body)["definition"];
            let definition = identified(&unit["definitions"], "id", definition);
            assert_eq!(definition["implements"], member);
            let known = identified(&report["functions"], "function", body)["known"].as_object();
            let known: Vec<_> = known.unwrap().values().map(|it| &it["value"]).collect();
            assert_eq!(known, [value], "{member}");
            (member, body)
        });
        assert_ne!(first.0, second.0);
        assert_ne!(first.1, second.1);
    }
}

#[test]
fn an_implementation_for_every_reference_leaves_the_answer_for_a_type() {
    answered(
        &one_crate(REFERENCES),
        &[
            ("owned", &["<A as Pick>::pick"]),
            ("borrowed", &["?implementation"]),
        ],
    );
}

/// `<X as Config>::Item` is `Y`, and `X::K` is 2. So `Y` has both implementations, and only one of
/// them is written for `Y`.
#[test]
fn an_implementation_for_an_associated_type_leaves_the_call_unknown() {
    answered(
        &one_crate(PROJECTED),
        &[
            ("first", &["?implementation"]),
            ("second", &["?implementation"]),
            ("plain", &["<Y as Plain>::plain"]),
        ],
    );
}
