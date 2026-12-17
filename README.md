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

In a [follow-up on the same Pixel](NOTES.md#pixel-10a-live-edits), keeping the native host alive and caching compiled functions brought Crusty to **252.5 ms** per edit, about **8% slower** than the 233.8 ms TypeScript + V8 result above. The follow-up used 24 edits and changed the host lifecycle. It predates the incremental native builds measured below.

#### Type checking without building or running the app

| Pixel 10a · median per compiler | Crusty | Tonic's Go TypeScript compiler |
| --- | ---: | ---: |
| Compiler launch through first check (10 runs) | 277.2 ms | 702.3 ms |
| Valid edit with resident compiler (80 edits) | 97.3 ms | 124.2 ms |
| Reject an invalid prop (20 edits) | 108.6 ms | 124.8 ms |
| Check the repair (20 edits) | 100.0 ms | 117.6 ms |

### Incremental native builds on Apple Silicon

Crusty rebuilt the [Planes app](planes-svg/lib.rs) **3.6–4.4× faster** after a small edit by reusing rustc analysis and unchanged native code. Changing the home latitude let Crusty reuse 15 of 16 codegen units. Rustc recomputed just two queries about the dependencies of concrete generic functions, down from 1,282.

| Warm Planes build | Run 1 | Run 2 |
| --- | ---: | ---: |
| Cranelift function cache only | 475 ms | 377 ms |
| Also reuse rustc analysis with one codegen unit | 193 ms | 197 ms |
| Reuse unchanged units with `--build-cache 16` | **107 ms** | **104 ms** |
| Also save the checkpoint and native bundle through the VFS | 119 ms | 110 ms |

Each column shows median wall time for eight edits per mode on macOS. These [build measurements](NOTES.md#incremental-planes-builds-on-apple-silicon) end before app execution. We haven't measured TypeScript + V8 on the same Planes edit. The Android table measures a different app through its first UI flush.

The Planes checkpoint occupied **7.54 MiB** and the native bundle **1.09 MiB**. In a separate run, a fresh compiler restored the checkpoint and built a new edit in **120 ms**. The first build still compiles the whole app, and larger changes can invalidate more code.

### Compiler size

Our size goal is **roughly the footprint of V8 and the TypeScript compiler combined**. These are local Apple Silicon macOS measurements.

| Component | On disk |
| --- | ---: |
| Minimal V8 host built from Tonic's V8 library | 38.92 MiB |
| Tonic's Go-based TypeScript compiler | 14.87 MiB |
| **V8 + TypeScript** | **53.80 MiB** |
| Crusty compiler executable | 60.68 MiB |
| **Crusty with bundled SDK metadata** | **73.45 MiB** |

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

## Embed the compiler

One [compiler service](compiler/README.md#on-demand-project-service) can keep multiple projects warm against one SDK. The host supplies source files on demand and stores artifacts through a virtual filesystem (VFS).

```sh
bin/crusty serve --jobs 2 --build-cache 16 --platform-id "$PLATFORM_ID"
```

Set `PLATFORM_ID` to a 64-digit hex fingerprint of the compiler, target, SDK and runtime ABI. [Two concurrent projects](compiler/README.md#two-concurrent-projects) share immutable library metadata and keep separate diagnostics and caches. The 16 codegen units set how finely the compiler can reuse native code. Each build still uses sequential frontend and backend settings.

With [incremental builds](compiler/README.md#incremental-native-builds) enabled, send `persist: true` and the source ID on a build to save the project's checkpoint and runnable bundle. The [ARM64 loader](loader/src/lib.rs) can load that bundle without starting the compiler. The [native counter benchmark](NOTES.md#native-counter-linking) demonstrates loading app code against a precompiled runtime.
