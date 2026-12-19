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

On the [Tally counter](web/starter/app.rs), Crusty reached the first UI flush sooner on both fresh and cached launches. **Live edits were about even** at 234.9 ms for Crusty and 240.2 ms for TypeScript + V8. The middle 50% of edit times overlapped (229–243 ms and 227–251 ms, respectively).

We reran both toolchains on a Pixel 10a with Android 16 using experimental Android builds. Each measurement starts with the request and ends when the host flushes the first 42 UI operations as JSON to a pipe. Layout and painting are outside the measurement.

| Time to first UI flush · median | Crusty | TypeScript + V8 |
| --- | ---: | ---: |
| Fresh build and launch (10 runs) | 494.7 ms | 886.7 ms |
| Cached relaunch (10 runs) | 38.0 ms | 123.9 ms |
| Live edit with a resident compiler (80 edits) | 234.9 ms | 240.2 ms |

Each run starts a new runtime process. Cached launches skip the Rust and TypeScript compilers. Crusty loads a native ARM64 bundle. V8 loads emitted JavaScript, React and Tonic's reconciler without an app snapshot. For live edits, Crusty used `--build-cache 16` and kept its incremental state in memory.

#### Keeping the Crusty runtime alive

In a separate Crusty-only test, the host stayed alive and remounted Tally after each edit. Rustc split Tally into six codegen units and reused five on every edit.

| Crusty configuration | Median edit to first UI flush (24 edits each) |
| --- | ---: |
| Compiled function cache only | 257.5 ms |
| Add incremental rustc analysis, one codegen unit | 258.1 ms |
| Reuse unchanged codegen units | **201.2 ms** |
| Also save the build cache and native bundle through the in-memory VFS on every edit | 223.9 ms |

The median build checkpoint was 837 KiB. The VFS timing includes transferring the bytes to the host and excludes physical disk writes.

#### Type checking without building or running the app

These measurements come from an earlier check-only run on the same Pixel.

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
| Crusty compiler executable | 60.71 MiB |
| **Crusty with bundled SDK metadata** | **73.51 MiB** |

The [measurements](NOTES.md#size-and-error-recovery) exclude platform libraries and app code. Keeping Crusty warm through type errors costs space. On the counter, the median check after fixing an error fell from 47.4 to 5.8 ms.

## Try it

The browser preview runs on Apple Silicon macOS. See the [build prerequisites](NOTES.md#build-and-test).

```sh
./build.sh --bootstrap
bin/crusty new tally
cd tally
./crusty watch
```

Open http://127.0.0.1:5173/ and edit `app.rs`. Rust owns the UI state. A small browser client applies streamed DOM changes and sends clicks back. The terminal reports compile results and elapsed time from launch. An invalid edit leaves the last working preview interactive.

To try it on another device, run `./watch-tailscale.sh` from the repository root. It creates a [starter project](web/starter/app.rs) under `target/tally` if needed and prints the URL to open on your tailnet. To serve your own project, run `./watch-tailscale.sh ./tally 5173`. Stop with Ctrl-C.

The [preview server](web/README.md) has no login. Anyone who can reach its port can see diagnostics and interact with the same app.

## Run a script

From the repository root, run a file or pipe in a few lines of Rust.

```sh
bin/crusty run cases/script.rs
echo 'let double = |n| n * 2; double(21)' | bin/crusty run -
bin/crusty run --check cases/script.rs
```

Scripts use the same native SDK as apps. Write top-level statements and let Rust infer local and closure types. The last expression prints automatically unless it ends in a semicolon. The [script and preview hosts](compiler/README.md#guest-panic-recovery) catch guest panics and report the failure.

## Embed the compiler

One [compiler service](compiler/README.md#on-demand-project-service) can keep multiple projects warm against one SDK. The host supplies source files on demand and stores artifacts through a virtual filesystem (VFS).

```sh
bin/crusty serve --jobs 2 --build-cache 16 --platform-id "$PLATFORM_ID"
```

Set `PLATFORM_ID` to a 64-digit hex fingerprint of the compiler, target, SDK and runtime ABI. [Two concurrent projects](compiler/README.md#two-concurrent-projects) share immutable library metadata and keep separate diagnostics and caches. The 16 codegen units set how finely the compiler can reuse native code. Each build still uses sequential frontend and backend settings.

With [incremental builds](compiler/README.md#incremental-native-builds) enabled, send `persist: true` and the source ID on a build to save the project's checkpoint and runnable bundle. The [ARM64 loader](loader/src/lib.rs) can load that bundle without starting the compiler. The [native counter benchmark](NOTES.md#native-counter-linking) demonstrates loading app code against a precompiled runtime.


## Build an Android image

From an Apple Silicon Mac with Python 3, Android NDK r27 and the pinned
`nightly-2026-11-25` Rust compiler, install the `rustc-dev` component and
`aarch64-linux-android` Rust target. Use `--host` to build the macOS packaging
compiler or omit it to build the compiler executable for ARM64 Android.

```sh
compiler/build-android.sh --host "$NDK" target/android
compiler/build-android.sh "$NDK" target/android
target/android/host-sdk/bin/crusty android-image --l4 app.rs -o app.o
```

The Android package is in `target/android/sdk`. It includes an API 28
compiler binary with 16 KiB load segment alignment and the matching Rust
metadata under `lib/rustlib/aarch64-linux-android/lib`. If the executable
and SDK live separately on the device, pass `--sysroot` explicitly.

```sh
/path/to/crusty android-image --sysroot /path/to/sdk --l4 app.rs -o app.o
```

The `android-image` command uses the safe, `no_std` Rust frontend and
exports one fixed entry with the following signature.

```rust
pub extern "C" fn tonic_app_entry() -> u64 {
    42
}
```

The result is a little-endian AArch64 ELF relocatable object. The embedding
host must place its sections, apply its relocations, and resolve any
supported imports before calling `tonic_app_entry`. The compiler preserves
code, data, and unwind relocations.
