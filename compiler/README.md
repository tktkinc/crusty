# Crusty compiler

The project builds a pinned subset of the Rust frontend and the Cranelift ARM64 backend into one compiler. The build stages an isolated copy of rustc-dev under target, applies the compiler patches, and uses [Cargo.lock](Cargo.lock) and [the manifest template](Cargo.toml.in). Upstream Rust sources and downloaded dependencies stay outside the project sources.

## Use

From the project root, run `./build.sh --bootstrap` for a first build or `./build.sh` with dependencies cached. See the [root instructions](../README.md) for prerequisites.

```sh
bin/crusty --version
bin/crusty check ui/fixtures/counter.rs
bin/crusty build cases/stream_ui.rs -o target/libstream.rlib
echo 'pub fn view() -> ui::Element { ui::Element::empty() }' | bin/crusty check -
```

Supply a directory instead of a file for a multi-file app. The entry point is app.rs. The driver collects Rust modules into an in-memory source map under /app. It skips symlinks inside the directory, hidden entries and `target`. Directory inputs and pushed projects default to the compiler's host platform, currently macOS.

Use `crusty check PROJECT --platform android --l4` to check specifically named source variants. For each logical `x.rs`, including `app.rs` and nested `mod.rs`, `--l4` uses the first existing file in this order.

1. `x.<platform>.l4.rs`
2. `x.<platform>.rs`
3. `x.l4.rs`
4. `x.rs`

Without `--l4`, only the platform variant and plain file are candidates. Platform names start with a lowercase ASCII letter and may contain lowercase letters and digits, up to 32 characters. Use ordinary module declarations such as `mod x;`. Directory compilation failures show the original filenames of the selected overrides beside the logical paths. An explicit file uses the supplied path and rejects a mismatched platform suffix when either flag is set. Source selection keeps the same compiler target and SDK, currently `aarch64-apple-darwin`.

The build CLI outputs a native Rust library named guest. A trusted host links it with the matching runtime archives. The compiler targets Rust 2024 with no_std, unsafe code forbidden, panic unwinding and overflow checks. File and stdin mode supply only that source. The SDK makes alloc, ui and executor available without explicit extern crate declarations. No unrestricted tonic_std catalog is installed. The Rust language checks and in-memory source loader do not provide process isolation.

## Scripts

`bin/crusty run cases/script.rs` compiles a single file to an in-memory native object and passes it to the packaged host. Use `-` for stdin or `run --check` to skip code generation and execution. The script prelude imports `Vec`, `String`, `ToString`, `Box`, `vec!`, `format!`, `print!` and `println!`. The last expression prints with Rust's Debug formatting. A trailing semicolon discards it. Type inference works for locals and closures. Named functions still require Rust signatures.

A resident host can send `{"op":"check","script":true}` or `{"op":"build","script":true}`. Supply the script as `app.rs` through the normal source callbacks. The compiler returns native bytes to the caller, who controls execution. Include script mode in the source identity when caching. The compiler wraps the source in `script::entry!{…}`, so diagnostic byte offsets and first-line columns include that prefix.

## Guest panic recovery

Apple Silicon builds include guest panic unwinding by default. Android ELF images retain the existing abort behavior and plain C entry point. Use the matching in-memory loader and unwind-capable SDK. The loader installs a process-lifetime [libunwind callback](https://github.com/llvm/llvm-project/blob/main/libunwind/src/libunwind_ext.h) and unregisters each image's ranges on drop. Keep the loader resident and keep mappings alive through all calls, callbacks, destructors and panic payloads. The private frame section requires this loader for recovery.

The script and preview hosts catch guest panics at a `C-unwind` entry point, report the panic and return status 101. Older projects with `extern "C" fn start` need to change that declaration to `extern "C-unwind" fn start` and use the new SDK. A panic crossing plain C, a second panic during cleanup, or an explicit abort can still end the process. Recovery does not restore application state. Standalone no_std benchmark executables have no catch boundary.

Run `python3 crusty/unwind_test.py` to verify destructor order across a precompiled LLVM library and repeated loads. Run `python3 crusty/script_test.py` to exercise scripts and a failing preview render followed by a successful edit.

## Packaging and testing

`python3 crusty/release.py` creates a relocatable compiler archive and SHA-256 checksum under target/crusty. It unpacks to a temporary directory, checks a multi-file project, exercises diagnostics and runs native compilation with an empty tool search path. The compiler and its seven metadata files travel together. The archive includes the [web preview](../web/README.md) host and scripts. Native host linking separately uses the pinned rustc and the matching LLVM archives from the same build. See [the release test](../crusty/release.py) and [the guest fixtures](../crusty/ui.py).

## On-demand project service

Run one `bin/crusty serve` process for all projects with the same target, immutable SDK and `--extern` libraries. The caller hosts a read-only view of app sources and can provide writable storage for compiler artifacts. The caller generates any policy-specific bindings and supplies a consistent view until the request completes. App files and query state stay in memory unless the host requests persistence. The executable and trusted precompiled SDK metadata are installed files.

The default protocol is serial (`--jobs 1`). Send one JSON line with `{"op":"check"}` or `{"op":"build"}`. Crusty sends a line such as `{"read":"app.rs"}` when it needs a logical source path. Reply with a JSON string containing the UTF-8 source or the JSON value `null` for an absent path. Repeat until a response with `ok` arrives. Each input line is limited to 64 MiB. Close stdin to end the session.

With no source selection flags, the caller continues to resolve suffixes and supply logical files. With `--platform NAME` or `--l4`, supply the original source filenames. For each requested logical path, Crusty sends `read` callbacks for candidates in priority order and stops at the first content reply. For example, `serve --platform android --l4` probes `app.android.l4.rs`, `app.android.rs`, `app.l4.rs` and `app.rs` in that order. Diagnostics still identify logical paths under `/app`.

### Switching projects

Supply an opaque nonempty `project` string. The first check or build opens the project. Omitting the field selects the original unnamed project. These are successive requests, each sent after handling all callbacks and consuming the previous result.

```jsonl
{"project":"planes","op":"check"}
{"project":"chat","op":"build"}
{"project":"planes","op":"check","invalidate":["map.rs"]}
{"project":"chat","op":"close"}
```

Crusty echoes the ID on every source read, artifact read or write, and final response. For example, route `{"project":"planes","read":"app.rs"}` to the planes VFS. Callback replies keep the same format as the unnamed protocol. One trusted host handles the connection. Treat IDs as lookup keys and keep artifact paths scoped to the project.

All projects share loaded SDK and external library metadata bytes, identical source text and the native function cache. Each project has its own path lookups, missing files and last successful incremental check. A named result includes process-wide `source_pool` counts for unique retained UTF-8 `bytes`, distinct `texts` and cumulative `reused` file contents. Rustc still decodes types in each compilation.

Send `close` when a project goes idle to release its view and incremental buffers. The last user of a source text releases its bytes. The service keeps the SDK, native cache and other projects warm. Closing twice is safe. Saved artifacts remain in the host VFS. There is no automatic project eviction. See the [multi-project host and smoke test](../crusty/multi_project_test.py).

Run `python3 crusty/multi_project_bench.py` on macOS to compare the counter and Planes in separate processes and in one alternating process. It reports peak RSS and median wall time for ten warm edits per app including VFS transfers. Separate RSS peaks can include the same file-backed pages.

### Two concurrent projects

Run `bin/crusty serve --jobs 2 --platform-id HEX` to allow two simultaneous requests in one process. Use the same immutable platform and external libraries for both. Each slot uses sequential rustc frontend and backend settings and defaults to a single codegen unit, even if `TMIR_THREADS` is set. This limits compiler parallelism. It doesn't set OS CPU affinity or a hard CPU quota. Rustc may create helper threads.

In this mode, every request and callback reply needs a project ID. Send up to two named requests without waiting. Handle callbacks in any project order and consume each binary frame in full before reading another JSON line. A source exchange might start like this.

```text
→ {"project":"planes","op":"build"}
→ {"project":"chat","op":"build"}
← {"project":"planes","read":"app.rs"}
← {"project":"chat","read":"app.rs"}
→ {"project":"chat","reply":"pub fn count() -> u32 { 3 }"}
→ {"project":"planes","reply":"pub fn count() -> u32 { 4 }"}
```

Wrap **every** callback answer in `{"project":"chat","reply":...}`, including `null` for a miss, `true` or `false` for a write acknowledgement and `{"bytes":N}` followed by N raw bytes for a snapshot. Route artifacts by project ID and logical path. Keep reading stdout while jobs are active. A result includes `slot` (0 or 1) and can arrive before an earlier request finishes. Slots are reusable and carry no persistent identity. Requests for an active project or a third simultaneous job return `ok:false` and `busy:true`. The host can retry when a slot is free.

Use `persist:true` to write a project's check snapshot or native artifact through the supplied VFS as described below. Each project retains its own incremental state across slot changes. The SDK cache loads each metadata path once, including when both projects start cold. Cranelift's function cache remains in memory across both slots. Run [the concurrent host test](../crusty/concurrent_test.py) to exercise VFS routing, independent writes, restoration and error recovery. Run `python3 crusty/concurrent_bench.py` on ARM64 macOS to compare sequential and overlapping pairs of Planes edits.

### Checking and building

A build already type-checks the input. Request a build directly when the app should run. Use a standalone check for diagnostics without code generation. A separate check and build still start separate rustc sessions.

The service keeps [Cranelift function stencils](native_cache.rs) in memory across builds. A build response includes `native_cache` with `hits`, `misses` and `bytes` (serialized payload retained). Hits include equivalent functions within the same build. The service clears the cache at 4,096 entries or before the payload exceeds 8 MiB. With `--build-cache` the service can persist the subset used by each project. Set `CRUSTY_NO_NATIVE_CACHE=1` before starting the service to compare uncached builds. Without `--build-cache`, the frontend, MIR and Cranelift IR still run on the whole input. The backend reapplies current parameters and relocations to each cached function.

For example, in this transcript the arrows show the direction relative to Crusty.

```text
→ {"op":"check"}
← {"read":"app.rs"}
→ "mod label; pub fn count() -> i64 { label::count() }"
← {"read":"label.rs"}
→ "pub fn count() -> i64 { 1 }"
← {"read":"label/mod.rs"}
→ null
← {"ok":true,"diagnostics":[],"elapsed_us":31000,"object_bytes":0}
→ {"op":"check","invalidate":["label.rs"]}
← {"read":"label.rs"}
→ "pub fn count() -> i64 { 2 }"
← {"ok":true,"diagnostics":[],"elapsed_us":1200,"object_bytes":0}
```

Reads follow Rust module declarations, including transitive modules. Both existing files and misses are cached. Include every changed, added or removed path in `invalidate` on the next check or build. With compiler source selection enabled, invalidate the original filename, including its suffix. Adding a previously absent variant invalidates that path’s cached miss. Use `"reset":true` to clear all source and existence entries if the changes are unknown. Both `invalidate` and `reset` apply only to the selected project. Rust `use` imports names from the modules or external libraries already declared. Declaring every SDK file in one index would make rustc read every file.

The final JSON line includes the diagnostics described below. Protocol errors return `ok: false` and an `error` message. Always read exactly `object_bytes` raw bytes immediately after that line before reading any more JSON. Only successful builds return nonzero lengths. By default this is a single regenerated Mach-O object for aarch64-apple-darwin. Crusty uses no assembler or external linker. Checks reuse the last successful in-memory query snapshot. The compiler catches rustc's fatal diagnostic sentinel, discards incomplete writes before the next check and keeps the connection alive. Internal compiler bugs can still end the process.

### Precompiled libraries and the host

Pass `--extern dispatch=/trusted/libdispatch.rmeta` at startup. Repeat the flag for additional libraries. The same flag works with `check` and `build`. Use metadata from the matching Rust revision, target and sysroot. A self-contained rlib with full metadata also works as an extern input. Prefer the separate rmeta when an archive only contains a metadata stub. The host supplies the corresponding native implementation. The service does not extract arbitrary archive members into an app object.

Run `python3 crusty/serve_test.py` for the [reference client](../crusty/serve_test.py). It first builds the LLVM [dispatch library](../cases/modules/dispatch.rs) and a trusted [host](../crusty/dispatch_host.rs). Then it runs Crusty and the prebuilt host in an empty directory with no tool search path. The app imports a typed inline wrapper and passes a literal string through to the precompiled function. The host resolves imports explicitly and calls the known `guest::start` ABI. It can load the same object again without the compiler.

The [loader](../loader/src/lib.rs) is a separate host library for trusted matching objects on Apple Silicon macOS. It handles local branch calls, GOT loads, read-only constants and 64-bit symbol pointers in constant data, including Rust vtables. It registers the private Crusty unwind tables for mapped code. Mutable data, general archive linking and automatic runtime symbol discovery are outside this prototype.

Run `python3 crusty/counter_link.py` to [compare linking and loading](../NOTES.md#native-counter-linking). Both paths run the same JSX counter, including state, click callbacks, reconciliation and unmount. The benchmark creates an explicit export table from the optimized SDK before compiling the app. The host loads a sequence of guest objects without a linker on the edit path. The separate static comparison invokes Apple's linker for each edit.

### Cached apps and platform upgrades

The host supplies the executable mappings and the matching metadata for the selected SDK. The [cache API](../loader/src/cache.rs) keeps the app object independent of those mappings. Use `Image::load_cached` with two host-provided 32-byte IDs.

- The platform ID identifies a compatible set of compiler, target, SDK metadata and library ABIs. Change it whenever an old guest might be incompatible, even if every exported name still exists. A unique SDK build ID works as a conservative default.
- The source ID covers the app and its selected or generated inputs, including build options and explicit source selection. A host with immutable snapshots can supply the snapshot ID directly.

The caller passes a trusted cache record or an empty vector, a build callback and an import resolver. A matching record skips compilation. Every load resolves the actual addresses for this process. On a miss, build from source using a compiler session for the matching SDK. If compilation or binding fails, propagate the error. The loader leaves the old record untouched. Persist the replacement only on `CacheStatus::Rebuilt`. The IDs check compatibility and provide no authentication. Keep all platform mappings alive while the app or its callbacks can run.

Run `python3 crusty/cache_test.py` for the [upgrade test](../crusty/cache_test.py). The same macOS host runs with two separate platform dylibs that swap argument order for the same symbol. Each launch uses one library mapped at process startup. The test uses a simple revision number for the platform ID. Production ID assignment, binary delivery and live replacement of running apps belong to the embedding host.

### Incremental native builds

Use `bin/crusty serve --jobs 2 --build-cache 16 --platform-id HEX` for two concurrent projects with per-project checkpoints. The unit count (1 to 256) sets the maximum number of codegen units per build, independent of the worker count. Without a platform ID, the build cache lives only in memory.

Rustc reuses analysis queries and dependency information about concrete generic instances. It still walks the reachable set and partitions it on each build. Its dependency graph identifies unchanged units. Those skip MIR-to-Cranelift lowering and machine code generation entirely. The remaining units can still reuse individual Cranelift functions. A build reports `graph_loaded`, `cgu_count` and `cgu_reused`.

A single unit produces an ordinary object. Multiple units produce a `CRCGU001` bundle containing a sequence of little-endian u64 lengths followed by Mach-O bytes. The [loader](../loader/src/lib.rs) maps them together and resolves symbols between units before calling the host for imports. Consumers expecting a single Mach-O file should use `--build-cache 1`. The service keeps the original nonincremental build default for existing clients.

With `--platform-id`, the first incremental build reads `.crusty/build.cache` via the same binary callback as a check. A successful build with `persist:true` and `source_id` writes this file before `.crusty/app.native`. The checkpoint contains the graph, query and work-product data, native units and available function cache entries used by this project. The service reports `build_cache_bytes` separately from `written_bytes` for the runnable artifact. Each file is replaced independently. If a checkpoint write fails the service skips the native write. The host must keep the previous runnable artifact on failure and check its source ID on launch.

The checksum includes the project, platform and unit count. Keep snapshots in trusted host storage. A cache hit still relies on the host supplying the correct SDK identity and invalidating edited files. Closing the project releases its in-memory graphs. There is no automatic checkpoint on close.

Run `python3 crusty/build_cache_test.py` for restart, corruption, object equality and loader checks. Run `python3 crusty/build_cache_replay.py` to compare the entire Planes replay with LLVM. This independent verification harness uses the system linker. The [benchmark](../crusty/build_cache_bench.py) accepts `--paired` to interleave modes.

### Persisting a project through the VFS

Use `bin/crusty serve --platform-id HEX` with a trusted host that routes storage by project. Each ID is 32 bytes encoded as 64 hexadecimal digits. The service reads source paths as usual. Only the host accesses persistent storage. Keep all artifact paths outside the app-controlled source namespace. Use a new service session and platform ID when the compiler or SDK changes.

| Request | Effect |
| --- | --- |
| `{"op":"check"}` | Try restoring the last saved snapshot on each project's first check. Subsequent checks stay resident. |
| `{"op":"check","persist":true}` | Also write the successful incremental snapshot to `.crusty/compiler.cache`. |
| `{"op":"build","persist":true,"source_id":"<64 hex digits>"}` | Write `.crusty/app.native` with the loader's platform and source header. The final response has `object_bytes: 0`. |

Use both persistent requests against the same source view to keep all artifacts. Each write is independent. Checkpoints do not expire. On launch, the host can pass the native record directly to `Image::load_cached` without starting the compiler on a hit. The check and build snapshots are independent. Ordinary builds return the object or bundle directly.

The same connection carries binary callbacks. Each header and response is one JSON line. There is no separator after a binary payload.

- For `{"read":".crusty/compiler.cache","binary":true}`, reply with `null` for a miss or `{"bytes":N}` followed immediately by N bytes. The first check reports `snapshot` as `missing`, `discarded` or `restored`. The `graph_loaded` flag indicates whether rustc decoded a compatible dependency graph.
- For `{"write":PATH,"bytes":N}`, consume N raw bytes, atomically replace that file and reply `true`. On failure leave the previous file intact and reply `false`. The compiler reports `written_bytes` or an error. Failed compilation never requests a write. The current artifact limit is 256 MiB per record.

The snapshot groups the dependency graph, serialized queries and work product index. A checksum covers these bytes, their lengths, the format revision, target, compiler version, platform ID, explicit source selection and, when supplied, project ID. The selection also distinguishes native compilation checkpoints. Runnable artifacts still use the original host-supplied platform and source IDs. A damaged or incompatible snapshot falls back to a fresh check. Only restore trusted data. The compiler copies VFS bytes into its existing in-memory cache without mapping the VFS file. See the [host example and benchmark](../crusty/persist_test.py).

## In-memory project checks

Start `bin/crusty check --project` once per app and target. The same `--platform` and `--l4` options select among the original filenames pushed to the project. Write one JSON object per line to stdin and read one JSON response per line from stdout, in order. The first request supplies the project. Subsequent requests contain only edits. An empty object rechecks the current project. Close stdin to forget it.

```jsonl
{"app.rs":"mod label; pub fn view() -> i32 { label::count() }","label.rs":"pub fn count() -> i32 { 1 }"}
{"label.rs":"pub fn count() -> i32 { false }"}
{"label.rs":"pub fn count() -> i32 { 2 }"}
{"label.rs":null}
```

Each entry replaces the complete UTF-8 source at a relative path. Null deletes it. Use slash-separated Rust paths under the virtual root, with no hidden, empty, parent or `target` components. Invalid requests return `ok: false` with an `error` string and leave the source map intact. A line over 64 MiB closes the connection. Source edits persist even when type checking fails. Only modules reachable from `app.rs` are checked. Selected overrides appear under their logical module names in diagnostics.

Responses contain `ok`, `elapsed_us` and a `diagnostics` array of rustc JSON diagnostics, including warnings. For the second edit above, look for `code.code` equal to `E0308` and the primary span's `file_name` equal to `/app/label.rs`. Lines and columns start at one. Byte offsets start at zero and exclude the ending byte.

Project mode now shares the service's in-process error recovery and incremental cache. It keeps pushed files in RAM and supports checks only. Run `python3 crusty/project_test.py` to exercise it and `python3 crusty/platform_test.py` to check source selection across directory, push and pull modes.

## Single-source resident checks

`bin/crusty check --worker` reads one UTF-8 source per request. Prefix each with the decimal byte count followed by a newline. The reply is elapsed microseconds, a space, zero and a newline. Keep the SDK immutable while the worker lives. Checks reuse the previous in-memory query cache. Compiler errors emit diagnostics to stderr and terminate the worker. Restart after an error.

The original explicit SDK invocation is available for experiments. It takes an SDK root as the first argument and reads source on stdin. The low-level build mode writes libguest.rlib in the working directory and streams its bytes on stdout. Give each worker its own directory.
