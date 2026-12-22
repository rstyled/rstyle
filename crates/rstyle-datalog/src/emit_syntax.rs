//! Tests on the CFG and the operators and operands in the function's syntax tree.

use std::collections::HashSet;

use rstyle_core::cpg::model::{Function, Node, NodeKind};

use crate::emit::{Arg, Emitter, Rel};

pub(crate) fn emit_syntax(emitter: &mut Emitter, fn_id: &str, function: &Function) {
    let function_id = Arg::Str(fn_id);
    let branches = emit_branches(emitter, function_id, function);
    for node in &function.nodes {
        if branches.contains(node.id.as_str()) {
            emitter.row(
                Rel::BranchCondition,
                &[function_id, Arg::Str(&node.id), Arg::Str(condition(node))],
            );
        }
        if let Some(op) = &node.operator {
            emit_operator(emitter, function_id, node, op);
        }
    }
}

fn emit_branches<'a>(
    emitter: &mut Emitter,
    function_id: Arg<'_>,
    function: &'a Function,
) -> HashSet<&'a str> {
    let mut branches = HashSet::new();
    for edge in crate::emit_cfg::graphs(&function.cfg).flat_map(|graph| graph.edges) {
        let truth = match edge.kind.as_str() {
            "true" => true,
            "false" => false,
            _ => continue,
        };
        branches.insert(edge.source.as_str());
        emitter.row(
            Rel::BranchTaken,
            &[
                function_id,
                Arg::Str(&edge.source),
                Arg::Str(&edge.target),
                Arg::Bool(truth),
            ],
        );
    }

    branches
}

/// The CFG source is the test, including for individual short-circuit operands
/// and implicit iteration tests. A statement can wrap the test, and a block can
/// run an initializer before it. A labeled block can also yield via a break.
pub(crate) fn condition(node: &Node) -> &str {
    match (node.kind, node.children.as_slice()) {
        (NodeKind::Block, [.., test]) if node.label.is_none() => test,
        (NodeKind::ExpressionStatement, [test]) => test,
        _ => &node.id,
    }
}

/// Operators and compound assignments both record their operands in source order.
fn emit_operator(emitter: &mut Emitter, function_id: Arg<'_>, node: &Node, op: &str) {
    let id = Arg::Str(&node.id);
    emitter.row(Rel::Operator, &[function_id, id, Arg::Str(op)]);
    for (position, child) in node.children.iter().enumerate() {
        emitter.row(
            Rel::Operand,
            &[function_id, id, Arg::Int(position as i64), Arg::Str(child)],
        );
    }
}
