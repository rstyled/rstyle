#![feature(try_blocks, yeet_expr)]
#![allow(unreachable_code, unused_braces)]
fn hidden(c: bool) -> u8 {
    return 'out: loop {
        if c {
            loop {
                let _: Option<()> = try { do yeet; };
                break 'out 2u8;
            }
        }
        break 1u8;
    };
}
fn redundant(c: bool) -> u8 {
    return loop { if c { break 1u8; } break 1u8; };
}
fn main() {
    for c in [true, false] {
        println!("{} {}", hidden(c), redundant(c));
    }
}
