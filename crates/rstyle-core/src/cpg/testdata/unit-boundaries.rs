#![feature(try_blocks)]
#![allow(unreachable_code, unused_braces)]
fn rounded() -> f32 { return {16777217f32}; }
fn tiny() -> f32 { return {1e-50f32}; }
fn pair() -> (u8, f32) { return {(2u8, 16777217f32)}; }
fn two_spellings(c: bool) -> f32 { return loop { if c { break 1.0f32; } break 1.00f32; }; }
fn caught(c: bool) -> u8 {
    return loop {
        if c {
            let _: Option<()> = try { None::<()>?; loop {} };
            break 2u8;
        }
        break 1u8;
    };
}
fn omitted(c: bool) -> u8 {
    return loop {
        // A compiler comment emits no instructions and only evaluates its operand.
        unsafe { core::arch::asm!("/* {0} */", in(reg) { if c { break 2u8; } 0usize }, options(nomem, nostack, preserves_flags)); }
        break 1u8;
    };
}
fn keep(c: bool) -> u8 { return loop { if c { break 1u8; } break 1u8; }; }
fn simple() -> () { return loop {break;}; }
fn main() {
    println!("{} {} {:?} {:?}", rounded(), tiny(), pair(), simple());
    for c in [true, false] {
        println!("{} {} {} {}", two_spellings(c), caught(c), omitted(c), keep(c));
    }
}
