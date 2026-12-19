use crusty_loader::Image;
use std::panic::{AssertUnwindSafe, catch_unwind};

include!(env!("PROBE_IMPORTS"));

fn main() {
    // These panics are intentional. An unexpected failure still exits nonzero.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|info| {
        if !matches!(
            info.payload().downcast_ref::<&str>(),
            Some(&"guest panic" | &"callback")
        ) {
            eprintln!("{info}");
        }
    }));
    for file in std::env::args().skip(1) {
        let raw = std::fs::read(&file).unwrap();
        for _ in 0..4 {
            let image = Image::load(&raw, resolve).unwrap();
            // SAFETY: Only the matching trusted Rust ABI fixture is loaded.
            // Both calls and the panic payload die before the mapping is dropped.
            let start: fn(&mut u32, fn(&mut u32)) =
                unsafe { std::mem::transmute(image.symbol("guest::start").unwrap()) };
            let fail: fn(&mut u32) =
                unsafe { std::mem::transmute(image.symbol("guest::fail").unwrap()) };
            let mut count = 0;
            let err = catch_unwind(AssertUnwindSafe(|| fail(&mut count))).unwrap_err();
            assert_eq!(err.downcast_ref::<&str>(), Some(&"guest panic"));
            assert_eq!(count, 123);

            count = 0;
            let err = catch_unwind(AssertUnwindSafe(|| {
                start(&mut count, |_| panic!("callback"))
            }))
            .unwrap_err();
            assert_eq!(err.downcast_ref::<&str>(), Some(&"callback"));
            assert_eq!(count, 23);

            count = 0;
            start(&mut count, |n| *n = 4);
            assert_eq!(count, 423);
        }
        println!("passed {file}");
    }
    std::panic::set_hook(hook);
}
