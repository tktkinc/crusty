mod label;
pub extern "C" fn start(n: i64) -> i64 {
    label::render(n)
}
