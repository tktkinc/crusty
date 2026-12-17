// Guest-side integration fixture. The test host advances turns explicitly.
extern crate alloc;
extern crate executor;
extern crate ui;

use alloc::{rc::Rc, vec::Vec};
use core::{cell::RefCell, task::Waker};
use executor::{Executor, stream::channel};
use ui::prelude::*;

#[derive(PartialEq)]
struct Meter {
    label: &'static str,
    value: u32,
    active: bool,
}
host_props!(Meter {
    label,
    value,
    active
});

type Controls = Rc<RefCell<Option<(State<u32>, State<bool>)>>>;
component! {
    fn Monitor(cx, props: { output: Controls }) {
        let value = cx.use_state(|| 0);
        let active = cx.use_state(|| false);
        *props.output.borrow_mut() = Some((value.clone(), active.clone()));
        Element::host(Meter {
            label: "progress", value: value.get(), active: active.get(),
        }, Children::new())
    }
}

pub fn demo() -> i32 {
    let controls = Controls::default();
    let mut root = Root::new(Vec::new());
    root.request_render(jsx!(<Monitor output={controls.clone()}/>));
    let mut batch = Vec::new();
    root.pull_batch(&mut batch);
    let [Change::Create { id, .. }, Change::Place { child, .. }] = batch.as_slice() else {
        panic!("expected mount")
    };
    assert_eq!(id, child);
    let mounted = *id;
    let (value, active) = controls.take().unwrap();
    let mut guest = Executor::new(Waker::noop().clone());
    let (mut send, mut receive) = channel(8);
    guest.spawn_local(async move {
        for i in 1..=1000 {
            send.send(i).await.unwrap();
        }
    });
    let progress = value.clone();
    guest.spawn_local(async move {
        while let Some(i) = receive.next().await {
            assert_eq!(i, progress.get() + 1);
            progress.set(i);
        }
    });
    let input = active.clone();
    guest.spawn_local(async move { input.set(true) });
    guest.run_turn(3);
    assert!(active.get() && value.get() > 0 && value.get() < 1000);
    // Deliver more work while the renderer is busy. No intermediate batches.
    active.set(false);
    for _ in 0..500 {
        if !guest.has_ready() {
            break;
        }
        guest.run_turn(3);
    }
    assert_eq!(guest.live_tasks(), 0);
    assert!(root.renderer().is_empty());
    root.pull_batch(&mut batch);
    let [Change::Update { id, changed, host }] = batch.as_slice() else {
        panic!("expected one update")
    };
    assert_eq!(*id, mounted);
    assert!(changed.names().eq(["value"]));
    let last = host.props::<Meter>().unwrap().value;
    root.pull_batch(&mut batch);
    assert!(batch.is_empty());
    last as i32
}
