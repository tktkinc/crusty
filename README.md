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

### Crusty vs standalone V8 on Android

On the [Tally counter](web/starter/app.rs), Crusty delivered the first UI batch in **34.8 ms** on a cached launch, compared with **122.5 ms** for V8. Crusty also finished a fresh build and launch sooner. TypeScript + V8 was faster after a live edit.

We ran both toolchains on a Pixel 10a with Android 16 using experimental Android builds. Each measurement starts with the request and ends when the host flushes the first 42 UI operations as JSON to a pipe. Layout and painting are outside the measurement.

| Time to first UI flush · median | Crusty | TypeScript + V8 |
| --- | ---: | ---: |
| Fresh build and launch (10 runs) | 444.6 ms | 845.9 ms |
| Cached relaunch (10 runs) | 34.8 ms | 122.5 ms |
| Live edit with a resident compiler (80 edits) | 444.9 ms | 233.8 ms |

Each run starts a new runtime process. On a cached launch, Crusty loads a native ARM64 object. V8 loads the emitted JavaScript, React and Tonic's reconciler without an app snapshot. The cached launch isolates runtime startup and execution from TypeScript and Rust compilation.

#### Type checking without building or running the app

| Pixel 10a · median per compiler | Crusty | Tonic's Go TypeScript compiler |
| --- | ---: | ---: |
| Compiler launch through first check (10 runs) | 277.2 ms | 702.3 ms |
| Valid edit with resident compiler (80 edits) | 97.3 ms | 124.2 ms |
| Reject an invalid prop (20 edits) | 108.6 ms | 124.8 ms |
| Check the repair (20 edits) | 100.0 ms | 117.6 ms |

### Compiler size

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
