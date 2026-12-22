//! A profile that contradicts itself is refused when it is read.

use super::{Contracts, PROFILE, tuned};

fn refused(profile: &str, change: &str) {
    assert!(Contracts::parse_all(&[profile]).is_err(), "{change}");
}

#[test]
fn invalid_profiles_cannot_change_the_shape_or_reuse_an_operation() {
    assert!(Contracts::parse_all(&[PROFILE]).is_ok());
    for (from, to) in [
        ("bits = 8", "bits = 3"),
        ("sample:byte", "foreign:byte"),
        ("sample:Window.test", "sample:Tail.test"),
        ("sample:Closed.start", "sample:Closed.test"),
        ("base::Tail", "base::Window"),
        ("argument = 1", "argument = 0"),
        ("argument = 1", "argument = 2"),
        ("member = \"limit\"", "member = \"first\""),
        ("member = \"last\"", "argument = 0"),
        ("layout = \"fields\"", "layout = \"empty\""),
        ("layout = \"constructor\"", "layout = \"fields\""),
        (
            "owner = { trait = { identity = \"base::Bounds\", receiver = 0 } }",
            "",
        ),
        ("identity = \"base::Bounds\"", "identity = \"base::Window\""),
        ("identity = \"base::Bounds\"", "identity = \" \""),
        ("receiver = 0", "receiver = 2"),
        ("receiver = 0", "receiver = 0, kind = \"trait\""),
        ("parameters = [0]", "parameters = []"),
        ("parameters = [0]", "parameters = [0, 1]"),
        ("modifiers = [] }", "modifiers = [\"\"] }"),
        ("arguments = [\"element\"]", "arguments = []"),
        ("arguments = [\"element\"]", "arguments = [\"record\"]"),
        (
            "arguments = [\"element\"]",
            "arguments = [\"element\", \"element\"]",
        ),
        ("arguments = [\"element\", \"element\"]", "arguments = []"),
        (
            "arguments = [\"record\", \"element\", \"element\"]",
            "arguments = [\"element\"]",
        ),
        (
            "generics = 0\narguments = [\"element\"]",
            "generics = 0\narguments = []",
        ),
    ] {
        assert!(PROFILE.contains(from), "{from}");
        refused(&PROFILE.replacen(from, to, 1), &format!("{from} to {to}"));
    }
}

#[test]
fn a_scalar_is_a_named_type_of_the_namespace_and_a_role_is_not_a_scalar() {
    for (from, to) in [
        ("sample:byte", "other:byte"),
        ("sample:byte", "sample: "),
        ("result = \"sample:flag\"", "result = \"sample:none\""),
        ("\"sample:byte\" =", "\"sample:flag\" ="),
        ("\"sample:byte\" =", "\"sample:none\" ="),
        ("sample:Window.test", "other:Window.test"),
        ("sample:Window.test", "sample:byte"),
        ("sample:Window.test", "sample: "),
    ] {
        assert!(PROFILE.contains(from), "{from}");
        refused(&PROFILE.replace(from, to), &format!("{from} to {to}"));
    }
}

#[test]
fn a_name_is_given_once_and_is_not_blank() {
    for (from, to) in [
        ("[\"pure\"]", "[\"pure\", \"pure\"]"),
        ("[\"sealed\"]", "[\"sealed\", \"sealed\"]"),
        ("member = \"last\"", "member = \" \""),
    ] {
        assert!(PROFILE.contains(from), "{from}");
        refused(&PROFILE.replace(from, to), &format!("{from} to {to}"));
    }
}

#[test]
fn a_form_with_ends_states_them_and_has_one_type_argument() {
    for (form, lines) in [
        (
            "Through",
            &["upper = { member = \"last\", inclusive = true }"][..],
        ),
        (
            "Closed",
            &[
                "lower = { argument = 0, inclusive = true }",
                "upper = { argument = 1, inclusive = true }",
            ],
        ),
    ] {
        let none: Vec<_> = lines.iter().map(|line| (*line, "")).collect();
        refused(&tuned(&format!("{form}\""), &none), form);
    }
    let one = "arguments = [\"element\"]";
    let two = "arguments = [\"element\", \"element\"]";
    let profile = tuned("Window\"", &[(one, two)]);
    let owner = "owner = { implementation = { kind = \"other\", parameters = [0]";
    let owners = "owner = { implementation = { kind = \"other\", parameters = [0, 3]";
    refused(&profile.replacen(owner, owners, 1), "two type arguments");
}

#[test]
fn only_the_constructor_layout_has_a_constructor_and_it_is_declared_for_the_record() {
    let table = "[pure_expressions.interval_membership.forms.\"sample:Closed\".constructor]\n";
    let (before, rest) = PROFILE.split_once(table).unwrap();
    let (body, after) = rest.split_once("\n\n").unwrap();
    refused(&format!("{before}{after}"), "no constructor");
    let other = table.replace("Closed", "Window");
    let body = body.replace("Closed", "Window");
    refused(&format!("{PROFILE}\n{other}{body}\n"), "a second way");
    for parameters in ["[]", "[0, 1]"] {
        let changes = [("[0]", parameters)];
        refused(&tuned("Closed\".constructor", &changes), parameters);
    }
}

#[test]
fn a_profile_without_types_or_forms_is_a_mistake() {
    let without = |text: &str| {
        let kept = PROFILE.lines().filter(|line| !line.contains(text));
        kept.collect::<Vec<_>>().join("\n")
    };
    refused(&without("= { bits ="), "no integer types");
    let forms = "[pure_expressions.interval_membership.forms";
    let (before, _) = PROFILE.split_once(forms).unwrap();
    refused(&format!("{before}{forms}]\n"), "no forms");
}
