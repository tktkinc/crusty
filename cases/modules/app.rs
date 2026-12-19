mod label;
pub extern "C-unwind" fn start(n: i64) -> i64 {
    label::render(n)
}
