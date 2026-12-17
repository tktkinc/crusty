use executor::{Executor, stream::channel};
use std::{
    cell::Cell,
    future::{pending, poll_fn},
    rc::Rc,
    sync::Arc,
    task::{Poll, Waker},
};

fn new_loop() -> Executor {
    Executor::new(Waker::noop().clone())
}

#[test]
fn budget_keeps_busy_stream_from_starving_other_tasks() {
    let mut ex = new_loop();
    let (mut tx, mut rx) = channel(2048);
    let sent = Rc::new(Cell::new(0));
    let counter = sent.clone();
    ex.spawn_local(async move {
        for i in 0..1000 {
            tx.send(i).await.unwrap();
            counter.set(i + 1);
        }
    });
    let recv = Rc::new(Cell::new(0));
    let count = recv.clone();
    ex.spawn_local(async move {
        while let Some(n) = rx.next().await {
            assert_eq!(n, count.get());
            count.set(n + 1);
        }
    });
    let event = Rc::new(Cell::new(false));
    let flag = event.clone();
    ex.spawn_local(async move {
        flag.set(true);
    });
    assert_eq!(ex.run_turn(2), 2);
    assert_eq!((sent.get(), recv.get()), (64, 64));
    assert!(!event.get());
    ex.run_turn(1);
    assert!(event.get());
    for _ in 0..100 {
        if !ex.has_ready() {
            break;
        }
        ex.run_turn(3);
    }
    assert_eq!((recv.get(), ex.live_tasks()), (1000, 0));
}

#[test]
fn cancellation_releases_backpressure() {
    let mut ex = new_loop();
    let (mut tx, rx) = channel(1);
    let sender = ex.spawn_local(async move {
        tx.send(1).await.unwrap();
        assert_eq!(tx.send(2).await, Err(2));
    });
    let receiver = ex.spawn_local(async move {
        pending::<()>().await;
        drop(rx);
    });
    ex.run_turn(2);
    assert!(!ex.has_ready());
    receiver.cancel();
    ex.run_turn(1);
    assert!(receiver.is_finished());
    assert!(!sender.is_finished());
    ex.run_turn(1);
    assert!(sender.is_finished());
}
#[test]
fn many_slots_coalesce_wakes_and_reuse_storage() {
    let mut ex = new_loop();
    for _ in 0..3 {
        for _ in 0..145 {
            let mut first = true;
            ex.spawn_local(poll_fn(move |cx| {
                if std::mem::take(&mut first) {
                    for _ in 0..8 {
                        cx.waker().wake_by_ref();
                    }
                    Poll::Pending
                } else {
                    Poll::Ready(())
                }
            }));
        }
        assert_eq!(ex.run_turn(500), 145);
        assert_eq!(ex.run_turn(500), 145);
        assert!(!ex.has_ready());
        assert_eq!(ex.live_tasks(), 0);
    }
}
struct Bell(std::thread::Thread);
impl std::task::Wake for Bell {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}
fn threaded() -> Executor {
    Executor::new(Waker::from(Arc::new(Bell(std::thread::current()))))
}
#[test]
fn wake_from_another_thread_keeps_future_local() {
    let mut ex = threaded();
    let owner = Rc::new(std::thread::current().id());
    let (send, recv) = std::sync::mpsc::channel();
    let mut first = true;
    let task = ex.spawn_local(poll_fn(move |cx| {
        assert_eq!(*owner, std::thread::current().id());
        if std::mem::take(&mut first) {
            send.send(cx.waker().clone()).unwrap();
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }));
    ex.run_turn(1);
    std::thread::spawn(move || recv.recv().unwrap().wake())
        .join()
        .unwrap();
    assert!(ex.has_ready());
    ex.run_turn(1);
    assert!(task.is_finished());
}

#[cfg(feature = "host-sync")]
#[test]
fn independent_threads_drive_their_own_local_tasks() {
    fn drive(mut ex: Executor) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while ex.live_tasks() > 0 {
            assert!(std::time::Instant::now() < deadline);
            if !ex.has_ready() {
                std::thread::park_timeout(std::time::Duration::from_secs(1));
            }
            ex.run_turn(8);
        }
    }
    let (mut tx, mut rx) = channel(5);
    let producer = std::thread::spawn(move || {
        let mut ex = threaded();
        let local = Rc::new(std::thread::current().id());
        ex.spawn_local(async move {
            for i in 0..10000 {
                tx.send(i).await.unwrap();
                assert_eq!(std::thread::current().id(), *local);
            }
        });
        drive(ex);
    });
    let mut ex = threaded();
    let count = Rc::new(Cell::new(0));
    let result = count.clone();
    ex.spawn_local(async move {
        while let Some(i) = rx.next().await {
            assert_eq!(i, result.get());
            result.set(i + 1);
        }
    });
    drive(ex);
    producer.join().unwrap();
    assert_eq!(count.get(), 10000);
}
