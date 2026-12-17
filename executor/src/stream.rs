//! Bounded single-producer single-consumer stream. Each endpoint has one
//! waiter. Never call a waker or drop user items while holding the queue.
use alloc::collections::VecDeque;
use core::{
    future::poll_fn,
    task::{Poll, Waker},
};
#[cfg(not(feature = "host-sync"))]
use {alloc::rc::Rc as Shared, core::cell::RefCell as Lock};
#[cfg(feature = "host-sync")]
use {alloc::sync::Arc as Shared, std::sync::Mutex as Lock};

struct Buffer<T> {
    items: VecDeque<T>,
    capacity: usize,
    closed: bool,
    reader: Option<Waker>,
    writer: Option<Waker>,
}
struct Pipe<T> {
    shared: Shared<Lock<Buffer<T>>>,
    burst: u8,
}
impl<T> Pipe<T> {
    fn with<R>(&self, f: impl FnOnce(&mut Buffer<T>) -> R) -> R {
        #[cfg(feature = "host-sync")]
        let mut buf = self.shared.lock().unwrap();
        #[cfg(not(feature = "host-sync"))]
        let mut buf = self.shared.borrow_mut();
        f(&mut buf)
    }
}
pub struct Sender<T>(Pipe<T>);
pub struct Receiver<T>(Pipe<T>);

pub fn channel<T>(capacity: usize) -> (Sender<T>, Receiver<T>) {
    assert!(capacity > 0);
    let inner = Shared::new(Lock::new(Buffer {
        items: VecDeque::with_capacity(capacity),
        capacity,
        closed: false,
        reader: None,
        writer: None,
    }));
    (
        Sender(Pipe {
            shared: inner.clone(),
            burst: 0,
        }),
        Receiver(Pipe {
            shared: inner,
            burst: 0,
        }),
    )
}

impl<T> Sender<T> {
    /// Wait for capacity. Return the unsent item if the receiver closed.
    pub async fn send(&mut self, value: T) -> Result<(), T> {
        let mut item = Some(value);
        poll_fn(|cx| {
            // An always-ready stream must return to the executor periodically,
            // even with a concurrent peer keeping the buffer moving.
            if self.0.burst == 64 {
                self.0.burst = 0;
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            let (result, wake) = self.0.with(|buf| {
                if buf.closed {
                    return (Poll::Ready(Err(item.take().unwrap())), None);
                }
                if buf.items.len() == buf.capacity {
                    return (Poll::Pending, buf.writer.replace(cx.waker().clone()));
                }
                buf.items.push_back(item.take().unwrap());
                (Poll::Ready(Ok(())), buf.reader.take())
            });
            self.0.burst = if result.is_ready() {
                self.0.burst + 1
            } else {
                0
            };
            if result.is_ready()
                && let Some(w) = wake
            {
                w.wake();
            }
            result
        })
        .await
    }
}
impl<T> Receiver<T> {
    /// Drain buffered items before returning None after the sender closes.
    pub async fn next(&mut self) -> Option<T> {
        poll_fn(|cx| {
            // An always-ready stream must return to the executor periodically,
            // even with a concurrent peer keeping the buffer moving.
            if self.0.burst == 64 {
                self.0.burst = 0;
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            let (result, wake) = self.0.with(|buf| {
                if let Some(v) = buf.items.pop_front() {
                    return (Poll::Ready(Some(v)), buf.writer.take());
                }
                if buf.closed {
                    return (Poll::Ready(None), None);
                }
                (Poll::Pending, buf.reader.replace(cx.waker().clone()))
            });
            self.0.burst = if result.is_ready() {
                self.0.burst + 1
            } else {
                0
            };
            if result.is_ready()
                && let Some(w) = wake
            {
                w.wake();
            }
            result
        })
        .await
    }
}
impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let (wake, _) = self.0.with(|b| {
            b.closed = true;
            (b.reader.take(), b.writer.take())
        });
        if let Some(w) = wake {
            w.wake();
        }
    }
}
impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        let (wake, _, _) = self.0.with(|b| {
            b.closed = true;
            (
                b.writer.take(),
                b.reader.take(),
                core::mem::take(&mut b.items),
            )
        });
        if let Some(w) = wake {
            w.wake();
        }
    }
}
