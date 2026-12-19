//! Only retain evidence requested by the query. The public relations depend
//! on candidate selection so strict batches can prune them independently.

use super::Verdict;
use datafox::{Atom, Term, Value};
use std::num::NonZeroUsize;

#[derive(Default)]
pub(super) struct Witness<'a> {
    pub edges: Option<Vec<(&'a str, &'a str, &'a str)>>,
    pub values: Option<Vec<(&'a str, i128)>>,
}

pub(crate) type Link = Option<NonZeroUsize>;

// An accepted effect stores one link to its callee's derivation. Even
// recursive summaries point backwards in this arena, never to themselves.
pub(crate) struct Frame<'a> {
    pub at: (&'a str, &'a str, &'a str),
    pub kind: &'a str,
    pub next: Link,
}

pub(super) struct Output<'a> {
    pub verdict: Option<&'static str>,
    pub edges: Option<&'static str>,
    pub values: Option<&'static str>,
    pub frames: Option<&'static str>,
    pub facts: &'a mut Vec<Atom>,
}

impl Output<'_> {
    pub fn trace<'a>(&self) -> Witness<'a> {
        Witness {
            edges: self.edges.map(|_| Vec::new()),
            values: self.values.map(|_| Vec::new()),
        }
    }

    pub fn emit(&mut self, row: &[Value], verdict: Verdict, trace: Witness<'_>) {
        if let Some(name) = self.verdict {
            self.facts
                .push(fact(name, row, [verdict.0.into(), verdict.1.into()]));
        }
        if let (Some(name), Some(edges)) = (self.edges, trace.edges) {
            for (index, (from, to, kind)) in edges.into_iter().enumerate() {
                let edge = [(index as i64).into(), from.into(), to.into(), kind.into()];
                self.facts.push(fact(name, row, edge));
            }
        }
        if let (Some(name), Some(values)) = (self.values, trace.values) {
            for (symbol, n) in values {
                let value = [symbol.into(), Value::string(n.to_string())];
                self.facts.push(fact(name, row, value));
            }
        }
    }

    pub fn chain(
        &mut self,
        row: &[Value],
        (endpoint, mut link): (&str, Link),
        frames: &[Frame<'_>],
    ) {
        let Some(name) = self.frames else { return };
        let mut depth = 0_i64;
        while let Some(index) = link {
            let frame = &frames[index.get() - 1];
            let (owner, entry, site) = frame.at;
            let values = [
                endpoint.into(),
                depth.into(),
                owner.into(),
                entry.into(),
                site.into(),
                frame.kind.into(),
            ];
            self.facts.push(fact(name, row, values));
            depth += 1;
            link = frame.next;
        }
    }
}

fn fact<const N: usize>(name: &str, row: &[Value], extra: [Value; N]) -> Atom {
    let fields = row.iter().cloned().chain(extra);
    Atom {
        predicate: name.into(),
        args: fields.map(Term::Const).collect(),
    }
}
