use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use ui::prelude::*;

struct Probe<F>(F);
impl<F: Fn(&mut Hooks) + 'static> Component for Probe<F> {
    fn render(&self, cx: &mut Hooks) -> Element {
        self.0(cx);
        Element::empty()
    }
}
fn probe(f: impl Fn(&mut Hooks) + 'static) -> Element {
    Probe(f).into_element()
}

#[test]
fn state_updates_batch_and_old_handles_cannot_touch_new_mounts() {
    let values = Rc::new(RefCell::new(vec![]));
    let history = values.clone();
    let tree = probe(move |cx| {
        let state = cx.use_state(|| 7);
        history.borrow_mut().push((state.get(), state));
    });
    let mut root = Root::new(());
    root.render(tree.clone());
    let original = values.borrow()[0].1.clone();
    original.set(3);
    original.update(|value| value + 2);
    original.update(|value| value * 2);
    assert_eq!(original.get(), 10);
    assert!(root.flush());
    assert!(!root.flush());
    assert_eq!(values.borrow()[1].0, 10);
    root.unmount();
    root.render(tree);
    original.set(42);
    original.update(|_| panic!("unmounted updater invoked"));
    assert_eq!(original.get(), 10);
    assert!(!root.is_dirty());
    assert_eq!(values.borrow()[2].0, 7);
}

#[test]
fn reducer_keeps_dispatch_identity_and_refreshes_closure() {
    let log = Rc::new(RefCell::new(vec![]));
    let history = log.clone();
    let factor = Rc::new(Cell::new(2));
    let scale = factor.clone();
    let tree = probe(move |cx| {
        let m = scale.get();
        history
            .borrow_mut()
            .push(cx.use_reducer(0, move |n, action: i32| n + action * m));
    });
    let mut root = Root::new(());
    root.render(tree.clone());
    let send = log.borrow()[0].1.clone();
    send.call(3);
    factor.set(4);
    root.render(tree);
    assert_eq!(log.borrow()[1].0, 6);
    assert_eq!(log.borrow()[1].1, send);
    send.call(2);
    assert!(root.flush());
    assert_eq!(log.borrow()[2].0, 14);
    root.unmount();
    send.call(1);
    assert!(!root.is_dirty());
}

#[test]
fn memo_callback_and_ref_retain_their_distinct_semantics() {
    let log = Rc::new(RefCell::new(vec![]));
    let history = log.clone();
    let dep = Rc::new(Cell::new(3));
    let d = dep.clone();
    let tree = probe(move |cx| {
        let current = d.get();
        let calls = cx.use_ref(0);
        let n = cx.use_memo(current, || {
            *calls.borrow_mut() += 1;
            current * current
        });
        let seen = cx.use_ref(0);
        let target = seen.clone();
        let callback = cx.use_callback(current, move |v| {
            *target.borrow_mut() = v * current;
        });
        history
            .borrow_mut()
            .push((n, *calls.borrow(), callback, seen));
    });
    let mut root = Root::new(());
    root.render(tree.clone());
    root.render(tree.clone());
    dep.set(4);
    root.render(tree);
    let history = log.borrow();
    assert_eq!((history[0].0, history[1].0, history[2].0), (9, 9, 16));
    assert_eq!((history[0].1, history[1].1, history[2].1), (1, 1, 2));
    assert_eq!(history[0].2, history[1].2);
    assert_ne!(history[1].2, history[2].2);
    history[2].2.call(5);
    assert_eq!(*history[0].3.borrow(), 20);
    assert!(!root.is_dirty());
}

#[test]
fn cleanup_precedes_replacement_and_runs_once_on_unmount() {
    let values = Rc::new(RefCell::new(Vec::new()));
    let dep = Rc::new(Cell::new(1));
    let d = dep.clone();
    let history = values.clone();
    let tree = probe(move |cx| {
        let current = d.get();
        let log = history.clone();
        cx.use_effect(current, move || {
            log.borrow_mut().push(current);
            move || log.borrow_mut().push(-current)
        });
        let log = history.clone();
        cx.use_effect((), move || log.borrow_mut().push(100));
        history.borrow_mut().push(0);
    });
    let mut root = Root::new(());
    root.render(tree.clone());
    root.render(tree.clone());
    dep.set(2);
    root.render(tree);
    root.unmount();
    drop(root);
    assert_eq!(*values.borrow(), [0, 1, 100, 0, 0, -1, 2, -2]);
}

#[test]
fn contexts_follow_nested_providers_and_restore_previous_values() {
    let a = Context::new(1);
    let b = Context::new(2);
    let log = Rc::new(RefCell::new(vec![]));
    let pairs = log.clone();
    let read_a = a.clone();
    let read_b = b.clone();
    let read = probe(move |cx| {
        pairs
            .borrow_mut()
            .push((cx.use_context(&read_a), cx.use_context(&read_b)));
    });
    let mut root = Root::new(());
    root.render(Element::fragment(vec![
        a.provide(
            3,
            Element::fragment(vec![
                read.clone(),
                a.provide(4, b.provide(5, read.clone())),
                read.clone(),
            ]),
        ),
        read,
    ]));
    assert_eq!(*log.borrow(), [(3, 2), (4, 5), (3, 2), (1, 2)]);
}

#[test]
#[should_panic(expected = "hook type changed")]
fn inconsistent_hook_kind_panics() {
    let flag = Rc::new(Cell::new(false));
    let tree = probe(move |cx| {
        if flag.replace(true) {
            cx.use_ref(2);
        } else {
            cx.use_state(|| 2);
        }
    });
    let mut root = Root::new(());
    root.render(tree.clone());
    root.render(tree);
}

#[test]
fn cloning_handles_does_not_require_clone_on_the_contents() {
    struct Item(i32);
    let mut root = Root::new(());
    root.render(probe(move |cx| {
        let state = cx.use_state(|| Item(2));
        let copy = state.clone();
        assert_eq!(copy.with(|item| item.0), 2);
        let handler = Callback::new(move |v: Item| copy.set(v));
        handler.clone().call(Item(3));
        assert_eq!(state.with(|item| item.0), 3);
    }));
}
