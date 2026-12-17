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

### Android · Pixel 10a

On the [Tally counter](web/starter/app.rs), a cached Crusty app delivered its first UI batch in **35 ms**, compared with **122 ms** for JavaScript on V8. With an existing WebView displaying the app, cached launches were much closer. TypeScript showed live edits sooner in both setups.

All compilation and execution ran on a Pixel 10a with Android 16 using experimental Android builds. Times are medians of 10 fresh launches, 10 cached relaunches and 80 live edits per implementation in each setup.

| Setup and measurement | Crusty | TypeScript + V8 |
| --- | ---: | ---: |
| First UI flush · fresh build | 444.6 ms | 845.9 ms |
| First UI flush · cached relaunch | 34.8 ms | 122.5 ms |
| First UI flush · live edit | 444.9 ms | 233.8 ms |
| WebView frame · fresh build | 517.7 ms | 840.9 ms |
| WebView frame · cached relaunch | 147.5 ms | 139.5 ms |
| WebView frame · live edit | 496.5 ms | 188.1 ms |

**First UI flush** measures from the request until the host writes the first batch of UI operations to a pipe. Each run starts a new host. Crusty loads a native ARM64 object. Standalone V8 loads React and Tonic's reconciler from JavaScript, without an app snapshot. Both emit JSON and stop before layout or painting. Cached relaunches reuse compiled artifacts. Neither resumes a suspended process.

**WebView frame** measures from navigation or an edit request through two animation frame callbacks after the DOM update. An existing WebView applies Crusty's operations using JavaScript or runs React DOM directly. The server is already running. These are separate experiments with different runtime startup costs, so subtracting their times won't isolate rendering cost.

#### Type checking without building or running the app

| Pixel 10a · median per compiler | Crusty | Tonic's Go TypeScript compiler |
| --- | ---: | ---: |
| Compiler launch through first check (10 runs) | 277.2 ms | 702.3 ms |
| Valid edit with resident compiler (80 edits) | 97.3 ms | 124.2 ms |
| Reject an invalid prop (20 edits) | 108.6 ms | 124.8 ms |
| Check the repair (20 edits) | 100.0 ms | 117.6 ms |

### Apple Silicon macOS · browser preview

On the [Tally counter](web/starter/app.rs), Crusty reached the first frame **34 ms sooner** on a fresh build. TypeScript + V8 showed live edits **15 ms sooner**. Cached launches were within 5 ms.

We compared Crusty's [browser preview](web/README.md) with an equivalent React DOM app using Tonic's Go-based TypeScript compiler and Chromium's V8. Both versions type-checked the app and used the same CSS, 60 ms file polling interval and 15 ms debounce.

| Launch · median of 10 runs per version | Crusty | TypeScript + V8 |
| --- | ---: | ---: |
| Fresh compilation | 62.9 ms | 104.9 ms |
| Launch → DOM populated | 122.6 ms | 157.0 ms |
| Launch → first frame | 153.3 ms | 187.1 ms |
| Cached launch → first frame | 97.2 ms | 101.4 ms |

| Live edits · median of 80 saves per version unless marked | Crusty | TypeScript + V8 |
| --- | ---: | ---: |
| Type check | 6.8 ms | 7.7 ms |
| Native code generation or JavaScript emit | 27.5 ms | 10.3 ms |
| Total compiler work | 34.6 ms | 17.9 ms |
| Save → DOM updated | 91.7 ms | 77.2 ms |
| Save → browser frame | 101.1 ms | 85.8 ms |
| Save → browser frame, 95th percentile | 136.7 ms | 124.5 ms |

Launch timing starts when the watcher starts. Each live edit changes the initial count with the compiler already running. We estimated frame time with two animation frame callbacks after the DOM update.

These Apple Silicon macOS runs used a warm filesystem and an open browser. Fresh builds cleared the app cache. The first Crusty pilot launch took 639 ms including process startup. The tables exclude that pilot, Tonic's native renderer and IPC.

### Runtime performance

In a [simulated Planes workload](NOTES.md#planes-comparison), moving widget code into an LLVM-built library cut warm app compilation from **351 to 227 ms** and replay CPU time from **58 to 35 ms**. Compiling everything with LLVM ran the replay in 20 ms.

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
