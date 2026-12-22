use super::*;

/// The code of Python `source`, where `⟨name⟩` is a function and each quoted text is a literal.
fn code(source: &str) -> Code {
    let (mut inner, mut strings, mut from) = (vec![], vec![], 0);
    while let Some(open) = source[from..].find(['⟨', '"']).map(|at| from + at) {
        let quoted = source[open..].starts_with('"');
        let (width, close) = if quoted {
            (1, '"')
        } else {
            ('⟨'.len_utf8(), '⟩')
        };
        let end = open + width + source[open + width..].find(close).unwrap();
        from = end + close.len_utf8();
        if quoted {
            strings.push(open..from);
        } else {
            let name = &source[open + width..end];
            inner.push(Inner {
                at: open..from,
                name,
            });
        }
    }
    Code::of(source, (&inner, &strings), CommentSyntax::of("py"))
}

#[test]
fn comments_and_blank_lines_are_not_code() {
    let base = code("x = 1\ny = 2\n");
    for same in ["x = 1\n\n\n# why\ny = 2", "x = 1  # why\n  \ny = 2  \n"] {
        assert!(base.same(&code(same)), "{same}");
    }
    for other in ["x = 1\n    y = 2\n", "x = 1\n", "x = 1  # noqa\ny = 2\n"] {
        assert!(!base.same(&code(other)), "{other}");
    }
}

#[test]
fn a_string_is_compared_as_it_is_written() {
    let base = code("x = \"a  \n\n# b\"  # why\n");
    assert!(base.same(&code("x = \"a  \n\n# b\"")));
    for other in ["x = \"a\n\n# b\"", "x = \"a  \n# b\"", "x = \"a  \n\n# c\""] {
        assert!(!base.same(&code(other)), "{other}");
    }
}

#[test]
fn a_quote_outside_every_literal_leaves_the_text_as_written() {
    let code = |source| Code::of(source, (&[], &[]), CommentSyntax::of("rust"));
    assert!(!code("f!(\"a//b\")").same(&code("f!(\"a//c\")")));
    assert!(!code("f!(\"a\")\n").same(&code("f!(\"a\")\n\n")));
}

#[test]
fn a_docstring_the_frontend_gives_no_literal_for_is_a_string() {
    let code = |source| Code::of(source, (&[], &[]), CommentSyntax::of("py"));
    let base = "\"\"\"Isn't \\\"\"\" # it.\"\"\"  # why";
    assert!(code(base).same(&code(base.trim_end_matches("  # why"))));
    for other in ["\"\"\"Isn't \\\"\"\" # is.\"\"\"", "'a#b'", "'a#c'"] {
        assert!(!code(base).same(&code(other)), "{other}");
    }
    assert!(!code("'a#b'").same(&code("'a#c'")));
}

#[test]
fn a_function_only_one_run_holds_is_not_a_change_to_what_holds_it() {
    let base = code("x = 1\n\n\n⟨f⟩\n\n\ny = 2\n");
    assert!(base.same(&code("x = 1\n\n\n⟨f⟩  # why\n\n\n# why\n⟨g⟩\n\n\ny = 2\n")));
    assert!(base.same(&code("x = 1\ny = 2\n")));
    for other in ["x = 1\ny = 2\n⟨f⟩\n", "x = 1\n⟨g⟩\ny = 3\n"] {
        assert!(!base.same(&code(other)), "{other}");
    }
    assert!(!code("x = ⟨f⟩ + 1").same(&code("x = ⟨g⟩ + 1")));
    assert!(!code("a\nb").same(&code("a⟨f⟩b")));
}
