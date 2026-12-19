//! Bind trusted, matching native objects. This resident bridge owns the std
//! unwind runtime for both the no_std SDK and the mapped guest.
use crusty_loader::Image;

type Resolve = unsafe extern "C" fn(*const u8, usize) -> *const ();
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bind_counter(
    bytes: *const u8,
    len: usize,
    resolve: Resolve,
    entry: *mut *const (),
) -> *mut Image {
    // SAFETY: test harness supplies a live object and a synchronous lookup
    // callback using the same immutable runtime export table for every load.
    let obj = unsafe { std::slice::from_raw_parts(bytes, len) };
    let image = Image::load(obj, |name| {
        Some(unsafe { resolve(name.as_ptr(), name.len()) })
    });
    let image = match image {
        Ok(image) => image,
        Err(error) => {
            eprintln!("guest load failed: {error}");
            return std::ptr::null_mut();
        }
    };
    let Some(start) = image.symbol("guest::start") else {
        eprintln!("missing guest::start");
        return std::ptr::null_mut();
    };
    unsafe {
        entry.write(start);
    }
    Box::into_raw(Box::new(image))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn release_counter(image: *mut Image) {
    // SAFETY: the host drops each returned Image exactly once after the
    // last call. Counter explicitly unmounts and has no escaping callbacks.
    drop(unsafe { Box::from_raw(image) });
}

// Apple ARM64 Itanium unwind ABI. Keep the exception in this one std runtime
// throughout creation, stack traversal and catch.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crusty_personality(
    version: i32,
    actions: u32,
    class: u64,
    exception: *mut u8,
    context: *mut u8,
) -> i32 {
    unsafe extern "C" {
        fn rust_eh_personality(v: i32, a: u32, c: u64, e: *mut u8, ctx: *mut u8) -> i32;
    }
    unsafe { rust_eh_personality(version, actions, class, exception, context) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn crusty_raise(p: *const u8, len: usize) -> ! {
    let bytes = unsafe { std::slice::from_raw_parts(p, len) };
    std::panic::resume_unwind(Box::new(String::from_utf8_lossy(bytes).into_owned()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn run_guest(start: extern "C-unwind" fn() -> i32) -> i32 {
    match std::panic::catch_unwind(|| start()) {
        Ok(code) => code,
        Err(payload) => {
            let message = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or("unknown panic");
            eprintln!("guest panic: {message}");
            101
        }
    }
}
