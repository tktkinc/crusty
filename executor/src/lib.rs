//! Local futures driven by the guest's event loop. No scheduler threads or timers.
#![no_std]
#![forbid(unsafe_code)]
extern crate alloc;
#[cfg(feature = "host-sync")]
extern crate std;

use alloc::{boxed::Box, collections::VecDeque, sync::Arc, task::Wake, vec::Vec};
use core::{
    future::Future,
    pin::Pin,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    task::{Context, Waker},
};

pub mod stream;
const WIDTH: usize = usize::BITS as usize;

struct Signal {
    word: Arc<AtomicUsize>,
    bit: usize,
    guest: Waker,
    cancelled: AtomicBool,
    finished: AtomicBool,
}
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        if self.finished.load(Ordering::Acquire) {
            return;
        }
        // Publish first. The host must latch the notification until consumed.
        if self.word.fetch_or(self.bit, Ordering::Release) == 0 {
            self.guest.wake_by_ref();
        }
    }
}
/// Dropping the handle detaches the task. Cancellation drops the future on its owner.
#[derive(Clone)]
pub struct Task(Arc<Signal>);
impl Task {
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::Release);
        self.0.wake_by_ref();
    }
    pub fn is_finished(&self) -> bool {
        self.0.finished.load(Ordering::Acquire)
    }
}

struct Entry {
    task: Task,
    future: Pin<Box<dyn Future<Output = ()>>>,
}
impl Drop for Entry {
    fn drop(&mut self) {
        self.task.0.finished.store(true, Ordering::Release);
    }
}

/// One executor per event loop. Futures need not be Send. Only wakeups and
/// cancellation signals can cross threads. The host owns sleeping and IPC.
pub struct Executor {
    guest: Waker,
    slots: Vec<Option<Entry>>,
    free: Vec<usize>,
    words: Vec<Arc<AtomicUsize>>,
    ready: VecDeque<usize>,
    live: usize,
}
impl Executor {
    /// The waker must notify the guest without polling it inline.
    pub fn new(guest: Waker) -> Self {
        Self {
            guest,
            slots: Vec::new(),
            free: Vec::new(),
            words: Vec::new(),
            ready: VecDeque::new(),
            live: 0,
        }
    }
    pub fn spawn_local(&mut self, future: impl Future<Output = ()> + 'static) -> Task {
        let index = self.free.pop().unwrap_or_else(|| {
            self.slots.push(None);
            self.slots.len() - 1
        });
        if index / WIDTH == self.words.len() {
            self.words.push(Arc::new(AtomicUsize::new(0)));
        }
        let task = Task(Arc::new(Signal {
            word: self.words[index / WIDTH].clone(),
            bit: 1 << (index % WIDTH),
            guest: self.guest.clone(),
            cancelled: AtomicBool::new(false),
            finished: AtomicBool::new(false),
        }));
        self.slots[index] = Some(Entry {
            task: task.clone(),
            future: Box::pin(future),
        });
        self.live += 1;
        task.0.wake_by_ref();
        task
    }
    pub fn live_tasks(&self) -> usize {
        self.live
    }
    pub fn has_ready(&self) -> bool {
        !self.ready.is_empty() || self.words.iter().any(|w| w.load(Ordering::Acquire) != 0)
    }
    /// Process up to budget ready slots. Work woken during a pass waits
    /// for another pass. Check has_ready before waiting for a notification.
    pub fn run_turn(&mut self, budget: usize) -> usize {
        if self.ready.is_empty() {
            for (i, w) in self.words.iter().enumerate() {
                let mut bits = w.swap(0, Ordering::Acquire);
                while bits != 0 {
                    self.ready
                        .push_back(i * WIDTH + bits.trailing_zeros() as usize);
                    bits &= bits - 1;
                }
            }
        }
        let count = budget.min(self.ready.len());
        for _ in 0..count {
            let index = self.ready.pop_front().unwrap();
            // A late notification may flag a completed or reused slot.
            // Spurious polls are valid. No notification owns a future.
            let Some(entry) = self.slots[index].as_mut() else {
                continue;
            };
            let signal = &entry.task.0;
            if signal.cancelled.load(Ordering::Acquire) || {
                let waker = Waker::from(signal.clone());
                entry
                    .future
                    .as_mut()
                    .poll(&mut Context::from_waker(&waker))
                    .is_ready()
            } {
                self.slots[index] = None;
                self.live -= 1;
                self.free.push(index);
            }
        }
        count
    }
}
