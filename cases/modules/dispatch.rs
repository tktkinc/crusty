#![no_std]

// A trusted provider builds this once. Only this small wrapper is inlined.
// The upgrade test swaps the first two arguments without changing the app API.
#[inline(always)]
pub fn call(op: u32, n: i64, key: &str) -> i64 {
    // SAFETY: key supplies exactly len bytes for this synchronous call.
    unsafe {
        #[cfg(not(platform_v2))]
        {
            dispatch(op, n, key.as_ptr(), key.len())
        }
        #[cfg(platform_v2)]
        {
            dispatch(n, op, key.as_ptr(), key.len())
        }
    }
}

#[cfg(not(platform_v2))]
#[unsafe(no_mangle)]
#[inline(never)]
unsafe extern "C" fn dispatch(op: u32, n: i64, ptr: *const u8, len: usize) -> i64 {
    unsafe { compute(op, n, ptr, len) }
}

#[cfg(platform_v2)]
#[unsafe(no_mangle)]
#[inline(never)]
unsafe extern "C" fn dispatch(n: i64, op: u32, ptr: *const u8, len: usize) -> i64 {
    unsafe { compute(op, n, ptr, len) }
}

unsafe fn compute(op: u32, n: i64, ptr: *const u8, len: usize) -> i64 {
    let key = unsafe { core::slice::from_raw_parts(ptr, len) };
    if key == b"label" {
        n.wrapping_mul(op as i64)
    } else {
        -1
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn platform_revision() -> u8 {
    if cfg!(platform_v2) { 2 } else { 1 }
}
