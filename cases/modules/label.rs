mod types;
pub fn render(n: i64) -> i64 {
    dispatch::call(types::SCALE, n, "label")
}
