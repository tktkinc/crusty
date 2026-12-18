# Crusty development notes

## Build and test

On Apple Silicon macOS use rustup, Python 3.12+, zstd and the Apple command line tools. Run `./build.sh --bootstrap` once to install the pinned toolchain with rustc-dev and rust-src and fetch locked dependencies. Subsequent builds work offline. Run from this directory.

```sh
./build.sh
bin/crusty check ui/fixtures/counter.rs
bin/crusty build cases/stream_ui.rs -o target/libstream.rlib
python3 crusty/release.py
python3 crusty/serve_test.py
python3 crusty/watch_test.py
python3 crusty/ui.py
cargo +nightly-2026-11-25 test --offline --manifest-path ui/Cargo.toml
cargo +nightly-2026-11-25 test --offline --manifest-path executor/Cargo.toml
python3 crusty/verify.py --packed speed
python3 crusty/generics.py
```

The [SDK notes](crusty/README.md) cover the package, memory and benchmark options. The [compiler](compiler/README.md) accepts a Rust file, stdin or an app directory. It finds its packaged SDK automatically. The [resident service](compiler/README.md#on-demand-project-service) reads app modules through callbacks and emits a relocatable object in memory. The [prototype loader](loader/src/lib.rs) binds a small ARM64 app to a precompiled runtime. The archive CLI still uses host linking. The optional shared string test uses a sibling `../tonic` checkout. Run `bash crusty/strings.sh` to build the [shared text app](cases/shared_text.rs) and test it against the Tonic string pool.

## Proposed app model

Distribute one project containing all app source. The device supplies Crusty, a matching SDK and the platform libraries. App builds need no registry, third-party crate resolution, dependency downloads or app build scripts. Crusty's own build dependencies are separate.

### Rust standard library and services

Build the reusable implementation of `tonic_std` ahead of time with LLVM. Prefer upstream Rust `core`, `alloc` and `std` wherever their behavior fits Tonic. Re-export the original types and traits when possible so app code can use ordinary Rust APIs without conversions. Use standard strings, collections, iterators, formatting and futures. Check implicit system dependencies such as random seeding when selecting defaults.

**Crusty-built Rust can reach platform APIs only through policy.** This applies to apps, service tasks and any library code they call. There is no default filesystem, networking or other host API. Reusing Rust's standard library must preserve this rule, including for implicit effects.

A service task may receive low-level operations through its own policy and expose typed entries to callers. Its inbound policy determines which entries each caller can use and under what constraints. Calling an entry does not give the caller the service's underlying access.

Tonic's Bluetooth adapter discovery illustrates the boundary. The native provider serves discovery for `system.bluetooth`. The checked contract in `system/bluetooth/src/l4/bluetooth/bluetooth-adapters.policy.rs` names operations to start, poll and cancel discovery. A caller can use the entries its policy permits without direct Bluetooth hardware access.

Provide shared primitives for connections, handles, IPC, shared memory, callbacks and streams in `tonic_std`. Generate service-specific contracts separately.

Use one compatible Rust sysroot for types shared between the app and precompiled libraries. LLVM can compile concrete implementations once. Crusty still needs metadata and generic bodies for app-specific specializations. The current trimmed sysroot builds `core` and `alloc` and cannot link stock `std` directly. Integrating more of upstream `std` requires a matching build or switching to the matching stock libraries.

### Platform SDK

**App code always compiles against a policy-narrowed view of `tonic_std`.** The full platform catalog is available for discovery. Checking, incremental builds and native builds all use the effective platform contract for the current project and target. If that contract is missing or invalid, report an error. Never fall back to the full SDK.

Generate the app's platform types and thin IPC shims from that contract. Policy can introduce synthetic functions and their types as well as select existing SDK members. Include types needed by signatures without exposing unrelated methods. Reject calls the contract cannot support at compile time. The serving policy still evaluates runtime conditions.

Cache the generated view by effective contract, platform SDK, ABI, compiler and target. A policy change must invalidate any cached checks or code that rely on a changed view.

For example, Planes assigns `this.root.opacity = v` in `render.macos.ts`. Its layer style policy allows `CALayer_setOpacity`. The Rust view could expose `layer.set_opacity(v)?` with an `f32` parameter. A setter grant alone gives no getter. Use a generated wrapper with a private handle so the full SDK's inherent methods cannot leak through a type alias or `Deref`.

Mirror Tonic's two discovery surfaces. Agents can search the full SDK catalog (`/tonic/sdk`) and inspect the app's exact bindings (`/tonic/apps/<app>/policy/types`). Offer searchable names, native spellings, Rust signatures, docs, availability and policy provenance on demand. Generate the app reference and compiler input from the same declarations. Keep the full catalog outside the app compile path.

Production contract generation and IPC integration remain design work.

### Shared UI

The [ui library](ui/README.md) provides function components, typed props, keys, hooks, context, `jsx!` and a concrete `Element` return type. The shared runtime owns component identity, state and reconciliation. Each platform supplies typed native elements and a renderer that applies the changes. The app decides what semantic components mean.

The [counter](ui/fixtures/counter.rs) uses an in-memory renderer. `bash build.sh` compiles the library with LLVM. `python3 crusty/ui.py` refreshes that library, checks valid and invalid JSX edits in the same Crusty worker, compiles the app with Cranelift and runs the linked native counter.

The [guest executor](executor/README.md) polls local futures on the existing guest thread. Platform work can proceed independently and return results through policy channels. The host drives input and async tasks even while the renderer is busy. When the renderer grants a frame, pull a coalesced batch of ordered node operations. The [stream fixture](cases/stream_ui.rs) checks this under Crusty with 1,000 items and one changed attribute.

> We plan to use **Fizz** for branding.

For example, an app could ship these files together.

```text
app.rs
chat_window.rs           # ChatWindow, ChatWindowProps and a default implementation
chat_window.macos.rs     # macOS implementation
chat_window.android.rs   # Android implementation
```

Shared code always calls ChatWindow with the same props. Resolve its implementation using the device platform flag before type checking. Only the selected implementation sees the corresponding native API. Type-check it against the shared signature. If the file is absent, use the app's default, which may return an empty element. A broken implementation must produce a diagnostic. An app with no UI for a target can still build and run.

Check all supported targets when developing the app. Compile only the selected target on device. Cache generated code per device using the selected sources, compiler and SDK versions, target features and policy. A change confined to a macOS implementation should leave the Android cache valid.

The directory compiler and watch accept `--platform NAME` and default to macOS source files. With `--l4`, they select the platform L4 variant first, followed by the platform variant, shared L4 variant and shared source. The flags select sources for the installed compiler target and preview host. The Planes and dashboard fixtures simulate UI work for compiler tests.

## Size and error recovery

On Apple Silicon macOS, the [size probe](crusty/size_probe.py) links a stripped Rust executable using Tonic's distribution build of rusty_v8 150.4.0. It initializes V8, compiles a script and checks the result. The 40,814,016-byte executable includes its minimal host. Tonic's TypeScript 7 compiler guest for darwin-arm64 was 15,595,058 bytes (compiler fingerprint beginning `2b83461a`). This comparison excludes the TypeScript declaration bundle, platform code and app code. The Crusty comparison includes the compiler and six metadata files. The downloadable package also includes the web preview host and loader.

The earlier compiler used abort and a supervisor that restarted its child after errors. Its executable was 42.11 MiB and its installed package was 54.86 MiB. The resident compiler uses unwinding to recover from rustc's fatal diagnostic sentinel. The executable grew by 18.29 MiB. Comparing the two Mach-O binaries with `size -m` showed 12.51 MiB more unwind and exception tables, 5.59 MiB more machine code and about 0.19 MiB of other changes. The builds also differ in service code. Guest apps still use abort.

We replayed 15 cycles in each version of `check --project` using the same packaged SDK. Each cycle changed the counter's initial integer, replaced it with a string, then restored a valid integer. Median service times include the compiler child's restart where applicable. They exclude client transport and rendering.

| Counter check | Earlier restart build | Resident build |
| --- | ---: | ---: |
| Valid edit | 6.35 ms | 5.66 ms |
| Invalid edit | 6.90 ms | 6.16 ms |
| First valid edit after the error | 47.36 ms | 5.85 ms |

## Planes comparison

An earlier experiment on the [Planes workload](planes-svg/lib.rs) moved reusable widgets into a precompiled LLVM library. Across six warm single-threaded builds, median app compilation fell from 350.81 to 227.30 ms. Simulated replay CPU time fell from 58 to 35 ms. The all-LLVM version took 20 ms. The current [SDK test](crusty/verify.py) checks the replay against LLVM.

The historical comparison covers app compilation and simulated replay separately. It excludes the one-time library build and does not measure wall time to an actual first frame.

### Incremental Planes builds on Apple Silicon

Run `python3 crusty/build_cache_bench.py --paired`. Each mode has a resident process. The host rotates their execution order and sends one edit at a time. Results are median wall milliseconds over eight changes to the home latitude, excluding startup, the first build and execution. Both runs use the same hardware and settings. The VFS host holds the artifacts in memory.

| Full app | Run 1 | Run 2 |
| --- | ---: | ---: |
| Existing Cranelift function cache | 475 | 377 |
| Also reuse rustc queries, one codegen unit | 193 | 197 |
| Reuse queries and unchanged codegen units, 16 units | 107 | 104 |
| Also write the checkpoint and native bundle on every edit | 119 | 110 |

The baseline evaluated 1,282 instance dependency queries per edit. The incremental build evaluated two and reused 15 of 16 units. In a separate interleaved comparison, turning off unit reuse while retaining the query graph and 16 units took 265–289 ms. With reuse the same group took 101–110 ms. Using 32 units took 95–114 ms. Moving the tree and keyed diff into an LLVM-built library took 84–104 ms with 16 units, excluding the library build.

The separate `python3 crusty/build_cache_bench.py` sweep produced a 7.54 MiB checkpoint and a 1,111 KiB native bundle for Planes. A fresh process restored and rebuilt unchanged input in 81 ms and restored with one new edit in 120 ms, measured from the first request. A single-unit default object was 944 KiB. The first build still needs to populate the cache. Different edits invalidate different amounts of code, and the units vary in size.

The [loader and cache test](crusty/build_cache_test.py) compares outputs with both native reuse layers disabled, preserving the same rustc graph configuration. It runs a counter and a Planes loading screen with the in-process loader. The [full replay test](crusty/build_cache_replay.py) links the generated units into the typed test host and compares the full and prebuilt-widget variants to LLVM.

## Native counter linking

Run `python3 crusty/counter_link.py` after building Crusty on Apple Silicon macOS. The [benchmark](crusty/counter_link.py) builds one LLVM runtime archive for both paths. A prebuilt host exposes its Rust symbols plus three memory primitives through a generated lookup table. The [loader](loader/src/lib.rs) patches the guest's branches, import slots and constant pointers, including method tables. It makes the code executable and the data read-only before returning the entry address. The host releases each image after the counter unmounts.

The benchmark compiles one Cranelift object per edit and runs those exact bytes both ways. The static comparison uses Apple's `ld` with dead stripping to link the guest, a precompiled entry shim and the SDK into one executable. Both modes use macOS system libraries. The loaded path sends the object over a pipe to a prebuilt host. A separate loader dylib keeps the test loader's Rust standard library separate from the guest allocator.

Medians over 15 edits after one warm-up on a local Apple Silicon Mac follow. Building the object took 31.65 ms. Each first result includes mounting an in-memory counter, applying two clicks, checking its rendered value and unmounting. The last column averages 5,000 repetitions per edit.

| Path | Launch or send to first result | Build to first result | Repeated counter |
| --- | ---: | ---: | ---: |
| Newly linked executable | 111.57 ms | 161.69 ms | 1.14 µs |
| Same executable launched again | 2.02 ms | Already built | 1.15 µs |
| New process using the prebuilt host | 2.34 ms | 34.10 ms | 1.15 µs |
| Already running host | 0.17 ms | 31.82 ms | 1.03 µs |

Writing the object and linking took 17.97 ms. Binding it inside the resident host took 0.089 ms, included in the 0.17 ms above. Build-to-result times combine the measured stages per edit before taking the median. They exclude SDK preparation, benchmark setup and compilation service response transport. The large delay launching a newly linked file was specific to this test environment. Treat it separately from link time. No real display was involved.

The per-edit object was 89,464 bytes and the linked executable was 130,696 bytes. The prebuilt host and loader took 600,568 and 368,560 bytes respectively, shared across edits. The benchmark assumes a trusted matching SDK and known entry signature. It does not provide runtime isolation or support unloading code with outstanding callbacks.

## Pixel 10a live edits

A follow-up experiment on the Android 16 Pixel 10a used the Tally workload and the same first UI flush endpoint as the standalone comparison. Every mode ran 12 edits in each of two passes, once in forward order and once in reverse. The table gives medians over 24 edits per mode, excluding initial builds. Every edit changed the initial count and produced 42 operations with the expected digits. The resident host replaced its ARM64 object after the previous invocation exited and remounted the app.

| Configuration | Edit to first flush |
| --- | ---: |
| Separate check and build, new host | 444.2 ms |
| Direct build, new host | 341.4 ms |
| Direct build, resident host | 311.3 ms |
| Resident host and Cranelift function cache | 252.5 ms |
| Resident host and rustc incremental graph | 300.8 ms |
| Resident host and both caches | 262.4 ms |
| Resident host and reduced optimization | 304.0 ms |
| Resident host, reduced optimization and function cache | 275.8 ms |
| Resident host and precompiled counter component | 51.7 ms |

The Cranelift cache reused 115 of 116 functions per edit. The resulting objects matched uncached builds byte for byte with the same settings. The compiler still lowered the entire app to Cranelift IR. The rustc graph loaded on all measured graph-enabled edits. The graph alone had a smaller benefit and combining it with the function cache cost time on this fixture.

The split experiment moved the entire counter implementation into an LLVM-built library. Only the small Rust caller that supplies its initial count changed. An edit inside the counter would require rebuilding that library. The split and resident host are Android benchmark prototypes. The project compiler uses the function cache in its resident service and watch uses direct builds. Watch still starts a fresh native host.

## Native L4Re port considerations

Assume the host supplies a VFS. Start with the pinned tkfiasco Rust static library path for ARM64. The compiler needs Rust std and the app uses core and alloc. Build matching SDK metadata and runtime libraries for the guest ABI. Expose a resident compiler entry point with host callbacks for app sources, SDK metadata, diagnostics, cache and native objects. Source requests already use the service protocol. The command line driver and rustc metadata reader still use host paths and file mappings.

The compiler's default thread stack is 17 MiB. The L4Re Rust std adapter at tkfiasco revision `2f985b9` caps pthread stacks just below 2 MiB. Test a compiler entry with an explicitly provisioned stack, including any compiler-created workers, and verify thread-local state, synchronization, allocation and unwinding across a failed check followed by repair. Then test a native build and first UI flush. The host must supply a compatible loader for the ARM64 object and the matching precompiled runtime. Android's benchmark loader only covers Tally's relocations. No native L4Re run has been verified.
