//! Track the FIFO only while a fresh channel is private to the current frame
//! and its path has no incoming join or outgoing alternative.
use super::{Derived, Flow, Vertex, channels::Communication};
use crate::cpg::model::{AccessMode, Function};
use std::collections::{HashMap, HashSet, VecDeque};

pub(super) const BUFFERED_SEND: &str = "immediate_buffered_send";

fn private<'a>(f: &'a Function, own: &Derived) -> HashMap<&'a str, VecDeque<String>> {
    let reads: HashSet<&str> = own
        .communications
        .values()
        .filter(|c| c.capacity.is_some())
        .map(|c| c.channel.as_str())
        .collect();
    let mut writes = HashMap::<&str, usize>::new();
    let mut disqualified = HashSet::new();
    for a in &f.accesses {
        match a.mode {
            AccessMode::Write => {
                *writes.entry(&a.symbol).or_default() += 1;
            }
            AccessMode::Read if reads.contains(a.node.as_str()) => (),
            _ => {
                disqualified.insert(a.symbol.as_str());
            }
        }
    }
    writes
        .into_iter()
        .filter(|(sym, n)| *n == 1 && !disqualified.contains(*sym))
        .map(|(s, _)| (s, VecDeque::new()))
        .collect()
}

pub(super) fn attach(f: &Function, graph: &Flow<'_>, own: &mut Derived) {
    if !own
        .communications
        .values()
        .any(|c| c.capacity.is_some_and(|n| n > 0))
    {
        return;
    }
    let mut queues = private(f, own);
    if queues.is_empty() {
        return;
    }
    for cursor in straight_line(graph) {
        if let Some(row) = own.communications.get_mut(graph.id(cursor))
            && !complete(row, &mut queues)
        {
            break;
        }
    }
}

// Untracked channels cannot change a private queue. A blocking operation
// on a tracked channel ends the straight-line simulation.
fn complete(row: &mut Communication, queues: &mut HashMap<&str, VecDeque<String>>) -> bool {
    let (Some(binding), Some(capacity)) = (row.binding.as_deref(), row.capacity) else {
        return true;
    };
    let Some(queue) = queues.get_mut(binding) else {
        return true;
    };
    if let Some(value) = &row.sent_value {
        if queue.len() as u64 >= capacity {
            return false;
        }
        row.completion = BUFFERED_SEND.into();
        queue.push_back(value.clone());
    } else if let Some(value) = queue.pop_front() {
        row.completion = "immediate_buffered_receive".into();
        row.queued_value_source = Some(value);
    } else {
        return false;
    }
    true
}

fn straight_line(graph: &Flow<'_>) -> impl Iterator<Item = Vertex> {
    let mut seen = HashSet::new();
    std::iter::successors(Some(graph.entry()), move |&cursor| {
        let [next] = graph.forward.successors[cursor].as_slice() else {
            return None;
        };
        (graph.forward.predecessors[*next].len() == 1).then_some(*next)
    })
    .take_while(move |&cursor| seen.insert(cursor))
}
