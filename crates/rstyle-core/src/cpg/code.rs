//! A function's text as a merge-risk comparison reads it: without what can't change what it
//! does, its ordinary comments, blank lines and the spaces that end a line. The frontend's own
//! nodes say where its strings are, so nothing in one reads as a comment.

use super::comments::CommentSyntax;
use super::model::{FileSpan, Function, Node, NodeKind};
use crate::facts::CommentKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::ops::Range;

/// What can open a string. Outside every literal the frontend gives, and every string the language's
/// syntax finds, one leaves it unknown where strings are, so the text is compared as it's written.
const QUOTES: [char; 3] = ['"', '\'', '`'];

/// A function's code in the order it's written.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Code(Vec<Piece>);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Piece {
    Text(String),
    /// A function written here on lines of its own, by name. It's compared as itself.
    Function(String),
}

/// A function written inside another, where it lies in the outer one's text.
pub struct Inner<'a> {
    pub at: Range<usize>,
    pub name: &'a str,
}

impl Code {
    /// The code of `source`, with each of `inner`, in order and apart, left out. `strings` is
    /// where its literals lie, in order.
    pub fn of(
        source: &str,
        (inner, strings): (&[Inner<'_>], &[Range<usize>]),
        syntax: &CommentSyntax,
    ) -> Self {
        read(source, (inner, strings), syntax).unwrap_or_else(|| as_written(source, inner))
    }

    /// Whether both are the same code. A function only one of them holds is an added or a removed
    /// one, which the comparison reports as itself. One both hold has to be in the same place.
    pub fn same(&self, other: &Self) -> bool {
        let (mine, others) = (self.functions(), other.functions());
        let both: BTreeSet<&str> = mine.intersection(&others).copied().collect();
        self.lines(&both) == other.lines(&both)
    }

    fn functions(&self) -> BTreeSet<&str> {
        let names = self.0.iter().filter_map(|piece| match piece {
            Piece::Function(name) => Some(name.as_str()),
            Piece::Text(_) => None,
        });
        names.collect()
    }

    /// Its lines, with a break and a name for each of `both`.
    fn lines(&self, both: &BTreeSet<&str>) -> Vec<(bool, &str)> {
        let mut lines = Vec::new();
        for piece in &self.0 {
            match piece {
                Piece::Text(text) => lines.extend(text.split('\n').map(|line| (false, line))),
                Piece::Function(name) if both.contains(name.as_str()) => {
                    lines.push((true, name.as_str()));
                }
                Piece::Function(_) => {}
            }
        }
        lines
    }
}

/// Where the literals of `function` lie in the text `span` holds, in order.
pub fn strings(function: &Function, span: &FileSpan) -> Vec<Range<usize>> {
    let literal = |node: &&Node| {
        node.literal.is_some() || matches!(node.kind, NodeKind::Literal | NodeKind::PatternLiteral)
    };
    let spans = function.nodes.iter().filter(literal);
    let mut found: Vec<_> = spans
        .filter_map(|node| node.span.as_ref())
        .filter(|at| at.file == span.file && span.start <= at.start && at.end <= span.end)
        .map(|at| at.start - span.start..at.end - span.start)
        .collect();
    found.sort_by_key(|at| (at.start, std::cmp::Reverse(at.end)));
    found
}

/// The text around the functions in it, as it's written.
fn as_written(source: &str, inner: &[Inner<'_>]) -> Code {
    let mut text = String::new();
    let mut from = 0;
    for function in inner {
        text.push_str(&source[from..function.at.start]);
        from = function.at.end;
    }
    text.push_str(&source[from..]);
    Code(vec![Piece::Text(text)])
}

/// The code of `source`, or `None` where a quote lies outside every string this finds.
fn read(
    source: &str,
    (inner, strings): (&[Inner<'_>], &[Range<usize>]),
    syntax: &CommentSyntax,
) -> Option<Code> {
    let mut written = Written::default();
    let (mut inner, mut strings) = (inner.iter().peekable(), strings.iter().peekable());
    let mut at = 0;
    while let Some(next) = source[at..].chars().next() {
        while strings.next_if(|string| string.start < at).is_some() {}

        if let Some(function) = inner.next_if(|function| function.at.start == at) {
            written.function(function.name, ends_line(source, function.at.end, syntax));
            at = function.at.end;
        } else if let Some(string) = strings.next_if(|string| string.start == at) {
            written.string(&source[string.clone()]);
            at = string.end;
        } else if let Some((end, kind)) = syntax.comment_at(source, at) {
            if kind != CommentKind::Ordinary {
                written.string(&source[at..end]);
            }
            at = end;
        } else if let Some(end) = syntax.string_at(source, at) {
            written.string(&source[at..end]);
            at = end;
        } else if QUOTES.contains(&next) {
            return None;
        } else {
            written.char(next);
            at += next.len_utf8();
        }
    }
    Some(written.done())
}

/// Whether no code follows `at` on its line.
fn ends_line(source: &str, at: usize, syntax: &CommentSyntax) -> bool {
    let line = source[at..].split('\n').next().unwrap_or_default();
    let next = at + line.len() - line.trim_start().len();
    let comment = syntax.comment_at(source, next);
    line.trim().is_empty() || comment.is_some_and(|(end, _)| end == at + line.len())
}

/// The code read so far.
#[derive(Default)]
struct Written {
    pieces: Vec<Piece>,
    /// The lines since the last function.
    text: Vec<String>,
    line: String,
    /// How much of the line is a string's, whose spaces count.
    kept: usize,
}

impl Written {
    fn char(&mut self, next: char) {
        match next {
            '\n' => self.end_line(),
            _ => self.line.push(next),
        }
    }

    fn string(&mut self, text: &str) {
        self.line.push_str(text);
        self.kept = self.line.len();
    }

    /// A function on lines of its own is named there. One inside a line is part of it.
    fn function(&mut self, name: &str, ends_line: bool) {
        if !self.line.trim().is_empty() || !ends_line {
            self.string(&format!("<{name}>"));
            return;
        }
        self.end_line();
        self.end_text();
        self.pieces.push(Piece::Function(name.to_owned()));
    }

    fn end_line(&mut self) {
        let mut line = std::mem::take(&mut self.line);
        let kept = std::mem::take(&mut self.kept);
        line.truncate(line.trim_end().len().max(kept));
        if !line.is_empty() {
            self.text.push(line);
        }
    }

    fn end_text(&mut self) {
        let text = std::mem::take(&mut self.text);
        if !text.is_empty() {
            self.pieces.push(Piece::Text(text.join("\n")));
        }
    }

    fn done(mut self) -> Code {
        self.end_line();
        self.end_text();
        Code(self.pieces)
    }
}

#[cfg(test)]
mod tests;
