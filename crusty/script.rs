//! Script prelude and native output for the bundled command-line host.
#![no_std]
extern crate alloc;
pub use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

#[macro_export]
macro_rules! entry {
    ($($body:tt)*) => {
        #[allow(unreachable_code)]
        pub extern "C-unwind" fn start() -> i32 {
            #[allow(unused_imports)]
            use $crate::{Box, String, ToString, Vec, format, print, println, vec};
            $crate::script_result({ $($body)* });
            0
        }
    };
}

/// Output for the command-line script host. The browser's JSON stream is separate.
#[doc(hidden)]
pub fn script_print(args: core::fmt::Arguments<'_>, newline: bool) {
    unsafe extern "C" {
        fn script_emit(data: *const u8, len: usize);
    }
    let mut text = alloc::fmt::format(args);
    if newline {
        text.push('\n');
    }
    // SAFETY: the host consumes the bytes before returning.
    unsafe { script_emit(text.as_ptr(), text.len()) }
}

#[doc(hidden)]
pub fn script_result<T: core::fmt::Debug>(value: T) {
    if core::any::type_name::<T>() != "()" {
        script_print(format_args!("{value:?}"), true);
    }
}

#[macro_export]
macro_rules! println {
    () => { $crate::script_print(format_args!(""), true) };
    ($($arg:tt)*) => { $crate::script_print(format_args!($($arg)*), true) };
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => { $crate::script_print(format_args!($($arg)*), false) };
}
