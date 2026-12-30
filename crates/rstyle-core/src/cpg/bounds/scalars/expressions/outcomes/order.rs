//! What every run of a body evaluates first, read from its tree and checked against its text.
//! A flow that lost an edge still looks like a straight line, and a tree that lost a statement
//! still looks whole. The text between the nodes shows either loss, so the line ends at the
//! first construct whose text holds anything the tree doesn't account for.
use super::{Facts, IntegerOutcomes, Node, NodeKind, Part};
use crate::cpg::comments::CommentSyntax;
use crate::cpg::model::{FileSpan, Origin};

mod elements;

/// Nesting past this ends the line.
const NESTING: usize = 256;

/// Text that separates statements and evaluates nothing.
const SEPARATORS: &str = "{};";

/// The nodes in the order they're evaluated, each after the operands it needs, up to the first
/// that might branch, leave, or be something else than the tree says.
pub(super) fn line<'a>(
    facts: &Facts<'_, 'a>,
    contract: &IntegerOutcomes,
    comments: &CommentSyntax,
    part: Part<'_, 'a>,
) -> Vec<&'a str> {
    let mut line = Line {
        facts,
        contract,
        comments,
        part,
        found: Vec::new(),
    };
    if line.holds_the_body() {
        let body = &facts.body.function.root;
        line.enter(part.constant.map_or(body, |block| &block.id), NESTING);
    }
    line.found
}

struct Line<'b, 'f, 'a> {
    facts: &'b Facts<'f, 'a>,
    contract: &'b IntegerOutcomes,
    comments: &'b CommentSyntax,
    part: Part<'b, 'a>,
    found: Vec<&'a str>,
}

impl<'a> Line<'_, '_, 'a> {
    /// Whether the root is all of the body, and holds every node of it.
    fn holds_the_body(&self) -> bool {
        let function = self.facts.body.function;
        let Ok(root) = self.facts.body.root() else {
            return false;
        };
        let around = root.span.as_ref().and_then(|body| {
            let parts = [&function.signature.span, body];
            self.gaps(&function.span, &parts)
        });
        root.kind == NodeKind::Block
            && around.is_some_and(|gaps| gaps.iter().all(String::is_empty))
            && self.reached(root) == function.nodes.len()
    }

    /// How many nodes hang from `root`. No node has two parents.
    fn reached(&self, root: &'a Node) -> usize {
        let mut waiting = vec![root];
        let mut count = 0;
        while let Some(node) = waiting.pop() {
            count += 1;
            waiting.extend(self.facts.body.children(node).unwrap_or_default());
        }
        count
    }

    /// Adds what evaluating a node evaluates. None ends the line.
    fn enter(&mut self, id: &str, depth: usize) -> Option<()> {
        let node = self.facts.body.node(id).ok()?;
        let depth = depth.checked_sub(1)?;
        let gaps = self.written(node)?;
        let gaps: Vec<_> = gaps.iter().map(String::as_str).collect();
        if !self.accounts_for(node, &gaps) {
            return None;
        }
        let (first, last) = match node.kind {
            // The initializer comes first, and the pattern is bound after it. A written type
            // between them isn't evaluated.
            NodeKind::LocalDeclaration => {
                let last = node.children.len() - 1;
                (&node.children[last..], &node.children[..1])
            }
            _ => (&node.children[..], &node.children[..0]),
        };
        for child in first {
            self.enter(child, depth)?;
        }
        if node.kind == NodeKind::Return {
            return None;
        }
        self.found.push(&node.id);
        for child in last {
            self.enter(child, depth)?;
        }
        Some(())
    }

    /// Whether a node is of a kind that evaluates each child once and in order, and its text
    /// holds nothing else that could be evaluated.
    fn accounts_for(&self, node: &Node, gaps: &[&str]) -> bool {
        match (node.kind, gaps) {
            (NodeKind::Literal, [text]) => !text.is_empty() && spelled(text, "."),
            (NodeKind::Identifier, [text]) => !text.is_empty() && spelled(text, ":"),
            (NodeKind::PatternBinding | NodeKind::PatternWildcard, [text]) => {
                !text.is_empty() && spelled(text, "")
            }
            (NodeKind::Operator, gaps) => {
                let name = node.operator.as_ref();
                name.and_then(|name| self.contract.in_order.get(name))
                    .is_some_and(|token| operator(gaps, token))
            }
            (NodeKind::Cast, [before, ty]) => before.is_empty() && spelled(ty, ":"),
            (NodeKind::LocalDeclaration, [before, middle, after]) => {
                spelled(before, "") && binds(middle) && separates(after)
            }
            (NodeKind::Return, [before, after]) => spelled(before, "") && separates(after),
            (NodeKind::ExpressionStatement, [before, after]) => {
                before.is_empty() && separates(after)
            }
            (NodeKind::Block, [first, rest @ ..]) => {
                let first = node.modifiers.iter().fold(*first, |text, name| {
                    text.trim_start()
                        .strip_prefix(name.as_str())
                        .unwrap_or(text)
                });
                separates(first) && rest.iter().all(|gap| separates(gap))
            }
            _ => self.accounts_for_elements(node, gaps),
        }
    }

    /// The text of a node the source spells out before, between and after its children,
    /// without the parentheses each child is written in.
    fn written(&self, node: &Node) -> Option<Vec<String>> {
        let known = &self.contract.transparent_modifiers;
        let constant = self.part.constant.is_some_and(|block| block.id == node.id);
        if node.synthetic
            || node.provenance.origin != Origin::Source
            || node.label.is_some()
            || (!constant && node.modifiers.iter().any(|name| !known.contains(name)))
        {
            return None;
        }
        let children = self.facts.body.children(node).ok()?;
        let spans: Option<Vec<_>> = children.iter().map(|child| child.span.as_ref()).collect();
        let mut gaps = self.gaps(node.span.as_ref()?, &spans?)?;
        for (at, child) in children.iter().enumerate() {
            for _ in 0..child.parentheses.unwrap_or_default() {
                gaps[at] = gaps[at].strip_suffix('(')?.trim_end().to_owned();
                gaps[at + 1] = gaps[at + 1].strip_prefix(')')?.trim_start().to_owned();
            }
        }
        Some(gaps)
    }

    /// The text of `span` outside `parts`, which lie inside it in order, without comments.
    fn gaps(&self, span: &FileSpan, parts: &[&FileSpan]) -> Option<Vec<String>> {
        let text = self.facts.sources.between(span, span).ok()?;
        let mut at = 0;
        let mut gaps = Vec::with_capacity(parts.len() + 1);
        for part in parts {
            if part.file != span.file {
                return None;
            }
            gaps.push(text.get(at..part.start.checked_sub(span.start)?)?);
            at = part.end.checked_sub(span.start)?;
        }
        gaps.push(text.get(at..)?);
        gaps.into_iter()
            .map(|gap| Some(self.comments.without_comments(gap)?.trim().to_owned()))
            .collect()
    }
}

/// Whether `text` holds only words, spaces and `marks`.
fn spelled(text: &str, marks: &str) -> bool {
    text.chars()
        .all(|c| c.is_alphanumeric() || c == '_' || c.is_whitespace() || marks.contains(c))
}

fn separates(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_whitespace() || SEPARATORS.contains(c))
}

/// Whether the text around an operator's operands is its token alone.
fn operator(gaps: &[&str], token: &str) -> bool {
    match gaps {
        [sign, after] => *sign == token && after.is_empty(),
        [before, sign, after] => before.is_empty() && *sign == token && after.is_empty(),
        _ => false,
    }
}

/// Whether the text between a pattern and its initializer is a type, if any, and one `=`.
fn binds(text: &str) -> bool {
    text.strip_suffix('=').is_some_and(|ty| {
        let ty = ty.trim();
        ty.is_empty() || (ty.starts_with(':') && spelled(ty, ":"))
    })
}

#[cfg(test)]
mod tests;
