//! Which functions have a body that the program or the compiler may replace by design.

use rustc_attr_ir::find_attr;
use rustc_middle::ty::TyCtxt;
use rustc_span::def_id::DefId;

/// The entry of a modifier list for a function whose body may not be the one that a call runs:
///
/// - It has a linkage of its own. `#[linkage = "weak"]` exists so that another object can define
///   the function again, and then a call at run time runs that definition.
/// - It implements an externally implementable item. A default body gives way to another crate's.
/// - It has `#[rustc_std_internal_symbol]`. Its symbol has a fixed name so that another crate can
///   provide it.
/// - It is a compiler intrinsic. Its body is a fallback, and the compiler may compute the result
///   of a call without it.
/// - Its symbol name starts with `llvm.`. A call may then be the code generator's intrinsic of
///   that name and never reach the body. The compiler decides that for a free function, and the
///   code generator, which goes by the name alone, for every other one.
///
/// Readers look at different records, so the function's definition, its callable record and the
/// signature of its body must all have the modifier.
///
/// `#[no_mangle]` and any other `#[export_name]` do not count. They choose a name, and a second
/// definition with that name is a collision, for which the Reference promises nothing.
/// `#[link_section]` does not count either, because it moves the same body. A panic handler and a
/// global allocator do not count, because a program has one of each. The attributes of a function
/// in another crate are not all in its metadata, so only the unit that has the body states the
/// modifier.
pub fn entry(tcx: TyCtxt<'_>, def_id: DefId) -> (bool, &'static str) {
    let replaceable = def_id.is_local()
        && !tcx.is_foreign_item(def_id)
        && (tcx.intrinsic(def_id).is_some()
            || tcx
                .codegen_fn_attrs(def_id)
                .symbol_name
                .is_some_and(|name| name.as_str().starts_with("llvm."))
            || find_attr!(tcx, def_id, Linkage(..) | EiiImpl(..))
            || find_attr!(tcx, def_id, RustcStdInternalSymbol) && !generated(tcx, def_id));
    (replaceable, "rust:replaceable")
}

/// Whether a macro of the compiler wrote the function. `#[global_allocator]` writes four functions
/// with `#[rustc_std_internal_symbol]`, which hand the runtime's calls to the allocator.
fn generated(tcx: TyCtxt<'_>, def_id: DefId) -> bool {
    let expansion = tcx.def_span(def_id).ctxt().outer_expn_data();
    expansion
        .macro_def_id
        .is_some_and(|by| find_attr!(tcx, by, RustcBuiltinMacro { .. }))
}
