#[path = "../fixtures/counter.rs"]
mod counter;

#[test]
fn handles_two_events_in_one_commit() {
    assert_eq!(counter::demo(), 3);
}
