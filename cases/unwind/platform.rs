#![no_std]

struct Guard<'a>(&'a mut u32);
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        *self.0 = self.0.wrapping_mul(10) + 2;
    }
}

#[inline(never)]
pub fn invoke(count: &mut u32, callback: fn(&mut u32)) {
    let guard = Guard(count);
    callback(guard.0);
}
