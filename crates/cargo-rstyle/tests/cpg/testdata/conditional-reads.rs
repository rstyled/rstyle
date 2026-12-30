//! Conditional reads of variadic arguments, pointer keys and overloaded dereferences.
unsafe extern "C" fn take(_prefix: i32, mut tail: ...) {
    let _ = unsafe { tail.next_arg::<u32>() };
    let _ = unsafe { tail.next_arg::<i32>() };
}
pub unsafe fn short() { unsafe { take(3i32, 0i32) } }
pub unsafe fn negative() { unsafe { take(3i32, -1i32, 7i32) } }

unsafe extern "C" fn fixed(_first: i32, mut tail: ...) {
    let _ = unsafe { tail.next_arg::<*const fn(&'static ())>() };
}
unsafe extern "C" fn every(_first: i32, mut tail: ...) {
    let _ = unsafe { tail.next_arg::<*const for<'a> fn(&'a ())>() };
}
pub unsafe fn fixed_as_fixed(p: *const fn(&'static ())) { unsafe { fixed(17i32, p) } }
pub unsafe fn fixed_as_every(p: *const fn(&'static ())) { unsafe { every(17i32, p) } }

pub struct Crate { lid: u8, load: u8 }
impl core::ops::Deref for Crate {
    type Target = u8;
    fn deref(&self) -> &u8 { &self.load }
}
pub struct Picked { lid: u8, load: u8 }
fn pick(picked: &Picked) -> &u8 { if picked.lid > 0 { &picked.lid } else { &picked.load } }
impl core::ops::Deref for Picked {
    type Target = u8;
    fn deref(&self) -> &u8 { pick(self) }
}
pub fn opened(held: Crate) -> u8 { *held }
pub fn chosen(held: Picked) -> u8 { *held }
pub fn generic<T: core::ops::Deref<Target = u8>>(held: T) -> u8 { *held }
pub fn dynamic(held: &dyn core::ops::Deref<Target = u8>) -> u8 { **held }
pub fn none(x: u8) -> u8 { x }
