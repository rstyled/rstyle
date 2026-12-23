//! The text of the constructs that make, borrow and read a sequence. As for the others, the
//! line ends at one whose text holds anything the tree doesn't account for.
use super::super::accesses::lookup;
use super::super::sequences::written_type;
use super::{Line, separates, spelled};
use crate::cpg::model::{Node, NodeKind};

impl Line<'_, '_, '_> {
    pub(super) fn accounts_for_elements(&self, node: &Node, gaps: &[&str]) -> bool {
        let Some(rules) = self.part.elements else {
            return false;
        };
        match (node.kind, gaps) {
            (NodeKind::Array, [text]) => compact(text) == "[]",
            (NodeKind::Array, [open, between @ .., close]) => {
                *open == "[" && between.iter().all(|gap| *gap == ",") && closes(close, "]")
            }
            (NodeKind::IndexAccess, [before, open, close]) => {
                before.is_empty() && *open == "[" && *close == "]"
            }
            (NodeKind::Reference, [sign, after]) => *sign == rules.borrow && after.is_empty(),
            (NodeKind::Call, [before, name, close]) => {
                let called = lookup(self.facts, rules, node);
                before.is_empty()
                    && called.is_some_and(|rule| compact(name) == format!(".{}(", rule.written))
                    && closes(close, ")")
            }
            (NodeKind::LocalDeclaration, [before, colon, equals, after]) => {
                spelled(before, "")
                    && *colon == ":"
                    && *equals == "="
                    && separates(after)
                    && self.has_a_written_type(node, &rules.borrow)
            }
            _ => false,
        }
    }

    /// Whether the middle child of a declaration is a type whose text holds nothing to run.
    fn has_a_written_type(&self, node: &Node, borrow: &str) -> bool {
        let middle = node.children.get(1);
        let middle = middle.and_then(|id| self.facts.body.node(id).ok());
        middle
            .filter(|ty| written_type(ty))
            .and_then(|ty| self.written(ty))
            .is_some_and(|gaps| matches!(&gaps[..], [text] if is_a_type(text, borrow)))
    }
}

/// Whether text ends a list, which can have a comma after its last item.
fn closes(text: &str, bracket: &str) -> bool {
    let text = compact(text);
    text.strip_prefix(',').unwrap_or(&text) == bracket
}

fn compact(text: &str) -> String {
    text.split_whitespace().collect()
}

/// Whether text is made of names, borrows and brackets, with a length only inside brackets.
fn is_a_type(text: &str, borrow: &str) -> bool {
    let mut open = 0_usize;
    let text = text.replace(borrow, " ");
    let fits = text.chars().all(|c| match c {
        '[' => {
            open += 1;
            true
        }
        ']' if open > 0 => {
            open -= 1;
            true
        }
        ';' => open > 0,
        _ => spelled(c.encode_utf8(&mut [0; 4]), ":"),
    });
    fits && open == 0 && !text.trim().is_empty()
}

#[cfg(test)]
mod tests;
