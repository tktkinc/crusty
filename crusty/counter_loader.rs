//! Test adapter for a trusted, matching counter object. Keep the loader's
//! std separate from the guest SDK's private no_std allocator and panic shim.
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
    })
    .unwrap();
    let start = image.symbol("guest::start").unwrap();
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
