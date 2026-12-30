#![allow(unreachable_code, unused_labels, dead_code, overflowing_literals, clippy::all)]
use std::hint::black_box;

// Empty product: typed block without tail, valueless break, normal pre-test exit.
pub fn u_block() -> () { return {1u8;}; }
pub fn u_empty() -> () { return {}; }
pub fn u_let() -> () { return {let _x = 1u8;}; }
pub fn u_tuple_tail() -> () { return {()}; }
pub fn u_break() -> () { return loop {break;}; }
pub fn u_breaks(c: bool) -> () { return loop { if c {break;} break; }; }
pub fn u_while() -> () { return while false {}; }
pub fn u_while_and(a: bool, b: bool) -> () { return while a && b {}; }
pub fn u_while_continue(a: bool, b: bool) -> () { return while a { if b {continue;} }; }
pub fn u_while_let(o: Option<u8>) -> () { return while let Some(_) = o {}; }
pub fn u_labeled(c: bool) -> () { return 'a: { if c { break 'a; }; }; }
pub fn u_break_block() -> () { return loop { break {1u8;}; }; }

// Value-carrying contrasts.
pub fn v_block() -> u8 { return {1u8}; }
pub fn v_nested() -> u8 { return {{1u8}}; }
pub fn v_break() -> u8 { return loop {break 1u8;}; }
pub fn v_breaks(c: bool) -> u8 { return loop { if c {break 1u8;} break 1u8; }; }
pub fn v_break_block() -> u8 { return loop {break {1u8};}; }
pub fn v_labeled(c: bool) -> u8 { return 'a: { if c { break 'a 1u8; } 1u8 }; }
pub fn v_outer(c: bool) -> u8 { return 'o: loop { loop { if c { break 'o 1u8; } break 'o 1u8; } }; }
pub fn v_inner(c: bool) -> u8 { let _: () = 'o: loop { return loop { if c { break 'o; } break 1u8; }; }; 0 }

// Boundary controls.
fn g() -> u8 { black_box(1) }
fn h() { black_box(()); }
fn never() -> ! { loop {} }
pub fn n_opaque_tail() -> u8 { return {g()}; }
pub fn n_opaque_unit_tail() -> () { return {h()}; }
pub fn n_opaque_break() -> u8 { return loop {break g();}; }
pub fn n_mixed(c: bool) -> u8 { return 'a: { if c { break 'a 1u8; } 2u8 }; }
pub fn n_mixed_opaque(c: bool) -> u8 { return 'a: { if c { break 'a g(); } 1u8 }; }
pub fn n_if_tail(c: bool) -> () { return 'a: { if c { break 'a; } }; }
pub fn n_for() -> () { return for _ in 0..black_box(0u8) {}; }
pub fn n_panic() -> u8 { return {panic!();}; }
pub fn n_never() -> u8 { return {never();}; }
pub fn n_loop() -> u8 { return loop {}; }
pub fn d_drop_break() -> () { return loop { let _s = String::new(); break; }; }
pub fn d_drop_block() -> () { return { let _s = String::new(); }; }

// Literal magnitudes: the driver gives the source magnitude; the value is modulo the width.
pub fn m_block() -> u8 { return {256u8}; }
pub fn m_direct() -> u8 { return 256u8; }
pub fn m_break() -> u8 { return loop { break 256u8; }; }
pub fn m_tuple() -> (u8, u8) { return {(256u8, 1u8)}; }
pub fn m_tuple_direct() -> (u8, u8) { return (256u8, 1u8); }
pub fn m_i8() -> i8 { return {128i8}; }
pub fn m_neg() -> i8 { return {-128i8}; }
pub fn m_fits() -> u8 { return {255u8}; }
pub fn m_fits_i8() -> i8 { return {127i8}; }
pub fn m_tuple_fits() -> (u8, u8) { return {(255u8, 1u8)}; }
pub fn m_usize() -> usize { return {1usize}; }
pub fn m_u128() -> u128 { return {340282366920938463463374607431768211455u128}; }
pub fn m_f32() -> f32 { return {1e40f32}; }
pub fn m_f32_direct() -> f32 { return 1e40f32; }

// Coroutine bodies are walked in place; a divergence inside one does not end the path.
pub fn c_async(c: bool) -> u8 { return loop { if c { let _f = async { loop {} }; break 2u8; } break 1u8; }; }
pub fn c_async_panic(c: bool) -> u8 { return 'a: { if c { let _f = async { panic!() }; break 'a 2u8; } 1u8 }; }
pub fn c_async_closure(c: bool) -> u8 { return loop { if c { let _f = async || { loop {} }; break 2u8; } break 1u8; }; }
pub fn c_async_unit() -> () { return { let _f = async {}; }; }
pub fn c_closure(c: bool) -> u8 { return loop { if c { let _f = || -> u8 { loop {} }; break 1u8; } break 1u8; }; }

// Labels: the driver names a label only; macro hygiene can separate two of one name.
macro_rules! wrap { ($e:expr) => { 'a: loop { $e; break 'a 2u8; } }; }
macro_rules! one { () => { 'm: loop { break 'm 1u8; } }; }
pub fn h_shadow(c: bool) -> u8 { return 'a: { let _x: u8 = wrap!(if c { break 'a 3u8; }); 1u8 }; }
pub fn h_macro() -> u8 { return { one!() }; }
pub fn h_plain_shadow(c: bool) -> u8 { return 'a: { let _x: u8 = 'a: loop { if c { break 'a 3u8; } break 'a 2u8; }; 1u8 }; }

// Direct labeled-block breaks, `break ()`, and a reachable break beside a false guard.
pub fn l_direct() -> u8 { return 'a: { break 'a 1u8; }; }
pub fn l_direct_unit() -> () { return 'a: { break 'a; }; }
pub fn l_direct_paren() -> () { return 'a: { break 'a (); }; }
pub fn b_unit_paren() -> () { return loop { break (); }; }
pub fn b_unit_mixed(c: bool) -> () { return loop { if c { break; } break (); }; }
pub fn w_break(a: bool, b: bool) -> () { return while a { if b { break; } }; }

fn main() {
    let t = black_box(true);
    let f = black_box(false);
    println!("u_block={:?}", u_block());
    println!("u_empty={:?}", u_empty());
    println!("u_let={:?}", u_let());
    println!("u_tuple_tail={:?}", u_tuple_tail());
    println!("u_break={:?}", u_break());
    println!("u_breaks={:?} {:?}", u_breaks(t), u_breaks(f));
    println!("u_while={:?}", u_while());
    println!("u_while_and={:?} {:?}", u_while_and(f, t), u_while_and(t, f));
    println!("u_while_continue={:?}", u_while_continue(f, t));
    println!("u_while_let={:?}", u_while_let(black_box(None)));
    println!("u_labeled={:?} {:?}", u_labeled(t), u_labeled(f));
    println!("u_break_block={:?}", u_break_block());
    println!("v_block={:?}", v_block());
    println!("v_nested={:?}", v_nested());
    println!("v_break={:?}", v_break());
    println!("v_breaks={:?} {:?}", v_breaks(t), v_breaks(f));
    println!("v_break_block={:?}", v_break_block());
    println!("v_labeled={:?} {:?}", v_labeled(t), v_labeled(f));
    println!("v_outer={:?} {:?}", v_outer(t), v_outer(f));
    println!("v_inner={:?} {:?}", v_inner(t), v_inner(f));
    println!("n_opaque_tail={:?}", n_opaque_tail());
    println!("n_opaque_unit_tail={:?}", n_opaque_unit_tail());
    println!("n_opaque_break={:?}", n_opaque_break());
    println!("n_mixed={:?} {:?}", n_mixed(t), n_mixed(f));
    println!("n_mixed_opaque={:?} {:?}", n_mixed_opaque(t), n_mixed_opaque(f));
    println!("n_if_tail={:?} {:?}", n_if_tail(t), n_if_tail(f));
    println!("n_for={:?}", n_for());
    println!("d_drop_break={:?}", d_drop_break());
    println!("d_drop_block={:?}", d_drop_block());
    println!("m_block={:?} m_direct={:?} m_break={:?}", m_block(), m_direct(), m_break());
    println!("m_tuple={:?} m_tuple_direct={:?}", m_tuple(), m_tuple_direct());
    println!("m_i8={:?} m_neg={:?} m_fits={:?} m_fits_i8={:?}", m_i8(), m_neg(), m_fits(), m_fits_i8());
    println!("m_tuple_fits={:?} m_usize={:?} m_u128={:?}", m_tuple_fits(), m_usize(), m_u128());
    println!("m_f32={:?} m_f32_direct={:?}", m_f32(), m_f32_direct());
    println!("c_async={:?} {:?}", c_async(t), c_async(f));
    println!("c_async_panic={:?} {:?}", c_async_panic(t), c_async_panic(f));
    println!("c_async_closure={:?} {:?}", c_async_closure(t), c_async_closure(f));
    println!("c_async_unit={:?} c_closure={:?} {:?}", c_async_unit(), c_closure(t), c_closure(f));
    println!("h_shadow={:?} {:?} h_macro={:?}", h_shadow(t), h_shadow(f), h_macro());
    println!("h_plain_shadow={:?} {:?}", h_plain_shadow(t), h_plain_shadow(f));
    println!("l_direct={:?} l_direct_unit={:?} l_direct_paren={:?}", l_direct(), l_direct_unit(), l_direct_paren());
    println!("b_unit_paren={:?} b_unit_mixed={:?} {:?}", b_unit_paren(), b_unit_mixed(t), b_unit_mixed(f));
    println!("w_break={:?} {:?}", w_break(t, t), w_break(f, t));
}
