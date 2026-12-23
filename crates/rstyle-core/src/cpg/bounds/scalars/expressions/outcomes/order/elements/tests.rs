use super::super::super::Reach;
use super::super::super::constants::tests::found_in;
use super::super::super::tests::{Body, from_borrow, from_list, placed};
use serde_json::json;

/// How far the access of `body` is certain to run when the body is written as `text`. Each
/// part is a node and what it's written as.
fn reach(body: &Body, text: &str, parts: &[(&str, &str)]) -> Reach {
    let mut parts = parts.to_vec();
    parts.push(("top.block", text));
    let found = found_in(&placed(body.document(), text, &parts), "checked");
    found.accesses["found"].reach
}

const ITEMS: [(&str, &str); 3] = [("items1", "1"), ("items2", "2"), ("items3", "3")];

/// `items[n]` or `items.find(n)`, written as `text` with the array as `array`.
fn access(text: &str, array: &str, lookup: bool) -> Reach {
    let body = Body::new().list("items").literal("n", "count", 9);
    let body = if lookup {
        body.set("items", "adjustments", from_list())
            .find("found", "items", "n")
            .block("top.block", "maybe", &["found"])
    } else {
        body.index("found", "items", "n")
            .block("top.block", "type:u32", &["found"])
    };
    let mut parts = ITEMS.to_vec();
    parts.extend([("items", array), ("n", "9"), ("found", text)]);
    reach(&body, &format!("{{ {text} }}"), &parts)
}

#[test]
fn an_index_is_an_array_and_brackets() {
    for (text, array) in [
        ("[1, 2, 3][9]", "[1, 2, 3]"),
        ("[1,2,3][ 9 ]", "[1,2,3]"),
        ("[1, 2, 3,][9]", "[1, 2, 3,]"),
        ("[1, 2, 3 , ][9]", "[1, 2, 3 , ]"),
        ("[\n1, // f()\n2, 3][9]", "[\n1, // f()\n2, 3]"),
    ] {
        assert_eq!(access(text, array, false), Reach::Always, "{text}");
    }
    for (text, array) in [
        ("[1, 2, 3][f(9)]", "[1, 2, 3]"),
        ("[1, 2, 3][9 + 0]", "[1, 2, 3]"),
        ("[1, 2, 3][9]?", "[1, 2, 3]"),
        ("![1, 2, 3][9]", "[1, 2, 3]"),
        ("[1, 2, 3].at[9]", "[1, 2, 3]"),
        ("[1, 2, 3]()[9]", "[1, 2, 3]"),
        ("[1, f(), 2, 3][9]", "[1, f(), 2, 3]"),
        ("[1, 2; 3][9]", "[1, 2; 3]"),
        ("[1, 2, 3; 4][9]", "[1, 2, 3; 4]"),
        ("[1, 2, 3, f()][9]", "[1, 2, 3, f()]"),
        ("[1, 2, 3,,][9]", "[1, 2, 3,,]"),
        ("list![1, 2, 3][9]", "list![1, 2, 3]"),
        ("[!1, 2, 3][9]", "[!1, 2, 3]"),
    ] {
        assert_eq!(access(text, array, false), Reach::Unknown, "{text}");
    }
}

#[test]
fn a_lookup_is_its_name_and_one_argument() {
    for text in [
        "[1, 2, 3].find(9)",
        "[1, 2, 3]\n    .find( 9, )",
        "[1, 2, 3] . find (9)",
    ] {
        assert_eq!(access(text, "[1, 2, 3]", true), Reach::Always, "{text}");
    }
    for text in [
        "[1, 2, 3].other(9)",
        "[1, 2, 3].find(f(9))",
        "[1, 2, 3].find(9).find()",
        "[1, 2, 3].find::<T>(9)",
        "[1, 2, 3].find(9)?",
        "[1, 2, 3]?.find(9)",
        "[1, 2, 3].f().find(9)",
        "find([1, 2, 3], 9)",
        "[1, 2, 3].find(9, f())",
    ] {
        assert_eq!(access(text, "[1, 2, 3]", true), Reach::Unknown, "{text}");
    }
}

/// `local all: ty = whole; all.find(9)`, by its declaration and its initializer.
fn declared(declaration: &str, ty: &str, whole: &str) -> Reach {
    let body = Body::new().list("items");
    let body = body
        .step("whole", ("reference", "list_borrow"), &["items"])
        .set("whole", "adjustments", from_borrow())
        .local("all", "view_borrow", "whole")
        .read("again", "view_borrow", "all")
        .set(
            "again",
            "adjustments",
            json!([{"kind":"auto_deref","target":"view"}]),
        )
        .literal("n", "count", 9)
        .index("found", "again", "n")
        .block("top.block", "type:u32", &["all.declared", "found"]);
    let mut parts = ITEMS.to_vec();
    parts.extend([
        ("items", "[1, 2, 3]"),
        ("whole", whole),
        ("all", "all"),
        ("all.type", ty),
        ("all.declared", declaration),
        ("again", "again"),
        ("n", "9"),
        ("found", "again[9]"),
    ]);
    reach(&body, &format!("{{ {declaration} again[9] }}"), &parts)
}

#[test]
fn a_declaration_has_a_type_and_one_initializer() {
    let whole = "&[1, 2, 3]";
    for ty in [
        "&[number]",
        "& [ a::number ]",
        "&[number; 7]",
        "&&[[number; 7]; 8]",
        "view",
    ] {
        let text = format!("local all: {ty} = {whole};");
        assert_eq!(declared(&text, ty, whole), Reach::Always, "{ty}");
    }
    for ty in [
        "&[number; f()]",
        "&[number; {7}]",
        "&'a [number]",
        "[number",
        "number]",
        "number; 7",
        "view<number>",
        "&",
    ] {
        let text = format!("local all: {ty} = {whole};");
        assert_eq!(declared(&text, ty, whole), Reach::Unknown, "{ty}");
    }
}

#[test]
fn what_a_declaration_does_not_account_for_ends_the_line() {
    let (ty, whole) = ("&[number]", "&[1, 2, 3]");
    for text in [
        "local all: &[number] = !&[1, 2, 3];",
        "local all: &[number] = f(&[1, 2, 3]);",
        "local all: &[number] == &[1, 2, 3];",
        "local all: &[number] = &[1, 2, 3] else { f() };",
        "local all: &[number] = &[1, 2, 3]; f();",
        "local !all: &[number] = &[1, 2, 3];",
        "local all as: &[number] = &[1, 2, 3];",
    ] {
        assert_eq!(declared(text, ty, whole), Reach::Unknown, "{text}");
    }
    for whole in ["&mut [1, 2, 3]", "&&[1, 2, 3]", "f[1, 2, 3]", "*[1, 2, 3]"] {
        let text = format!("local all: {ty} = {whole};");
        assert_eq!(declared(&text, ty, whole), Reach::Unknown, "{text}");
    }
    let spaced = "local all : &[number] = & [1, 2, 3] ;";
    assert_eq!(declared(spaced, ty, "& [1, 2, 3]"), Reach::Always);
}
