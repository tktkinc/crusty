struct Guard<'a>(&'a mut u32, u32);

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        *self.0 = self.0.wrapping_mul(10).wrapping_add(self.1);
    }
}

mod inner {
    use super::Guard;

    #[inline(never)]
    pub fn fail(count: &mut u32) {
        let _guard = Guard(count, 1);
        panic!("guest panic");
    }
}

pub fn start(count: &mut u32, callback: fn(&mut u32)) {
    let guard = Guard(count, 3);
    platform::invoke(guard.0, callback);
}

pub fn fail(count: &mut u32) {
    start(count, inner::fail);
}
