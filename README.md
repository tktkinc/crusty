# Crusty

Crusty is a small, embeddable Rust compiler prototype for building apps directly on a device. The goal is for an agent to write Rust much like it writes React, check an edit, run the app, and repeat in milliseconds.

We care about **time to first useful output** and **how fast the app runs after that**. TypeScript checks edits quickly, and V8 starts running JavaScript quickly and optimizes it as it runs. That's the bar for Crusty.

## How it works

A stripped-down Rust compiler can produce native code quickly, but that code can run considerably slower than LLVM's output. Crusty splits the work.

- **Build libraries once with LLVM.** Spend the optimization time on reusable code like UI reconciliation and platform services.
- **Build app code on the device with Cranelift.** Crusty type-checks Rust, generates native code for the app, and lets it call those optimized libraries.

The [UI library](ui/README.md) provides typed props, function components, hooks and JSX. Here's part of the [counter app](ui/fixtures/counter.rs).

```rust
component! {
    fn Counter(cx, props: { initial: i32 }) {
        let count = cx.use_state(|| props.initial);
        let value = count.get();
        let increment = cx.use_callback((), move |()| count.update(|n| n + 1));
        jsx! { <Button value={value} on_click={increment} /> }
    }
}
```

## Early results

In a [simulated Planes workload](NOTES.md#planes-comparison), moving widget code into an LLVM-built library cut warm app compilation from **351 to 227 ms** and replay CPU time from **58 to 35 ms**. Compiling everything with LLVM ran the replay in 20 ms.

Our size goal is **roughly the footprint of V8 and the TypeScript compiler combined**. These are local Apple Silicon macOS measurements.

| Component | On disk |
| --- | ---: |
| Minimal V8 host built from Tonic's V8 library | 38.92 MiB |
| Tonic's Go-based TypeScript compiler | 14.87 MiB |
| **V8 + TypeScript** | **53.80 MiB** |
| Crusty compiler executable | 60.41 MiB |
| **Crusty with bundled SDK metadata** | **73.18 MiB** |

The [measurements](NOTES.md#size-and-error-recovery) exclude platform libraries and app code. Keeping Crusty warm through type errors costs space. On the counter, the median check after fixing an error fell from 47.4 to 5.8 ms.

## Try it

The prototype currently targets Apple Silicon macOS. See the [build prerequisites](NOTES.md#build-and-test).

```sh
./build.sh --bootstrap
bin/crusty new tally
cd tally
./crusty watch
```

Open http://127.0.0.1:5173/ and edit `app.rs`. Rust owns the UI state. A small browser client applies streamed DOM changes and sends clicks back. The terminal reports compile results and elapsed time from launch. An invalid edit leaves the last working preview interactive.

To try it on another device, run `./watch-tailscale.sh` from the repository root. It creates a [starter project](web/starter/app.rs) under `target/tally` if needed and prints the URL to open on your tailnet. To serve your own project, run `./watch-tailscale.sh ./tally 5173`. Stop with Ctrl-C.

The [preview server](web/README.md) has no login. Anyone who can reach its port can see diagnostics and interact with the same app.

The [compiler service](compiler/README.md#on-demand-project-service) requests source files on demand. The demo builds and runs a small app against a precompiled runtime. The [native counter benchmark](NOTES.md#native-counter-linking) also runs the JSX example. The loader supports a subset of ARM64 objects.
