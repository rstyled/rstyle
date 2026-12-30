// The four probe programs of the byte-state fixtures, each captured by rstyle-driver 331bc914
// as a library to metadata only. The capture appends one empty marker function to each.
// ---- byte-states-init-rust.cpg.json
#![allow(dead_code, invalid_value, unnecessary_transmutes)]
use core::mem::{MaybeUninit, transmute};
pub const fn pair() -> u16 { unsafe { transmute::<[u8; 2], u16>([1, 2]) } }
const _: () = assert!(pair() == 513);
pub const fn reversed() -> u16 { unsafe { transmute::<[u8; 2], u16>([2, 1]) } }
const _: () = assert!(reversed() == 258);
pub const fn signed() -> i16 { unsafe { transmute::<[u8; 2], i16>([0xfe, 0xff]) } }
const _: () = assert!(signed() == -2);
pub const fn word() -> u32 { unsafe { transmute::<[u8; 4], u32>([0x78, 0x56, 0x34, 0x12]) } }
const _: () = assert!(word() == 0x1234_5678);
pub const fn wide() -> usize { unsafe { transmute::<[u8; 8], usize>([1, 0, 0, 0, 0, 0, 0, 1]) } }
const _: () = assert!(wide() == 0x0100_0000_0000_0001);
pub const fn repeated() -> u32 { unsafe { transmute::<[u8; 4], u32>([1; 4]) } }
const _: () = assert!(repeated() == 0x0101_0101);
pub const fn flag() -> bool { unsafe { transmute::<[u8; 1], bool>([1]) } }
const _: () = assert!(flag());
pub const fn kept() -> u8 { unsafe { MaybeUninit::<u8>::new(7).assume_init() } }
const _: () = assert!(kept() == 7);
pub const fn zero() -> u32 { unsafe { MaybeUninit::<u32>::zeroed().assume_init() } }
const _: () = assert!(zero() == 0);
pub const fn wrapped() -> u16 { unsafe { transmute::<[MaybeUninit<u8>; 2], u16>([MaybeUninit::new(1), MaybeUninit::new(1)]) } }
const _: () = assert!(wrapped() == 257);
pub const fn local() -> u16 { let bytes = [3u8, 0]; unsafe { transmute::<[u8; 2], u16>(bytes) } }
const _: () = assert!(local() == 3);
pub const fn local_new() -> u8 { let m = MaybeUninit::new(9u8); unsafe { m.assume_init() } }
const _: () = assert!(local_new() == 9);
pub const fn number() -> usize { unsafe { transmute::<[u8; 8], usize>([1, 0, 0, 0, 0, 0, 0, 0]) } }
const _: () = assert!(number() == 1);
// ---- byte-states-uninit-rust.cpg.json
#![allow(dead_code, invalid_value, unnecessary_transmutes)]
use core::mem::{MaybeUninit, transmute};
pub fn hole() -> u8 { unsafe { MaybeUninit::<u8>::uninit().assume_init() } }
pub fn half() -> u16 { unsafe { transmute::<[MaybeUninit<u8>; 2], u16>([MaybeUninit::new(1), MaybeUninit::uninit()]) } }
pub fn bad_flag() -> bool { unsafe { transmute::<[u8; 1], bool>([2]) } }
pub fn local_hole() -> u8 { let m = MaybeUninit::<u8>::uninit(); unsafe { m.assume_init() } }
pub fn kept_hole() -> u8 { unsafe { transmute::<MaybeUninit<u8>, MaybeUninit<u8>>(MaybeUninit::uninit()).assume_init() } }
pub fn opaque(x: u8) -> u8 { unsafe { MaybeUninit::new(x).assume_init() } }
pub fn opaque_pair(x: u8) -> u16 { unsafe { transmute::<[u8; 2], u16>([x, 0]) } }
// ---- byte-states-outside-rust.cpg.json
#![allow(dead_code, invalid_value, unnecessary_transmutes)]
use core::mem::{MaybeUninit, transmute};
#[repr(C)]
pub struct Padded { a: u8, b: u16 }
pub fn padded() -> u32 { unsafe { transmute::<Padded, u32>(Padded { a: 1, b: 2 }) } }
pub union Overlay { word: u16, bytes: [u8; 2] }
pub fn overlay() -> u16 { unsafe { Overlay { bytes: [1, 2] }.word } }
pub fn tuple() -> u16 { unsafe { transmute::<(u8, u8), u16>((1, 2)) } }
pub fn changed() -> u16 { let mut bytes = [1u8, 2]; bytes[0] = 5; unsafe { transmute::<[u8; 2], u16>(bytes) } }
pub fn real() -> f32 { unsafe { transmute::<[u8; 4], f32>([0, 0, 128, 63]) } }
pub fn scalar() -> bool { unsafe { transmute::<u8, bool>(1) } }
// ---- byte-states-provenance-rust.cpg.json
#![allow(dead_code, invalid_value, unnecessary_transmutes)]
use core::mem::{MaybeUninit, transmute};
static X: u8 = 1;
pub fn address() -> usize { unsafe { transmute::<&'static u8, usize>(&X) } }
pub fn local_address() -> usize { let y = 2u8; unsafe { transmute::<&u8, usize>(&y) } }
pub const fn number() -> usize { unsafe { transmute::<[u8; 8], usize>([1, 0, 0, 0, 0, 0, 0, 0]) } }
const _: () = assert!(number() == 1);
