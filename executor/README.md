# Guest executor

`Executor` drives local Rust futures on the thread that owns the guest. It creates no threads, uses no timers or TLS and has no dependency on Tokio. The default build requires `core`, `alloc` and pointer-width atomics. See the [Crusty stream fixture](../cases/stream_ui.rs).

## Host contract

- Create one executor for each participating event loop. Supply a thread-safe `Waker` that latches a notification for that guest. It must not poll the executor inline. A notification between the readiness check and the host wait must remain observable.
- Register local futures with `spawn_local`. They can capture UI state and other non-Send values. Tasks own their futures until completion, cancellation or executor drop. Drop a handle to detach, or call `cancel` to schedule a drop on the owning thread.
- Dispatch IPC and input, then call `run_turn(budget)` with a positive slot budget. Poll each ready task at most once per snapshot. Wakeups during polling wait for the next snapshot. Check `has_ready()` before sleeping. Arrange another turn if any work remains, even if the host already consumed the notification.
- Pull a UI batch only when the renderer can accept it. Servicing async streams does not require a frame. The fixture uses a no-op waker because the test host explicitly drives turns until idle.
- Thread-safe wakeups set a bit in a ready word. The first bit signals the host. An empty local queue refills by scanning one word per machine-word-sized group of allocated slots. Slots are recycled. Futures must tolerate spurious polls.

## Streams

`stream::channel(capacity)` returns one sender and one receiver. Each holds at most one waiter. A full buffer suspends the producer. A closed receiver returns the unsent value. A closed sender leaves queued items readable. Each endpoint yields after 64 consecutive ready operations so a continuously ready stream cooperates with other tasks. Arbitrary CPU work still needs to yield explicitly.

The default stream stays local. The optional `host-sync` feature uses the host standard library's mutex to pass Send items between in-process threads. The Crusty SDK builds without that feature. Cross-domain delivery on L4 still needs a policy-channel adapter. Only the host should translate notifications to platform operations.

Run the tests from the project root.

```sh
cargo test --offline --manifest-path executor/Cargo.toml
cargo test --offline --manifest-path executor/Cargo.toml --features host-sync
python3 crusty/ui.py
```
