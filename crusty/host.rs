// Trusted no_std test host. Keep the guest and all dependencies on the same sysroot.
#![no_std]
#![no_main]
extern crate alloc;
use alloc::{
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use core::alloc::{GlobalAlloc, Layout};
#[link(name = "System")]
unsafe extern "C" {
    fn posix_memalign(out: *mut *mut u8, alignment: usize, size: usize) -> i32;
    fn free(p: *mut u8);
    fn write(fd: i32, p: *const u8, len: usize) -> isize;
    fn abort() -> !;
    fn clock_gettime_nsec_np(clock: u32) -> u64;
    fn sin(x: f64) -> f64;
    fn cos(x: f64) -> f64;
    fn log(x: f64) -> f64;
    fn exp(x: f64) -> f64;
    fn sqrt(x: f64) -> f64;
    fn atan2(y: f64, x: f64) -> f64;
    fn pow(x: f64, y: f64) -> f64;
}
struct Host;
unsafe impl GlobalAlloc for Host {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let mut p = core::ptr::null_mut();
        if unsafe { posix_memalign(&mut p, l.align().max(8), l.size()) } != 0 {
            return core::ptr::null_mut();
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, _: Layout) {
        unsafe { free(p) }
    }
}
#[global_allocator]
static GLOBAL: Host = Host;
fn output(fd: i32, mut s: &[u8]) {
    while !s.is_empty() {
        let n = unsafe { write(fd, s.as_ptr(), s.len()) };
        if n <= 0 {
            unsafe { abort() }
        }
        s = &s[n as usize..]
    }
}
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { abort() }
}
macro_rules! println { ($($a:tt)*)=>{output(2,format!("{}\n",format_args!($($a)*)).as_bytes())} }
struct Instant(u64);
impl Instant {
    fn now() -> Self {
        Self(unsafe { clock_gettime_nsec_np(16) })
    }
    fn elapsed(&self) -> core::time::Duration {
        core::time::Duration::from_nanos(Self::now().0 - self.0)
    }
}
// Stock alloc references the unwinder even in this panic-abort harness.
#[unsafe(no_mangle)]
pub extern "C" fn rust_eh_personality() -> ! {
    unsafe { abort() }
}
