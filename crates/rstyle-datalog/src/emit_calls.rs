//! Join value-flow indices back to the tree of the document that produced them.

use rstyle_core::cpg::defects::Examined;
use rstyle_core::cpg::defects::value_flow::{CallSite, call_sites};
use rstyle_core::cpg::model::{Producer, Unit};
use rstyle_core::cpg::records::{Measured, Record};
use rstyle_core::cpg::tree::{Body, Tables};

use crate::emit::{Arg, Emitter, Rel};

pub(crate) fn emit_calls(
    emitter: &mut Emitter,
    unit: &Unit,
    producer: &Producer,
    records: &[Record],
) -> Result<(), String> {
    let tables = Tables::for_producer(unit, producer)?;
    let functions = unit.functions.as_deref().unwrap_or_default();

    // records() preserves document order. Use the same eligibility as flow_call.
    for (function, record) in functions.iter().zip(records) {
        let Some(Examined::Read { flows, .. }) = &record.defects else {
            continue;
        };
        if !matches!(record.measured, Measured::Known(_)) || flows.calls.is_empty() {
            continue;
        }
        let sites = call_sites(&Body::new(function)?, &tables)?;
        if sites.len() != flows.calls.len() {
            return Err(format!(
                "Call sites disagree with value flows in {}",
                record.identity
            ));
        }
        emit_sites(emitter, Arg::Str(&record.identity), &sites);
    }
    Ok(())
}

fn emit_sites(emitter: &mut Emitter, caller: Arg<'_>, sites: &[CallSite<'_>]) {
    for (idx, site) in sites.iter().enumerate() {
        let call = Arg::Int(idx as i64);
        emitter.row(Rel::CallNode, &[caller, call, Arg::Str(&site.node.id)]);
        for argument in &site.arguments {
            if let Some(position) = argument.position {
                emitter.row(
                    Rel::CallArgument,
                    &[
                        caller,
                        call,
                        Arg::Int(position as i64),
                        Arg::Str(&argument.node.id),
                    ],
                );
            }
        }
    }
}
