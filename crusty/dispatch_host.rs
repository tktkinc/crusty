//! Only run with the trusted cases/modules app and the matching dispatch.o.
use crusty_loader::Image;
use std::io::Read;
unsafe extern "C" {
    fn dispatch(op: u32, n: i64, ptr: *const u8, len: usize) -> i64;
}
fn main() {
    let mut object = Vec::new();
    std::io::stdin().read_to_end(&mut object).unwrap();
    assert!(Image::load(&object, |_| None).is_err());
    let guest = Image::load(&object, |name| {
        (name == "dispatch").then_some(dispatch as *const ())
    })
    .unwrap();
    let entry = guest.symbol("guest::start").expect("missing guest::start");
    // SAFETY: this test's source fixes the ABI, argument and result types,
    // and the image and dispatcher outlive the calls.
    let start: extern "C-unwind" fn(i64) -> i64 = unsafe { std::mem::transmute(entry) };
    for n in [-1, 0, 6, i64::MAX] {
        assert_eq!(start(n), n.wrapping_mul(7));
    }
    println!("{}", start(6));
}
